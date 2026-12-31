//! The locker: takes the lock, then carries out what the state machine says.
//! Everything that happens arrives as a [`Msg`] on one channel.

use std::cell::{Cell, RefCell};
use std::os::fd::OwnedFd;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use adw::prelude::*;
use futures_channel::mpsc::{self, UnboundedSender};
use futures_util::StreamExt;
use gtk::{gio, glib};

use halfling_auth::secret::Secret;
use halfling_config::{Config, Paths};
use halfling_lockinfo::factors::{Availability, Cause};
use halfling_lockinfo::marker::{Files, Marker, niri_instance};
use halfling_lockinfo::user::{self, User};
use halfling_lockinfo::{factors, logind, pam_service};
use halfling_screen::backdrop;
use halfling_services::Subscription;
use halfling_services::audio::{self, Audio};

use crate::helper::Helper;
use crate::machine::{Action, Event, Factor, Limits, Machine, Probe};
use crate::ui::{Input, Surroundings, Ui, Wallpapers};

/// How often a reader is looked for, and the camera.
const PROBE_FINGERPRINT: u32 = 10;
const PROBE_FACE: u32 = 60;

/// How long taking down the windows may last once the session is unlocked. The
/// graphics driver is waited for, and one that hangs would leave a locker that
/// never ends, and with it a shell that takes the session to be locked.
const TEARDOWN: Duration = Duration::from_secs(3);
/// The compositor has been told to unlock.
static TOLD: AtomicBool = AtomicBool::new(false);

enum Msg {
    Event(Event),
    Input(Input),
    Sleep(bool),
}

#[derive(Clone)]
struct Sender(UnboundedSender<Msg>);

impl Sender {
    fn send(&self, message: Msg) {
        // Fails only when the locker is on its way out.
        let _ = self.0.unbounded_send(message);
    }

    fn event(&self, event: Event) {
        self.send(Msg::Event(event));
    }
}

fn index(factor: Factor) -> usize {
    match factor {
        Factor::Password => 0,
        Factor::Fingerprint => 1,
        Factor::Face => 2,
    }
}

struct Locker {
    sender: Sender,
    user: User,
    password_service: &'static str,
    files: Files,
    marker: RefCell<Marker>,
    lock: gtk4_session_lock::Instance,
    main_loop: glib::MainLoop,
    ui: Rc<Ui>,
    machine: RefCell<Machine>,
    helpers: RefCell<[Option<Helper>; 3]>,
    /// What was entered, until the helper asks for it.
    secret: RefCell<Option<Secret>>,
    deadline: RefCell<Option<glib::SourceId>>,
    /// Keeps the machine awake until the camera and reader are let go.
    sleep: RefCell<Option<OwnedFd>>,
    bus: RefCell<Option<gio::DBusConnection>>,
    /// The compositor has confirmed the lock.
    confirmed: Cell<bool>,
    /// Unlock as soon as it does.
    unlock_wanted: Cell<bool>,
    unlocking: Cell<bool>,
    failed: Cell<bool>,
}

impl Locker {
    fn handle(self: &Rc<Self>, message: Msg) {
        match message {
            Msg::Event(event) => self.step(event),
            Msg::Input(Input::Activity) => self.step(Event::Activity),
            Msg::Input(Input::Confirm) => self.step(Event::Confirm),
            Msg::Input(Input::Submit(secret)) => {
                self.secret.replace(Some(secret));
                self.step(Event::Submit);
            }
            Msg::Input(Input::TooLong) => self.step(Event::TooLong),
            Msg::Input(Input::Suspend) => self.suspend(),
            Msg::Sleep(true) => {
                // Not to be found still asking after the wake.
                self.ui.stop_asking();
                self.step(Event::Suspending);
                // The helpers have been stopped: let it sleep.
                self.sleep.replace(None);
            }
            Msg::Sleep(false) => {
                self.step(Event::Resumed);
                self.delay_sleep();
            }
        }
    }

    fn step(self: &Rc<Self>, event: Event) {
        let actions = self.machine.borrow_mut().handle(event, Instant::now());
        self.note_tries();
        for action in actions {
            self.carry_out(action);
        }
        self.ui.show(self.machine.borrow().view());
        self.wind_clock();
    }

