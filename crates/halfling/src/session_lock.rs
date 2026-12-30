//! The shell's side of the lock screen: whether the session is locked, a locker
//! for one that lost its own, and what idleness and sleep ask for.
//!
//! The locker itself is never a child of the shell.

use std::os::fd::OwnedFd;
use std::time::{Duration, Instant};

use halfling_config::Idle;
use halfling_lockinfo::logind;
use halfling_lockinfo::marker::{Files, niri_instance};
use halfling_lockinfo::supervise::{Restarts, Status};

use crate::app::{Msg, RecordMsg};
use crate::idle::{self, Policy, wayland};

/// How long sleep is held back for the lock to appear. logind's own patience is
/// 5 s by default.
pub const BEFORE_SLEEP: Duration = Duration::from_secs(4);

pub struct SessionLock {
    files: Option<Files>,
    niri: String,
    restarts: Restarts,
    /// As last looked.
    pub locked: bool,
    pub policy: Policy,
    watch: Option<wayland::Watch>,
    generation: u64,
    applied: Option<Idle>,
    bus: Option<gio::DBusConnection>,
    subscriptions: Vec<gio::SignalSubscription>,
    /// Holds sleep back until it is closed.
    inhibitor: Option<OwnedFd>,
    /// Since when sleep has been waiting for the lock.
    pub sleeping: Option<Instant>,
}

impl SessionLock {
    pub fn new(input: &relm4::Sender<Msg>) -> Self {
        let notices = input.clone();
        let watch = wayland::Watch::start(move |notice| {
            // Fails only during shutdown.
            let _ = notices.send(Msg::Idle(notice));
        });
        let watch = watch
            .map_err(|error| log::warn!("nothing will happen when idle: {error}"))
            .ok();

        // Once a second: is the session locked, and by whom.
        let ticks = input.clone();
        glib::timeout_add_local(Duration::from_secs(1), move || {
            match ticks.send(Msg::LockCheck) {
                Ok(()) => glib::ControlFlow::Continue,
                Err(_) => glib::ControlFlow::Break,
            }
        });

        let bus = input.clone();
        gio::bus_get(
            gio::BusType::System,
            gio::Cancellable::NONE,
            move |found| match found {
                Ok(connection) => {
                    let _ = bus.send(Msg::SystemBus(connection));
                }
                Err(error) => log::warn!("no system bus, so no locking before sleep: {error}"),
            },
        );

        Self {
            files: Files::from_env(),
            niri: niri_instance(),
            restarts: Restarts::default(),
            locked: false,
            policy: Policy::default(),
            watch,
            generation: 0,
            applied: None,
            bus: None,
            subscriptions: Vec::new(),
            inhibitor: None,
            sleeping: None,
        }
    }

    /// The system bus, once there is one.
    pub fn bus(&self) -> Option<gio::DBusConnection> {
        self.bus.clone()
    }

    /// Listens to logind.
    pub fn connected(&mut self, bus: gio::DBusConnection, input: &relm4::Sender<Msg>) {
        let lock = input.clone();
        // SAFETY: getuid cannot fail.
        let uid = unsafe { libc::getuid() };
        self.subscriptions
            .push(logind::on_session_signal(&bus, "Lock", uid, move || {
                let _ = lock.send(Msg::LogindLock);
            }));
        let locked = input.clone();
        self.subscriptions
            .push(logind::on_locked(&bus, uid, move || {
                let _ = locked.send(Msg::Record(Box::new(RecordMsg::Locked)));
            }));
        let sleep = input.clone();
        self.subscriptions
            .push(logind::on_sleep(&bus, move |sleeping| {
                let _ = sleep.send(Msg::Sleep(sleeping));
            }));
        self.bus = Some(bus);
        self.hold_sleep(input);
    }

    /// Takes or drops the delay inhibitor, as `lock_before_sleep` says.
    pub fn hold_sleep(&mut self, input: &relm4::Sender<Msg>) {
        if !self
            .applied
            .as_ref()
            .is_some_and(|idle| idle.lock_before_sleep)
        {
            self.inhibitor = None;
            return;
        }
        let Some(bus) = &self.bus else { return };
        if self.inhibitor.is_some() {
            return;
        }
        let input = input.clone();
        logind::delay_sleep(bus, "halfling", "Locking the screen first", move |fd| {
            if let Some(fd) = fd {
                let _ = input.send(Msg::SleepInhibitor(fd));
            }
        });
    }

