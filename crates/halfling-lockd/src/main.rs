//! `halfling-lockd`: keeps the session locked when it has to be, whatever the
//! shell is doing.
//!
//! It holds a logind delay inhibitor for sleep, and starts the lock screen
//! before the machine sleeps, on logind's `Lock` signal, when asked on its
//! socket, and again when a locker dies with the session locked. It lets sleep
//! go once the lock is on screen, or after [`DEFAULT_LIMIT`] without. It cannot
//! unlock anything.

mod machine;

use std::cell::{Cell, RefCell};
use std::os::fd::{AsRawFd, OwnedFd};
use std::process::ExitCode;
use std::rc::Rc;
use std::time::{Duration, Instant};

use futures_channel::mpsc::{self, UnboundedSender};
use futures_util::StreamExt;
use glib::variant::ToVariant;
use halfling_config::{Config, Paths};
use halfling_lockinfo::daemon::{self, Endpoint};
use halfling_lockinfo::marker::{Files, niri_instance};
use halfling_lockinfo::supervise::Status;
use halfling_lockinfo::{locker, logind};

use crate::machine::{Action, Event, Machine, Seen, Why};

/// How long sleep is held back at most, with logind's usual patience of 5 s.
const DEFAULT_LIMIT: Duration = Duration::from_millis(4500);
/// And with a longer patience.
const LONGEST_LIMIT: Duration = Duration::from_secs(10);
/// Looks while sleep waits, and otherwise.
const OFTEN: Duration = Duration::from_millis(100);
const SELDOM: Duration = Duration::from_secs(2);
/// Between tries for an inhibitor logind would not give.
const INHIBIT_AGAIN: Duration = Duration::from_secs(30);

enum Msg {
    Event(Event),
    /// logind's `Lock` signal, or a request on the socket.
    Asked,
    /// The custom lock command of an attempt could not be started or has ended,
    /// with how it failed if it did.
    CustomEnded(u64, Option<String>),
    /// `PrepareForSleep(true)`, or found preparing at the start.
    Sleeping,
    Tick,
    Inhibitor(Option<OwnedFd>),
    Hint(bool),
    Limit(Duration),
    /// logind is back after a restart.
    LogindReturned,
}

struct Daemon {
    sender: UnboundedSender<Msg>,
    bus: gio::DBusConnection,
    files: Files,
    niri: String,
    uid: u32,
    machine: RefCell<Machine>,
    inhibitor: RefCell<Option<OwnedFd>>,
    asking: Cell<bool>,
    asked: Cell<Option<Instant>>,
    hint: Cell<bool>,
    timer: RefCell<Option<glib::SourceId>>,
    /// How the last custom command to fail did.
    failure: RefCell<String>,
}

/// The unit a custom lock command of this daemon runs as.
fn unit(id: u64) -> String {
    format!("halfling-lockcmd-{}-{id}", std::process::id())
}

/// Whether `session.lock_command` names another locker than halfling's.
fn custom(config: &Config) -> bool {
    !locker::is_builtin(&config.session.lock_command)
}

/// The two settings that concern the daemon, as they are now. A file that
/// cannot be used leaves the defaults, which lock.
fn config() -> Config {
    let loaded = halfling_config::load(&Paths::from_env());
    for error in &loaded.errors {
        log::warn!("{error}");
    }
    loaded.config
}

impl Daemon {
    fn seen(&self) -> Seen {
        Seen {
            locker: self.files.status(&self.niri),
            shown: self
                .files
                .read()
                .is_some_and(|marker| marker.niri == self.niri && marker.shown),
            hint: self.hint.get(),
        }
    }

    fn handle(self: &Rc<Self>, message: Msg) {
        match message {
            Msg::Event(event) => self.step(event),
            Msg::Asked => {
                let custom = custom(&config());
                self.step(Event::Asked { custom });
            }
            Msg::CustomEnded(id, how) => {
                let failed = how.is_some();
                if let Some(how) = how {
                    self.failure.replace(how);
                }
                // Asked now: it may have locked, or been locked already.
                let sender = self.sender.clone();
                logind::locked_hint(&self.bus, self.uid, move |hint| {
                    let _ = sender.unbounded_send(Msg::Hint(hint));
                    let _ = sender.unbounded_send(Msg::Event(if failed {
                        Event::Failed { id, hint }
                    } else {
                        Event::Ended { id, hint }
                    }));
                });
            }
            Msg::Sleeping => {
                // Only an answer from after this counts.
                self.hint.set(false);
                let config = config();
                let lock = config.idle.lock_before_sleep;
                log::info!("about to sleep; lock_before_sleep = {lock}");
                self.step(Event::Sleeping {
                    lock,
                    custom: custom(&config),
                });
            }
            Msg::Tick => {
                if self.machine.borrow().watching() {
                    let sender = self.sender.clone();
                    logind::locked_hint(&self.bus, self.uid, move |hint| {
                        let _ = sender.unbounded_send(Msg::Hint(hint));
                    });
                }
                self.step(Event::Tick);
                if self
                    .asked
                    .get()
                    .is_none_or(|at| at.elapsed() >= INHIBIT_AGAIN)
                {
                    self.inhibit();
                }
            }
            Msg::Inhibitor(fd) => {
                self.asking.set(false);
                // Held through a sleep, it would hold back nothing but the
                // next look.
                if !self.machine.borrow().sleeping() {
                    self.inhibitor.replace(fd);
                }
            }
            Msg::Hint(hint) => self.hint.set(hint),
            Msg::Limit(limit) => self.machine.borrow_mut().set_limit(limit),
            Msg::LogindReturned => {
                self.inhibitor.replace(None);
                self.asking.set(false);
                // The new logind knows nothing of a sleep the old one announced
                // and never says that it is over.
                if self.machine.borrow().sleeping() {
                    self.step(Event::Resumed);
                } else {
                    self.inhibit();
                }
            }
        }
    }