    /// Before anything is done about them: a locker that dies now is replaced
    /// by one that goes on counting.
    fn note_tries(&self) {
        let tries = self.machine.borrow().tries();
        let mut marker = self.marker.borrow_mut();
        // Once unlocking, the note is gone and has to stay so.
        if marker.tries != tries && !self.unlocking.get() {
            marker.tries = tries;
            if let Err(error) = self.files.write(&marker) {
                log::error!("cannot note the failed attempts: {error}");
            }
        }
    }

    fn carry_out(self: &Rc<Self>, action: Action) {
        match action {
            Action::Start(factor, run) => self.start(factor, run),
            Action::Stop(factor) => {
                // Dropping it kills it.
                self.helpers.borrow_mut()[index(factor)] = None;
            }
            Action::Hold(factor) => {
                if let Some(helper) = &self.helpers.borrow()[index(factor)] {
                    helper.hold();
                }
            }
            Action::SendPassword => {
                if let Some(secret) = self.secret.take() {
                    self.answer(Factor::Password, &secret);
                }
            }
            Action::SendConfirmation(text) => {
                if let Some(answer) = Secret::copy_of(text.as_bytes()) {
                    self.answer(Factor::Face, &answer);
                }
            }
            Action::Probe(factor) => self.probe(factor),
            Action::ClearEntry => {
                self.secret.replace(None);
                self.ui.clear_entry();
            }
            Action::Shake(factor) => self.ui.shake(factor),
            Action::Unlock => self.unlock(),
        }
    }

    fn start(&self, factor: Factor, run: u64) {
        let service = match factor {
            Factor::Password => self.password_service,
            Factor::Fingerprint => pam_service::FINGERPRINT,
            Factor::Face => pam_service::FACE,
        };
        let sender = self.sender.clone();
        let started = Helper::start(service, &self.user.name, move |message| {
            sender.event(Event::Helper(factor, run, message));
        });
        match started {
            Ok(helper) => self.helpers.borrow_mut()[index(factor)] = Some(helper),
            Err(error) => {
                log::error!("cannot start a helper: {error}");
                self.sender.event(Event::StartFailed(factor, run));
            }
        }
    }

    fn answer(&self, factor: Factor, answer: &Secret) {
        if let Some(helper) = &mut self.helpers.borrow_mut()[index(factor)]
            && let Err(error) = helper.answer(answer)
        {
            // It is gone, which is reported by itself.
            log::warn!("cannot answer a helper: {error}");
        }
    }

    fn probe(&self, factor: Factor) {
        let sender = self.sender.clone();
        let done = move |found: Availability| {
            log::debug!("{factor:?}: {found:?}");
            let found = match found {
                Availability::Available => Probe::Usable,
                Availability::Unavailable(Cause::NoDevice, _) => Probe::NoDevice,
                Availability::Unavailable(Cause::Off, _) => Probe::Off,
                Availability::Unavailable(Cause::Unclear, _) => Probe::Unclear,
            };
            sender.event(Event::Probed(factor, found));
        };
        match factor {
            Factor::Fingerprint => factors::fingerprint(self.user.name.clone(), done),
            Factor::Face => factors::face(self.user.name.clone(), done),
            Factor::Password => {}
        }
    }

    fn wind_clock(self: &Rc<Self>) {
        if let Some(source) = self.deadline.take() {
            source.remove();
        }
        let Some(at) = self.machine.borrow().next_deadline() else {
            return;
        };
        let locker = Rc::downgrade(self);
        let wait = at.saturating_duration_since(Instant::now());
        let source = glib::timeout_add_local_once(wait, move || {
            if let Some(locker) = locker.upgrade() {
                // It has run: not to be removed.
                locker.deadline.replace(None);
                locker.step(Event::Tick);
            }
        });
        self.deadline.replace(Some(source));
    }

