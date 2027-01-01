//! Carries out what the state machine says. Everything that happens arrives as
//! a [`Msg`] on one channel.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use futures_channel::mpsc::{self, UnboundedSender};
use futures_util::StreamExt;
use gtk::{gio, glib};

use halfling_auth::greeter;
use halfling_auth::secret::Secret;
use halfling_config::{Config, Origins, Paths, SYSTEM_CONFIG, SYSTEM_CONFIG_ENV};
use halfling_greeter::accounts::{self, Account, usable_name};
use halfling_greeter::ipc::{self, Client, Heard, Request};
use halfling_greeter::machine::{Action, Event, Machine};
use halfling_greeter::remember::{Memory, STATE_DIR};
use halfling_greeter::runtime::Runtime;
use halfling_greeter::sessions::{self, HALFLING, Session};
use halfling_greeter::workers;

use crate::ui::{Input, Power, System, Ui};

/// Left for `halfling-greeter-session` to see that niri ended because somebody
/// logged in.
const DONE: &str = "halfling-greeter.done";

enum Msg {
    Heard(Heard),
    Input(Input),
    Tick,
}

/// Only the system's settings: there is no user yet, and no home is read.
fn paths() -> Paths {
    Paths {
        system: std::env::var_os(SYSTEM_CONFIG_ENV)
            .map(PathBuf::from)
            .unwrap_or_else(|| SYSTEM_CONFIG.into()),
        user: None,
        style: None,
        niri: None,
        state: None,
    }
}

fn load() -> (Config, Origins) {
    let paths = paths();
    let loaded = halfling_config::load(&paths);
    for error in &loaded.errors {
        log::warn!("{error}");
    }
    let origins = Origins::load(&paths, &loaded);
    (loaded.config, origins)
}

pub fn write_niri_config(to: &Path) -> ExitCode {
    let (config, origins) = load();
    let program = std::env::current_exe()
        .ok()
        // Under Nix this is the unwrapped program; the wrapper is beside it.
        .map(|path| {
            path.with_file_name("halfling-greeter")
                .to_string_lossy()
                .into_owned()
        });
    let program = std::env::var("HALFLING_GREETER")
        .ok()
        .or(program)
        .unwrap_or_else(|| "halfling-greeter".into());
    let ignore_swipes =
        halfling_niri::gestures::lock_understood(&halfling_niri::validate_with_niri);
    let text = halfling_greeter::niri::config(
        &config,
        &origins,
        &program,
        ignore_swipes,
        &halfling_niri::computer_keyboard,
    );
    match std::fs::write(to, text) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            log::error!("cannot write {}: {error}", to.display());
            ExitCode::FAILURE
        }
    }
}

/// For `halfling-greeter-session`, before it hands over to another prompt.
pub fn cancel_session() -> ExitCode {
    let Some(socket) = std::env::var_os("GREETD_SOCK") else {
        log::error!("GREETD_SOCK is not set");
        return ExitCode::FAILURE;
    };
    match ipc::cancel(Path::new(&socket)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            log::warn!("cannot cancel the last session: {error}");
            ExitCode::FAILURE
        }
    }
}

struct Greeter {
    machine: RefCell<Machine>,
    client: Client,
    runtime: Runtime,
    ui: Rc<Ui>,
    sessions: Vec<Session>,
    memory: RefCell<Memory>,
    /// What was entered, until greetd asks for it.
    secret: RefCell<Option<Secret>>,
    bus: RefCell<Option<gio::DBusConnection>>,
    main_loop: glib::MainLoop,
    /// greetd's process id, to look for its worker when it is slow.
    greetd: Option<u32>,
    done: Cell<bool>,
    sender: UnboundedSender<Msg>,
}