    fn step(self: &Rc<Self>, event: Event) {
        let seen = self.seen();
        let watched = self.machine.borrow().watching();
        let actions = self
            .machine
            .borrow_mut()
            .handle(event, seen, Instant::now());
        for action in actions {
            match action {
                Action::Start => {
                    if seen.locker == Status::Abandoned {
                        log::warn!(
                            "the session is locked and the lock screen is gone; starting it again"
                        );
                    } else {
                        log::info!("starting the lock screen");
                    }
                    locker::start(locker::BUILTIN);
                }
                Action::StartCustom { id } => {
                    log::info!("starting the custom lock command");
                    // Only an answer from after this counts.
                    self.hint.set(false);
                    let sender = self.sender.clone();
                    locker::start_watched(&config().session.lock_command, &unit(id), move |how| {
                        let _ = sender.unbounded_send(Msg::CustomEnded(id, how));
                    });
                }
                Action::Fallback { id, why } => {
                    let how = match why {
                        Why::Failed => self.failure.borrow().clone(),
                        Why::TooSlow => "did not lock the session in time".into(),
                        Why::Gone => "is gone with the session still locked".into(),
                    };
                    log::error!(
                        "the custom lock command {how}; using halfling's lock screen instead"
                    );
                    locker::replace(&unit(id));
                }
                Action::Tell => {
                    if let Err(error) = self.files.note_fallback(&self.niri) {
                        log::warn!("cannot note that the custom lock command failed: {error}");
                    }
                }
                Action::Release => {
                    log::info!("letting the machine sleep");
                    self.inhibitor.replace(None);
                }
                Action::Inhibit => self.inhibit(),
                Action::GaveUp => log::error!(
                    "THE MACHINE IS GOING TO SLEEP UNLOCKED: the lock screen did not appear in time"
                ),
            }
        }
        if self.machine.borrow().watching() != watched {
            self.wind();
        }
    }

    fn inhibit(&self) {
        if self.inhibitor.borrow().is_some()
            || self.asking.get()
            || self.machine.borrow().sleeping()
        {
            return;
        }
        self.asking.set(true);
        self.asked.set(Some(Instant::now()));
        let sender = self.sender.clone();
        logind::delay_sleep(
            &self.bus,
            "halfling-lockd",
            "Locking the screen",
            move |fd| {
                let _ = sender.unbounded_send(Msg::Inhibitor(fd));
            },
        );
    }

    /// Sets the timer to the pace the machine asks for.
    fn wind(&self) {
        if let Some(timer) = self.timer.take() {
            timer.remove();
        }
        let pace = if self.machine.borrow().watching() {
            OFTEN
        } else {
            SELDOM
        };
        let sender = self.sender.clone();
        let timer = glib::timeout_add_local(pace, move || {
            let _ = sender.unbounded_send(Msg::Tick);
            glib::ControlFlow::Continue
        });
        self.timer.replace(Some(timer));
    }
}