    fn unlock(self: &Rc<Self>) {
        if !self.confirmed.get() {
            self.unlock_wanted.set(true);
            return;
        }
        self.unlocking.set(true);
        thread::spawn(|| {
            thread::sleep(TEARDOWN);
            if TOLD.load(Ordering::SeqCst) {
                // SAFETY: ends the process at once, with nothing left to do.
                unsafe { libc::_exit(0) };
            }
        });
        // Tells the compositor, then takes the windows down.
        self.lock.unlock();
        self.told();
        self.sleep.replace(None);
        let main_loop = self.main_loop.clone();
        glib::idle_add_local_once(move || main_loop.quit());
    }

    /// The compositor has been told to unlock. Not before, so that dying in
    /// between locks again.
    fn told(&self) {
        self.files.remove();
        TOLD.store(true, Ordering::SeqCst);
    }

    fn suspend(&self) {
        if let Some(bus) = &*self.bus.borrow() {
            bus.call(
                Some("org.freedesktop.login1"),
                "/org/freedesktop/login1",
                "org.freedesktop.login1.Manager",
                "Suspend",
                Some(&(false,).to_variant()),
                None,
                gio::DBusCallFlags::NONE,
                -1,
                gio::Cancellable::NONE,
                |result| {
                    if let Err(error) = result {
                        log::warn!("cannot suspend: {error}");
                    }
                },
            );
        }
    }

    fn delay_sleep(self: &Rc<Self>) {
        let Some(bus) = self.bus.borrow().clone() else {
            return;
        };
        let locker = Rc::downgrade(self);
        logind::delay_sleep(
            &bus,
            "halfling-lock",
            "Letting go of the camera and fingerprint reader",
            move |fd| {
                if let Some(locker) = locker.upgrade() {
                    locker.sleep.replace(fd);
                }
            },
        );
    }
}

/// Subscriptions and proxies that must live as long as the locker.
#[derive(Default)]
struct Watches {
    signals: Vec<gio::SignalSubscription>,
    proxies: Vec<gio::DBusProxy>,
}

/// Shows the volume whenever it changes, whatever changed it, and when the shell
/// asks for it because a key or swipe could not change it any further. Without a
/// sound server it shows nothing and holds nothing up.
fn watch_volume(ui: &Rc<Ui>, config: &Config) -> (Audio, Subscription) {
    let audio = Audio::watch();
    let max = config.audio.max;
    let timeout = Duration::from_millis(config.osd.timeout_ms.into());
    let show = {
        let ui = Rc::downgrade(ui);
        Rc::new(move |state: &audio::State| {
            if let Some(ui) = ui.upgrade() {
                ui.show_volume(audio::popup(state, max), timeout);
            }
        })
    };
    // Harmless to whoever does not handle it, so it needs no agreement.
    glib_unix::unix_signal_add_local(libc::SIGWINCH, {
        let audio = audio.clone();
        let show = show.clone();
        move || {
            let state = audio.state();
            if state.available {
                show(&state);
            }
            glib::ControlFlow::Continue
        }
    });
    let before = RefCell::new(audio.state());
    let subscription = audio.subscribe(move |state| {
        let changed = audio::volume_changed(&before.borrow(), state);
        before.replace(state.clone());
        if changed {
            show(state);
        }
    });
    (audio, subscription)
}