impl Greeter {
    fn handle(&self, message: Msg) {
        match message {
            Msg::Heard(Heard::Connected) => self.step(Event::Connected),
            Msg::Heard(Heard::Reply(reply)) => self.step(Event::Reply(reply)),
            Msg::Heard(Heard::Lost(why)) => {
                log::warn!("greetd: {why}");
                self.step(Event::Lost);
            }
            Msg::Tick => {
                let due = self
                    .machine
                    .borrow()
                    .next_deadline()
                    .is_some_and(|at| Instant::now() >= at);
                if due {
                    self.step(Event::Tick);
                }
                let awaiting = self.machine.borrow().awaiting();
                if awaiting && let Some(greetd) = self.greetd {
                    let found = workers::look(Path::new("/proc"), greetd);
                    self.step(Event::Workers(found));
                }
                self.ui.tick();
            }
            Msg::Input(Input::Show(name)) => {
                if !usable_name(&name) {
                    return;
                }
                let account = self.ui.account(&name);
                self.ui.set_user(&account);
                self.ui.set_session(sessions::choose(
                    &self.sessions,
                    self.memory.borrow().sessions.get(&name).map(String::as_str),
                ));
                self.step(Event::Show(name));
            }
            Msg::Input(Input::Leave) => self.step(Event::Leave),
            Msg::Input(Input::Submit(secret)) => {
                // Not over one that is waiting to be sent.
                if !self.machine.borrow().view().checking {
                    self.secret.replace(Some(secret));
                    self.step(Event::Submit);
                }
            }
            Msg::Input(Input::TooLong) => self.ui.too_long(),
            Msg::Input(Input::Enter) => self.step(Event::Enter),
            Msg::Input(Input::Escape { empty }) => self.step(Event::Escape { empty }),
            Msg::Input(Input::Entry { empty }) => self.step(Event::Entry { empty }),
            Msg::Input(Input::Activity) => self.step(Event::Activity),
            Msg::Input(Input::Power(power)) => self.power(power),
        }
    }

    fn step(&self, event: Event) {
        let actions = self.machine.borrow_mut().handle(event, Instant::now());
        for action in actions {
            self.carry_out(action);
        }
        self.ui.show(self.machine.borrow().view());
    }

    fn carry_out(&self, action: Action) {
        match action {
            Action::Connect => self.client.connect(),
            Action::Create(username) => {
                self.runtime.forget_confirmation();
                self.client.send(Request::CreateSession { username });
            }
            Action::Cancel => self.client.send(Request::CancelSession),
            Action::SendEntered => {
                let secret = self.secret.take().unwrap_or_default();
                self.client.send(Request::Answer(Some(secret)));
            }
            Action::Acknowledge => self.client.send(Request::Answer(None)),
            Action::SendEmpty => self.client.send(Request::Answer(Some(Secret::new()))),
            Action::Start => {
                let session = &self.sessions[self.ui.session().min(self.sessions.len() - 1)];
                self.client.send(Request::StartSession {
                    cmd: vec![session.shell_command()],
                    env: session.environment(),
                });
            }
            Action::PasswordOnly(on) => self.runtime.password_only(on),
            Action::FaceWaits(on) => self.runtime.face_waits(on),
            Action::Confirm => self.runtime.confirm(),
            Action::Recover => {
                log::error!("greetd is not answering; asking for it to be restarted");
                self.runtime.recover();
            }
            Action::Forget => {
                self.secret.replace(None);
            }
            Action::ClearEntry => self.ui.clear_entry(),
            Action::Shake(factor) => self.ui.shake(factor),
            Action::Remember(user) => {
                let session = &self.sessions[self.ui.session().min(self.sessions.len() - 1)];
                let mut memory = self.memory.borrow_mut();
                memory.note(&user, &session.id);
                if let Err(error) = memory.save(Path::new(STATE_DIR)) {
                    log::warn!("cannot remember the user: {error}");
                }
            }
            Action::Quit => {
                if let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR")
                    && let Err(error) = std::fs::write(Path::new(&dir).join(DONE), "")
                {
                    log::warn!("cannot note the login: {error}");
                }
                self.done.set(true);
                let main_loop = self.main_loop.clone();
                self.ui.leave(move || main_loop.quit());
            }
        }
    }

    fn power(&self, power: Power) {
        let Some(bus) = self.bus.borrow().clone() else {
            self.ui.failed("The system bus cannot be reached");
            return;
        };
        let ui = self.ui.clone();
        bus.call(
            Some("org.freedesktop.login1"),
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
            power.method(),
            Some(&(false,).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            -1,
            gio::Cancellable::NONE,
            move |result| {
                if let Err(error) = result {
                    log::warn!("{}: {error}", power.method());
                    ui.failed(&format!("{} failed", power.name()));
                }
            },
        );
    }
}

/// The session offered when no file says there is one.
fn fallback_session() -> Session {
    Session {
        id: HALFLING.into(),
        name: HALFLING.into(),
        command: vec!["halfling-session".into()],
        desktops: vec!["niri".into()],
    }
}

/// Whether the clock of the bar, where the system sets one, has twelve hours.
fn time_format(config: &Config) -> &'static str {
    let format = &config.bar.clock.format;
    if ["%I", "%-I", "%l", "%r", "%p", "%P"]
        .iter()
        .any(|code| format.contains(code))
    {
        "%-I:%M %p"
    } else {
        "%H:%M"
    }
}