/// Reads a property of logind's manager.
fn manager_property(
    bus: &gio::DBusConnection,
    name: &str,
    done: impl FnOnce(glib::Variant) + 'static,
) {
    bus.call(
        Some("org.freedesktop.login1"),
        "/org/freedesktop/login1",
        "org.freedesktop.DBus.Properties",
        "Get",
        Some(&("org.freedesktop.login1.Manager", name).to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        5000,
        gio::Cancellable::NONE,
        move |reply| {
            if let Some(value) = reply
                .ok()
                .and_then(|reply| reply.try_child_value(0)?.as_variant())
            {
                done(value);
            }
        },
    );
}

/// How long to hold sleep back where logind waits `patience`: a little less,
/// so that the daemon lets go and says so rather than being overrun.
fn limit(patience: Duration) -> Duration {
    patience
        .saturating_sub(Duration::from_millis(500))
        .clamp(Duration::from_millis(500), LONGEST_LIMIT)
}

fn run() -> Result<(), String> {
    let endpoint = Endpoint::from_env().ok_or("XDG_RUNTIME_DIR is not set")?;
    let files = Files::from_env().ok_or("XDG_RUNTIME_DIR is not set")?;
    let Some(server) = endpoint.serve().map_err(|error| error.to_string())? else {
        return Err("another halfling-lockd is running".into());
    };
    // Ends the process if it is closed, and systemd starts it again.
    let bus = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE)
        .map_err(|error| format!("no system bus: {error}"))?;
    // SAFETY: getuid cannot fail.
    let uid = unsafe { libc::getuid() };

    let (sender, mut messages) = mpsc::unbounded();
    let daemon = Rc::new(Daemon {
        sender: sender.clone(),
        bus: bus.clone(),
        files,
        niri: niri_instance(),
        uid,
        machine: RefCell::new(Machine::new(DEFAULT_LIMIT)),
        inhibitor: RefCell::default(),
        asking: Cell::new(false),
        asked: Cell::new(None),
        hint: Cell::new(false),
        timer: RefCell::default(),
        failure: RefCell::default(),
    });

    let send = |message: fn() -> Msg| {
        let sender = sender.clone();
        move || {
            let _ = sender.unbounded_send(message());
        }
    };
    let _lock = logind::on_session_signal(&bus, "Lock", uid, send(|| Msg::Asked));
    let _sleep = logind::on_sleep(&bus, {
        let sleeping = send(|| Msg::Sleeping);
        let resumed = send(|| Msg::Event(Event::Resumed));
        move |preparing| {
            if preparing {
                sleeping();
            } else {
                resumed();
            }
        }
    });
    let _logind = bus.subscribe_to_signal(
        Some("org.freedesktop.DBus"),
        Some("org.freedesktop.DBus"),
        Some("NameOwnerChanged"),
        Some("/org/freedesktop/DBus"),
        Some("org.freedesktop.login1"),
        gio::DBusSignalFlags::NONE,
        {
            let returned = send(|| Msg::LogindReturned);
            move |signal| {
                let appeared = signal
                    .parameters
                    .get::<(String, String, String)>()
                    .is_some_and(|(_, _, new)| !new.is_empty());
                if appeared {
                    returned();
                }
            }
        },
    );

    let fd = server.listener.as_raw_fd();
    let requests = sender.clone();
    let _socket = glib_unix::unix_fd_add_local(fd, glib::IOCondition::IN, move |_, _| {
        // One at a time: a client that says nothing takes a while, and word of a
        // sleep must get in between.
        if let Ok((stream, _)) = server.listener.accept() {
            let lock = || {
                let _ = requests.unbounded_send(Msg::Asked);
            };
            if let Err(error) = daemon::answer(stream, lock) {
                log::warn!("a request on the socket: {error}");
            }
        }
        glib::ControlFlow::Continue
    });

    manager_property(&bus, "InhibitDelayMaxUSec", {
        let sender = sender.clone();
        move |value| {
            if let Some(micros) = value.get::<u64>() {
                let _ = sender.unbounded_send(Msg::Limit(limit(Duration::from_micros(micros))));
            }
        }
    });
    daemon.inhibit();
    // Started into a sleep that was announced before there was anyone to hear.
    manager_property(&bus, "PreparingForSleep", {
        let sleeping = send(|| Msg::Sleeping);
        move |value| {
            if value.get::<bool>() == Some(true) {
                sleeping();
            }
        }
    });
    daemon.wind();

    let main_loop = glib::MainLoop::new(None, false);
    for signal in [libc::SIGTERM, libc::SIGINT] {
        let main_loop = main_loop.clone();
        glib_unix::unix_signal_add_local(signal, move || {
            main_loop.quit();
            glib::ControlFlow::Break
        });
    }
    glib::spawn_future_local(async move {
        while let Some(message) = messages.next().await {
            daemon.handle(message);
        }
    });
    main_loop.run();
    Ok(())
}

fn main() -> ExitCode {
    let mut arguments = std::env::args().skip(1);
    if let Some(argument) = arguments.next() {
        return match argument.as_str() {
            "--version" => {
                println!("halfling-lockd {}", env!("CARGO_PKG_VERSION"));
                ExitCode::SUCCESS
            }
            _ => {
                eprintln!("halfling-lockd runs as a user service and takes no arguments");
                ExitCode::FAILURE
            }
        };
    }
    env_logger::Builder::from_env(env_logger::Env::new().filter_or("HALFLING_LOG", "info")).init();
    // Half a lock daemon is worse than none: a dead one is started again.
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        report(panic);
        std::process::abort();
    }));
    // `pkill -USR1 halfling-lock`, which asks the lock screen to unlock, matches
    // this program's name too. It means nothing here and must not end it.
    for signal in [libc::SIGUSR1, libc::SIGUSR2] {
        // SAFETY: ignoring a signal, before any thread is started.
        unsafe { libc::signal(signal, libc::SIG_IGN) };
    }
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            log::error!("{error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sleep_is_held_a_little_less_than_logind_waits() {
        assert_eq!(limit(Duration::from_secs(5)), DEFAULT_LIMIT);
        assert_eq!(limit(Duration::from_secs(30)), LONGEST_LIMIT);
        assert_eq!(limit(Duration::ZERO), Duration::from_millis(500));
    }
}