/// logind, the daemons and UPower.
fn watch_system(locker: &Rc<Locker>, watches: &Rc<RefCell<Watches>>, around: &Rc<Around>) {
    let locker = locker.clone();
    let watches = watches.clone();
    let around = around.clone();
    gio::bus_get(gio::BusType::System, gio::Cancellable::NONE, move |bus| {
        let bus = match bus {
            Ok(bus) => bus,
            Err(error) => {
                log::error!("no system bus: {error}");
                return;
            }
        };
        let mut signals = Vec::new();
        let sender = locker.sender.clone();
        signals.push(logind::on_session_signal(
            &bus,
            "Unlock",
            locker.user.uid,
            move || sender.event(Event::UnlockRequested),
        ));
        let sender = locker.sender.clone();
        signals.push(logind::on_sleep(&bus, move |sleeping| {
            sender.send(Msg::Sleep(sleeping));
        }));
        // A daemon that appears is asked what it can do.
        for (name, factor) in [
            (factors::FPRINT, Factor::Fingerprint),
            (factors::GAZE, Factor::Face),
        ] {
            let weak = Rc::downgrade(&locker);
            signals.push(bus.subscribe_to_signal(
                Some("org.freedesktop.DBus"),
                Some("org.freedesktop.DBus"),
                Some("NameOwnerChanged"),
                Some("/org/freedesktop/DBus"),
                Some(name),
                gio::DBusSignalFlags::NONE,
                move |signal| {
                    let appeared = signal
                        .parameters
                        .get::<(String, String, String)>()
                        .is_some_and(|(_, _, new)| !new.is_empty());
                    if appeared && let Some(locker) = weak.upgrade() {
                        locker.probe(factor);
                    }
                },
            ));
        }
        // A reader plugged in or pulled out.
        let weak = Rc::downgrade(&locker);
        signals.push(bus.subscribe_to_signal(
            Some(factors::FPRINT),
            Some("org.freedesktop.DBus.ObjectManager"),
            None,
            None,
            None,
            gio::DBusSignalFlags::NONE,
            move |_| {
                if let Some(locker) = weak.upgrade() {
                    locker.probe(Factor::Fingerprint);
                }
            },
        ));
        watches.borrow_mut().signals = signals;
        // A locker started because the machine is going to sleep has missed
        // the word of it.
        let sender = locker.sender.clone();
        bus.call(
            Some("org.freedesktop.login1"),
            "/org/freedesktop/login1",
            "org.freedesktop.DBus.Properties",
            "Get",
            Some(&("org.freedesktop.login1.Manager", "PreparingForSleep").to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            5000,
            gio::Cancellable::NONE,
            move |reply| {
                let preparing = reply
                    .ok()
                    .and_then(|reply| reply.try_child_value(0)?.as_variant()?.get::<bool>());
                if preparing == Some(true) {
                    sender.send(Msg::Sleep(true));
                }
            },
        );
        locker.bus.replace(Some(bus));
        locker.delay_sleep();
        watch_power(&locker, &watches, &around);
    });
}

/// The lid and the battery.
fn watch_power(locker: &Rc<Locker>, watches: &Rc<RefCell<Watches>>, around: &Rc<Around>) {
    const UPOWER: &str = "org.freedesktop.UPower";
    fn proxy(
        path: &str,
        interface: &str,
        watches: &Rc<RefCell<Watches>>,
        read: impl Fn(&gio::DBusProxy) + 'static,
    ) {
        let watches = watches.clone();
        gio::DBusProxy::for_bus(
            gio::BusType::System,
            gio::DBusProxyFlags::NONE,
            None,
            UPOWER,
            path,
            interface,
            gio::Cancellable::NONE,
            move |proxy| {
                let Ok(proxy) = proxy else { return };
                read(&proxy);
                proxy.connect_local("g-properties-changed", false, {
                    let proxy = proxy.downgrade();
                    move |_| {
                        if let Some(proxy) = proxy.upgrade() {
                            read(&proxy);
                        }
                        None
                    }
                });
                watches.borrow_mut().proxies.push(proxy);
            },
        );
    }
    let sender = locker.sender.clone();
    proxy("/org/freedesktop/UPower", UPOWER, watches, move |proxy| {
        let closed = proxy
            .cached_property("LidIsClosed")
            .and_then(|value| value.get::<bool>());
        if let Some(closed) = closed {
            sender.event(Event::Lid { closed });
        }
    });
    let around = around.clone();
    proxy(
        "/org/freedesktop/UPower/devices/DisplayDevice",
        "org.freedesktop.UPower.Device",
        watches,
        move |proxy| {
            let property = |name| proxy.cached_property(name);
            let present = property("IsPresent").and_then(|v| v.get::<bool>()) == Some(true);
            let percent = property("Percentage").and_then(|v| v.get::<f64>());
            let icon = property("IconName").and_then(|v| v.get::<String>());
            around.change(|around| {
                around.battery = percent.filter(|_| present).map(|percent| {
                    (
                        percent.round().clamp(0.0, 100.0) as u32,
                        icon.unwrap_or_else(|| "battery-symbolic".into()),
                    )
                });
            });
        },
    );
}

/// What the screen shows about the machine.
struct Around {
    ui: Rc<Ui>,
    now: RefCell<Surroundings>,
}

impl Around {
    fn change(&self, change: impl FnOnce(&mut Surroundings)) {
        change(&mut self.now.borrow_mut());
        let now = self.now.borrow().clone();
        self.ui.set_surroundings(now);
    }
}

fn watch_keyboard(around: &Rc<Around>) {
    let around = around.clone();
    halfling_screen::watch_keyboard(move |caps_lock, layout| {
        around.change(|around| {
            around.caps_lock = caps_lock;
            around.layout = layout;
        });
    });
}

pub fn run() -> ExitCode {
    let Some(user) = user::current() else {
        log::error!("this user is not in the password database; not locking");
        return ExitCode::FAILURE;
    };
    // Without a way to check a password there is no way back.
    let Some(password_service) = pam_service::password_service() else {
        log::error!("there is no PAM service to check a password with; not locking");
        return ExitCode::FAILURE;
    };
    if password_service != pam_service::PASSWORD {
        log::warn!(
            "no PAM service {}; using {password_service}",
            pam_service::PASSWORD
        );
    }
    let Some(files) = Files::from_env() else {
        log::error!("XDG_RUNTIME_DIR is not set; not locking");
        return ExitCode::FAILURE;
    };
    let _instance = match files.acquire() {
        Ok(Some(instance)) => instance,
        Ok(None) => {
            log::info!("already locked");
            return ExitCode::SUCCESS;
        }
        Err(error) => {
            log::error!("cannot take the lock file: {error}");
            return ExitCode::FAILURE;
        }
    };

    // Before anything that takes time: unhandled, these would kill us.
    let (sender, mut messages) = mpsc::unbounded();
    let sender = Sender(sender);
    for (signal, event) in [
        (libc::SIGUSR1, Event::UnlockRequested),
        (libc::SIGUSR2, Event::DisplayWoke),
    ] {
        let sender = sender.clone();
        glib_unix::unix_signal_add_local(signal, move || {
            sender.event(event.clone());
            glib::ControlFlow::Continue
        });
    }

    // What a screen reader calls the lock screen.
    glib::set_prgname(Some("halfling-lock"));
    if let Err(error) = adw::init() {
        log::error!("cannot start GTK: {error}");
        return ExitCode::FAILURE;
    }
    if !gtk4_session_lock::is_supported() {
        log::error!("the compositor cannot lock the session (ext-session-lock-v1)");
        return ExitCode::FAILURE;
    }
    // Nothing of the session is to be had from here, so no pasting either.
    if let Some(settings) = gtk::Settings::default() {
        settings.set_gtk_enable_primary_paste(false);
    }
    let config = halfling_config::load(&Paths::from_env()).config;
    halfling_screen::style(&config, "halfling-lock");

    let style = adw::StyleManager::default();
    let wallpapers =
        (config.wallpaper.enabled && config.wallpaper.use_on_lock).then(|| Wallpapers {
            copies: backdrop::lock_directory(
                std::env::var_os("XDG_CACHE_HOME").as_deref(),
                std::env::var_os("HOME").as_deref(),
            ),
            config: config.wallpaper.clone(),
            accent: config.appearance.accent,
            bar: config.bar.clone(),
            dark: style.is_dark(),
        });
    // halfling's own wallpaper is dark in both styles, and what stands on it
    // has to be read.
    if wallpapers.as_ref().is_some_and(Wallpapers::any_generated) {
        style.set_color_scheme(adw::ColorScheme::ForceDark);
    }
    let ui = Ui::new(user.clone(), wallpapers, {
        let sender = sender.clone();
        move |input| sender.send(Msg::Input(input))
    });
    // The popup of the shell is under the lock: the volume keys and swipes
    // are answered here. Kept until the locker ends.
    let _volume = config.osd.enabled.then(|| watch_volume(&ui, &config));
    let limits = Limits {
        fingerprint: config.lock.fingerprint_max_attempts,
        face: config.lock.face_max_attempts,
    };
    // Written before the lock is asked for: a death from here on is noticed.
    let niri = niri_instance();
    let before = files.read().filter(|marker| marker.niri == niri);
    let had_marker = before.is_some();
    let tries = before.map(|marker| marker.tries).unwrap_or_default();
    // UPower says whether the lid is closed once the bus is there.
    let (machine, first) = Machine::new(limits, false, tries, Instant::now());
    let marker = Marker {
        niri,
        pid: std::process::id() as i32,
        shown: false,
        tries,
    };
    if let Err(error) = files.write(&marker) {
        log::error!("cannot note that the session is locked: {error}");
    }

    let locker = Rc::new(Locker {
        sender: sender.clone(),
        user,
        password_service,
        files: files.clone(),
        marker: RefCell::new(marker),
        lock: gtk4_session_lock::Instance::new(),
        main_loop: glib::MainLoop::new(None, false),
        ui: ui.clone(),
        machine: RefCell::new(machine),
        helpers: RefCell::new([None, None, None]),
        secret: RefCell::default(),
        deadline: RefCell::default(),
        sleep: RefCell::default(),
        bus: RefCell::default(),
        confirmed: Cell::new(false),
        unlock_wanted: Cell::new(false),
        unlocking: Cell::new(false),
        failed: Cell::new(false),
    });

    locker.lock.connect_monitor({
        let ui = ui.clone();
        let locker = Rc::downgrade(&locker);
        move |lock, monitor| {
            let window = ui.window(monitor);
            // The first thing to happen after the compositor was told.
            let locker = locker.clone();
            window.connect_unrealize(move |_| {
                if let Some(locker) = locker.upgrade()
                    && locker.unlocking.get()
                {
                    locker.told();
                }
            });
            lock.assign_window_to_monitor(&window, monitor);
        }
    });
    locker.lock.connect_locked({
        let locker = Rc::downgrade(&locker);
        move |_| {
            let Some(locker) = locker.upgrade() else {
                return;
            };
            locker.confirmed.set(true);
            locker.marker.borrow_mut().shown = true;
            if let Err(error) = locker.files.write(&locker.marker.borrow()) {
                log::error!("cannot note that the lock is on screen: {error}");
            }
            if locker.unlock_wanted.get() {
                locker.unlock();
            }
        }
    });
    locker.lock.connect_failed({
        let locker = Rc::downgrade(&locker);
        move |_| {
            let Some(locker) = locker.upgrade() else {
                return;
            };
            log::error!("the compositor refused to lock: is another locker running?");
            locker.failed.set(true);
            // A session that was locked before still is.
            if !had_marker {
                locker.files.remove();
            }
            locker.main_loop.quit();
        }
    });
    locker.lock.connect_unlocked({
        let locker = Rc::downgrade(&locker);
        move |_| {
            let Some(locker) = locker.upgrade() else {
                return;
            };
            // Not by us: the note stays, and the shell locks again.
            if !locker.unlocking.get() {
                log::error!("the compositor ended the lock");
                locker.failed.set(true);
                locker.main_loop.quit();
            }
        }
    });

    if !locker.lock.lock() || locker.failed.get() {
        if !had_marker {
            files.remove();
        }
        return ExitCode::FAILURE;
    }

    let watches = Rc::new(RefCell::new(Watches::default()));
    let around = Rc::new(Around {
        ui: ui.clone(),
        now: RefCell::default(),
    });
    watch_keyboard(&around);
    watch_system(&locker, &watches, &around);
    for action in first {
        locker.carry_out(action);
    }

    glib::spawn_future_local({
        let locker = locker.clone();
        async move {
            while let Some(message) = messages.next().await {
                locker.handle(message);
            }
        }
    });
    ui.tick();
    let seconds = Cell::new(0u32);
    glib::timeout_add_local(Duration::from_secs(1), {
        let locker = Rc::downgrade(&locker);
        move || {
            let Some(locker) = locker.upgrade() else {
                return glib::ControlFlow::Break;
            };
            locker.ui.tick();
            seconds.set(seconds.get().wrapping_add(1));
            if seconds.get().is_multiple_of(PROBE_FINGERPRINT)
                && locker.machine.borrow().looks_for_reader()
            {
                locker.probe(Factor::Fingerprint);
            }
            if seconds.get().is_multiple_of(PROBE_FACE) {
                locker.probe(Factor::Face);
            }
            glib::ControlFlow::Continue
        }
    });

    locker.main_loop.run();
    if locker.failed.get() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