pub fn run() -> ExitCode {
    // Before anything: an earlier login screen's flag must not stay.
    let runtime = Runtime::open(&greeter::runtime_dir());

    glib::set_prgname(Some("halfling-greeter"));
    if let Err(error) = adw::init() {
        log::error!("cannot start GTK: {error}");
        return ExitCode::FAILURE;
    }
    if let Some(settings) = gtk::Settings::default() {
        settings.set_gtk_enable_primary_paste(false);
    }
    let (config, _) = load();
    halfling_screen::style(&config, "halfling-greeter");
    gtk::Window::set_default_icon_name(halfling_config::logo::ICON_NAME);

    let data = [
        std::env::var("HALFLING_SESSION_DATA").ok(),
        std::env::var("XDG_DATA_DIRS").ok(),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(":");
    let default = match config.greeter.default_session.as_str() {
        "" => HALFLING,
        other => other,
    };
    let mut sessions = sessions::discover(&sessions::directories(Some(&data)), default);
    if sessions.is_empty() {
        log::warn!("no session files were found; offering halfling");
        sessions.push(fallback_session());
    }

    let accounts = accounts::read();
    let memory = Memory::load(Path::new(STATE_DIR));
    let listed = config.greeter.show_user_list && !accounts.is_empty();
    // The last user, or the first.
    let first: Option<Account> = listed.then(|| {
        memory
            .last_user
            .as_ref()
            .and_then(|last| accounts.iter().find(|account| account.name == *last))
            .unwrap_or(&accounts[0])
            .clone()
    });

    let (sender, mut messages) = mpsc::unbounded();
    let ui = Ui::new(
        if listed { accounts } else { Vec::new() },
        &sessions,
        time_format(&config),
        System {
            wallpapers: config.wallpaper.enabled && config.wallpaper.use_on_login,
            accent: config.appearance.accent,
            show_logo: config.greeter.show_logo,
            animate: config.niri.animations.enabled,
        },
        {
            let sender = sender.clone();
            move |input| {
                let _ = sender.unbounded_send(Msg::Input(input));
            }
        },
    );
    let client = {
        let sender = sender.clone();
        Client::start(
            std::env::var_os("GREETD_SOCK").map(PathBuf::from),
            move |heard| {
                let _ = sender.unbounded_send(Msg::Heard(heard));
            },
        )
    };
    let client = match client {
        Ok(client) => client,
        Err(error) => {
            log::error!("cannot start a thread: {error}");
            return ExitCode::FAILURE;
        }
    };

    let (machine, actions) = Machine::new();
    let greeter = Rc::new(Greeter {
        machine: RefCell::new(machine),
        client,
        runtime,
        ui: ui.clone(),
        sessions,
        memory: RefCell::new(memory),
        secret: RefCell::default(),
        bus: RefCell::default(),
        main_loop: glib::MainLoop::new(None, false),
        greetd: std::env::var_os("GREETD_SOCK")
            .and_then(|socket| workers::greetd_pid(Path::new(&socket))),
        done: Cell::new(false),
        sender: sender.clone(),
    });

    gio::bus_get(gio::BusType::System, gio::Cancellable::NONE, {
        let greeter = greeter.clone();
        move |bus| match bus {
            Ok(bus) => {
                greeter.bus.replace(Some(bus));
            }
            Err(error) => log::warn!("no system bus: {error}"),
        }
    });
    halfling_screen::watch_keyboard({
        let ui = ui.clone();
        move |caps_lock, layout| ui.set_keyboard(caps_lock, layout)
    });

    ui.present(first.is_none());
    for action in actions {
        greeter.carry_out(action);
    }
    if let Some(account) = first {
        greeter.handle(Msg::Input(Input::Show(account.name)));
    }
    ui.tick();

    glib::spawn_future_local({
        let greeter = greeter.clone();
        async move {
            while let Some(message) = messages.next().await {
                greeter.handle(message);
                if greeter.done.get() {
                    break;
                }
            }
        }
    });
    glib::timeout_add_local(Duration::from_secs(1), {
        let sender = greeter.sender.clone();
        move || {
            let _ = sender.unbounded_send(Msg::Tick);
            glib::ControlFlow::Continue
        }
    });

    greeter.main_loop.run();
    ExitCode::SUCCESS
}