    pub fn inhibited(&mut self, fd: OwnedFd) {
        // Asked for before the setting was turned off: nobody would let go of
        // it. Otherwise a second one replaces the first, which is closed.
        self.inhibitor = self.lock_before_sleep().then_some(fd);
    }

    /// Lets the machine sleep.
    pub fn release_sleep(&mut self) {
        self.sleeping = None;
        self.inhibitor = None;
    }

    pub fn lock_before_sleep(&self) -> bool {
        self.applied
            .as_ref()
            .is_some_and(|idle| idle.lock_before_sleep)
    }

    /// Takes up the `[idle]` config. Returns what that asks to be done.
    pub fn configure(&mut self, config: &Idle) -> Vec<idle::Do> {
        if self.applied.as_ref() == Some(config) {
            return Vec::new();
        }
        self.applied = Some(config.clone());
        self.restart_waits()
    }

    pub fn restart_waits(&mut self) -> Vec<idle::Do> {
        let plan = self.applied.as_ref().map(idle::plan).unwrap_or_default();
        if let Some(watch) = &mut self.watch {
            self.generation = watch.set(&plan);
        }
        self.policy.restart()
    }

    pub fn set_keep_awake(&mut self, on: bool) -> Vec<idle::Do> {
        if on == self.policy.keep_awake() {
            return Vec::new();
        }
        let mut todo = self.policy.set_keep_awake(on);
        todo.extend(self.restart_waits());
        todo
    }

    /// Holds the waits off while halfling needs the machine awake.
    pub fn set_held_awake(&mut self, on: bool) -> Vec<idle::Do> {
        if on == self.policy.held() {
            return Vec::new();
        }
        self.policy.set_held(on);
        self.restart_waits()
    }

    pub fn notice(&mut self, notice: wayland::Notice) -> Vec<idle::Do> {
        if notice.generation != self.generation {
            return Vec::new();
        }
        if notice.idle {
            let locked = self.is_locked();
            self.policy.idled(notice.kind, locked)
        } else {
            self.policy.resumed()
        }
    }

    fn status(&self) -> Status {
        match &self.files {
            Some(files) => files.status(&self.niri),
            None => Status::Unlocked,
        }
    }

    /// Looked up now, for a request that must not get through a lock.
    pub fn is_locked(&self) -> bool {
        self.status() != Status::Unlocked
    }

    /// The same look, for what is asked elsewhere than in the shell's own turn.
    pub fn look(&self) -> impl Fn() -> bool + 'static {
        let (files, niri) = (self.files.clone(), self.niri.clone());
        move || {
            files
                .as_ref()
                .is_some_and(|files| files.status(&niri) != Status::Unlocked)
        }
    }

    /// The lock screen is up, as the compositor has confirmed.
    pub fn shown(&self) -> bool {
        self.status() == Status::Locked
            && self
                .files
                .as_ref()
                .and_then(Files::read)
                .is_some_and(|marker| marker.shown)
    }

    /// The periodic look. True if a locker is to be started.
    pub fn check(&mut self) -> (bool, bool) {
        let status = self.status();
        let start = self.restarts.check(status, Instant::now());
        let locked = status != Status::Unlocked;
        let changed = locked != self.locked;
        self.locked = locked;
        (start, changed)
    }

    /// Tells the lock screen that the displays are on again.
    pub fn tell_locker_woke(&self) {
        self.signal_locker(libc::SIGUSR2);
    }

    /// Asks the lock screen to show the volume, which it does by itself when it
    /// changes. A locker that does not know this signal ignores it.
    pub fn show_volume(&self) {
        self.signal_locker(libc::SIGWINCH);
    }

    fn signal_locker(&self, signal: libc::c_int) {
        let Some(files) = &self.files else { return };
        if self.status() == Status::Locked
            && let Some(marker) = files.read()
            && marker.pid > 1
            // Not some other program that was given the number since.
            && std::fs::read_to_string(format!("/proc/{}/comm", marker.pid))
                .is_ok_and(|name| name.contains("halfling-lock"))
        {
            // SAFETY: a signal to the process that holds the lock file.
            unsafe { libc::kill(marker.pid, signal) };
        }
    }
}
