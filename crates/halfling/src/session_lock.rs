//! The shell's side of the lock screen: whether the session is locked, and what
//! idleness asks for.
//!
//! Locking before sleep and on logind's request is `halfling-lockd`'s work, as
//! is starting a locker again for a session that lost its own; the shell does
//! the last only where no daemon runs. The locker is never a child of either.

use std::time::{Duration, Instant};

use halfling_config::{Idle, IdleTimes};
use halfling_lockinfo::daemon::Endpoint;
use halfling_lockinfo::logind;
use halfling_lockinfo::marker::{Files, niri_instance};
use halfling_lockinfo::supervise::{Restarts, Status};

use crate::app::{Msg, RecordMsg};
use crate::idle::{self, Policy, wayland};

pub struct SessionLock {
    files: Option<Files>,
    niri: String,
    restarts: Restarts,
    /// As last looked.
    pub locked: bool,
    pub policy: Policy,
    watch: Option<wayland::Watch>,
    generation: u64,
    applied: Option<IdleTimes>,
    bus: Option<gio::DBusConnection>,
    subscriptions: Vec<gio::SignalSubscription>,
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
                Err(error) => log::warn!("no system bus: {error}"),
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
    }

    /// Takes up the `[idle]` config for the power source the machine is on.
    /// Returns what that asks to be done. A change of either starts the waits
    /// over.
    pub fn configure(&mut self, config: &Idle, on_battery: bool) -> Vec<idle::Do> {
        let wanted = idle::times(config, on_battery);
        if self.applied == Some(wanted) {
            return Vec::new();
        }
        self.applied = Some(wanted);
        self.restart_waits()
    }

    pub fn restart_waits(&mut self) -> Vec<idle::Do> {
        let plan = self.applied.as_ref().map(idle::plan).unwrap_or_default();
        if let Some(watch) = &mut self.watch {
            self.generation = watch.set(&plan);
        }
        self.policy.restart()
    }

    /// The machine is about to sleep.
    pub fn sleeping(&mut self) -> Vec<idle::Do> {
        self.policy.sleeping()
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

    /// Holds the waits off, or suspending only, as programs have asked.
    pub fn set_programs(&mut self, idle: bool, suspend: bool) -> Vec<idle::Do> {
        if self.policy.set_programs(idle, suspend) {
            self.restart_waits()
        } else {
            Vec::new()
        }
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

    /// The periodic look. True if a locker is to be started.
    pub fn check(&mut self) -> (bool, bool) {
        let status = self.status();
        // The daemon starts it again where there is one.
        let start = self.restarts.check(status, Instant::now())
            && !Endpoint::from_env().is_some_and(|daemon| daemon.running());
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
