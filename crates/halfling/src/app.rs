//! The shell's root component: it owns the config and the service handles and
//! keeps one bar per monitor.

use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gdk, glib};
use halfling_config::{ColorScheme, Config, Loaded, Paths, niri::Niri as NiriConfig};
use halfling_ipc::{BarAction, BrightnessAction, ProfileAction, Request, Response, VolumeAction};
use halfling_niri::{Niri, Outcome, OutputState, Snapshot};
use halfling_services::{Error, Services, Subscription, step};
use relm4::{Component, ComponentController, ComponentParts, ComponentSender, Controller};
use relm4::{SimpleComponent, adw};

use crate::bar::{BarInit, BarWindow, Update};
use crate::osd::{self, Osd};
use crate::server::Server;
use crate::style::Styles;
use crate::watch;

#[derive(Debug)]
pub enum Msg {
    Niri(Snapshot),
    /// A service's state changed.
    Service(Update),
    /// The volume was scrolled by this many steps, up being positive.
    ScrollVolume(i32),
    /// Writing niri's files finished.
    Generated(Outcome),
    /// A config file, the stylesheet or `user.kdl` changed.
    FilesChanged,
    MonitorsChanged,
    /// A new monitor's connector name arrived.
    MonitorNamed,
    /// A request from the control socket and where to send the answer.
    Ipc(Request, mpsc::Sender<Response>),
    Quit,
}

pub struct Shell {
    input: relm4::Sender<Msg>,
    paths: Paths,
    config: Config,
    niri: Niri,
    snapshot: Snapshot,
    styles: Styles,
    bars: Vec<(gdk::Monitor, Controller<BarWindow>)>,
    /// Set by `bar show`/`hide`/`toggle`, over `bar.enabled`.
    bar_override: Option<bool>,
    server: Option<Server>,
    /// The problems last logged, so each is logged once.
    reported: Vec<String>,
    /// The `[niri]` config and `user.kdl` contents that niri's files were last
    /// generated from, if that worked. Anything else is tried again at the next
    /// change.
    niri_applied: Option<NiriInput>,
    /// The last generation's result, so each problem is logged once.
    niri_outcome: Option<Outcome>,
    /// What is being generated on another thread.
    niri_running: Option<NiriInput>,
    /// To be generated after that, and whether regardless.
    niri_queued: Option<(Loaded, bool)>,
    /// Answers to `reload`, held until niri's files are written.
    niri_waiting: Vec<(mpsc::Sender<Response>, Response)>,
    services: Services,
    osd: Osd,
    _subscriptions: [Subscription; 4],
}

/// What niri's files depend on.
type NiriInput = (NiriConfig, Option<Vec<u8>>);

impl SimpleComponent for Shell {
    type Init = ();
    type Input = Msg;
    type Output = ();
    type Root = gtk::Window;
    type Widgets = ();

    fn init_root() -> Self::Root {
        gtk::Window::new()
    }

    fn init(
        _init: Self::Init,
        _root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let input = sender.input_sender().clone();

        // Before anything else, so that a second instance does not get far.
        let server = match Server::start(input.clone()) {
            Ok(server) => Some(server),
            Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {
                log::error!("{error}");
                std::process::exit(1);
            }
            Err(error) => {
                log::error!("no control socket, halflingctl will not work: {error}");
                None
            }
        };

        let paths = Paths::from_env();
        let loaded = halfling_config::load(&paths);
        let reported = problems(&loaded);
        log_problems(&loaded, "");

        let services = Services::new();
        let subscriptions = subscribe(&services, &input);
        let niri = Niri::from_env();
        let initial = loaded.clone();
        let mut model = Shell {
            input: input.clone(),
            styles: Styles::new(paths.style.clone()),
            config: loaded.config,
            niri: niri.clone(),
            snapshot: Snapshot::default(),
            bars: Vec::new(),
            bar_override: None,
            server,
            reported,
            niri_applied: None,
            niri_outcome: None,
            niri_running: None,
            niri_queued: None,
            niri_waiting: Vec::new(),
            services,
            osd: Osd::default(),
            _subscriptions: subscriptions,
            paths,
        };
        model.sync_niri(&initial, true);
        model.apply_appearance();
        model.sync_bars();

        let niri_input = input.clone();
        niri.watch(move |snapshot| niri_input.send(Msg::Niri(snapshot)).is_ok());

        let mut watched: Vec<_> = model.paths.files().cloned().collect();
        watched.extend(model.paths.style.clone());
        // Not generated: a fixed user.kdl must be included again, and a broken
        // one left out.
        watched.extend(model.user_kdl());
        let watch_input = input.clone();
        if let Err(error) =
            watch::spawn(watched, move || watch_input.send(Msg::FilesChanged).is_ok())
        {
            log::error!("live reload is off: {error}");
        }

        if let Some(display) = gdk::Display::default() {
            let monitors_input = input.clone();
            display.monitors().connect_items_changed(move |_, _, _, _| {
                // Fails only during shutdown.
                let _ = monitors_input.send(Msg::MonitorsChanged);
            });
        }

        // Stop cleanly, removing the socket.
        for signal in [libc::SIGINT, libc::SIGTERM] {
            let signal_input = input.clone();
            glib::source::unix_signal_add_local(signal, move || {
                let _ = signal_input.send(Msg::Quit);
                glib::ControlFlow::Continue
            });
        }

        ComponentParts { model, widgets: () }
    }

    fn update(&mut self, message: Msg, _sender: ComponentSender<Self>) {
        match message {
            Msg::Niri(snapshot) => {
                self.snapshot = snapshot;
                self.update_bars();
            }
            Msg::Service(update) => {
                for (_, bar) in &self.bars {
                    bar.emit(update.clone());
                }
            }
            Msg::ScrollVolume(steps) => self.scroll_volume(steps),
            Msg::Generated(outcome) => self.generated(outcome),
            Msg::FilesChanged => {
                let _ = self.reload(false);
            }
            Msg::MonitorsChanged => self.sync_bars(),
            Msg::MonitorNamed => self.update_bars(),
            Msg::Ipc(request, reply) => {
                let reload = request == Request::Reload;
                let response = self.handle(request);
                if reload && self.niri_running.is_some() {
                    self.niri_waiting.push((reply, response));
                } else {
                    // The client may have given up.
                    let _ = reply.send(response);
                }
            }
            Msg::Quit => {
                self.server = None;
                relm4::main_application().quit();
            }
        }
    }
}

impl Shell {
    fn handle(&mut self, request: Request) -> Response {
        match request {
            Request::Ping => Response::Pong,
            Request::Version => Response::Version {
                version: env!("CARGO_PKG_VERSION").into(),
            },
            Request::Reload => match self.reload(true) {
                Ok(()) => Response::Ok,
                Err(message) => Response::Error { message },
            },
            Request::Bar { action } => {
                self.bar_override = Some(match action {
                    BarAction::Show => true,
                    BarAction::Hide => false,
                    BarAction::Toggle => !self.bar_visible(),
                });
                self.sync_bars();
                Response::Bar {
                    visible: self.bar_visible(),
                }
            }
            Request::Status => Response::Status(Box::new(self.services.status())),
            Request::Volume { action } => answer(self.volume(action).map(|()| {
                let state = self.services.audio.state();
                self.popup(&osd::volume(&state, self.config.audio.max));
                Response::Ok
            })),
            Request::MicMute => {
                let muted = self.services.audio.state().input_muted;
                answer(
                    self.services
                        .audio
                        .set_input_muted(!muted)
                        .map(|()| Response::Ok),
                )
            }
            Request::Brightness { action } => answer(self.brightness(action).map(|()| {
                self.popup(&osd::brightness(&self.services.brightness.state()));
                Response::Ok
            })),
            Request::PowerProfile { action } => answer(self.power_profile(action)),
            // The server sends `Msg::Quit` once the answer is written.
            Request::Quit => Response::Ok,
        }
    }

    fn volume(&self, action: VolumeAction) -> Result<(), Error> {
        let audio = &self.services.audio;
        let state = audio.state();
        let limits = &self.config.audio;
        let volume = match action {
            VolumeAction::Mute => return audio.set_muted(!state.muted),
            VolumeAction::Up => {
                // As in GNOME, turning it up is asking to hear it.
                if state.muted {
                    audio.set_muted(false)?;
                }
                step::volume_up(state.volume, limits.step, limits.max)
            }
            VolumeAction::Down => step::volume_down(state.volume, limits.step),
            VolumeAction::Set(percent) => step::volume_set(percent, limits.max),
        };
        audio.set_volume(volume)
    }

    /// Scrolling on the bar is its own feedback, so there is no popup.
    fn scroll_volume(&self, steps: i32) {
        let action = if steps > 0 {
            VolumeAction::Up
        } else {
            VolumeAction::Down
        };
        for _ in 0..steps.unsigned_abs().min(20) {
            if let Err(error) = self.volume(action) {
                log::debug!("cannot change the volume: {error}");
                break;
            }
        }
    }

    fn brightness(&self, action: BrightnessAction) -> Result<(), Error> {
        let brightness = &self.services.brightness;
        let level = brightness.state().level;
        let limits = &self.config.brightness;
        brightness.set_level(match action {
            BrightnessAction::Up => step::brightness_up(level, limits.step, limits.min),
            BrightnessAction::Down => step::brightness_down(level, limits.step, limits.min),
            BrightnessAction::Set(percent) => step::brightness_set(percent, limits.min),
        })
    }

    fn power_profile(&self, action: ProfileAction) -> Result<Response, Error> {
        let profiles = &self.services.power_profile;
        let active = match action {
            ProfileAction::Get => profiles
                .state()
                .active
                .ok_or(Error::Unavailable("power-profiles-daemon is not available"))?,
            ProfileAction::Set(name) => {
                profiles.set(&name)?;
                name
            }
            ProfileAction::Cycle => profiles.cycle()?,
        };
        Ok(Response::PowerProfile { active })
    }

    fn popup(&mut self, content: &osd::Content) {
        if self.config.osd.enabled {
            let timeout = Duration::from_millis(self.config.osd.timeout_ms.into());
            self.osd.show(content, timeout);
        }
    }

    fn user_kdl(&self) -> Option<PathBuf> {
        Some(self.paths.niri.as_ref()?.join(halfling_niri::USER))
    }

    /// Brings niri's files in line with the config, if `[niri]` or `user.kdl`
    /// is new or `force` asks for it regardless. Only files that differ are
    /// written, and niri notices those itself. `niri validate` is a program of
    /// its own, so this happens on another thread and [`Self::generated`] gets
    /// the result.
    fn sync_niri(&mut self, loaded: &Loaded, force: bool) {
        // Read before generating: a later edit then differs and is picked up.
        let user = self.user_kdl().and_then(|path| std::fs::read(path).ok());
        let current = (loaded.config.niri.clone(), user);
        if let Some(running) = &self.niri_running {
            let forced = force || self.niri_queued.as_ref().is_some_and(|(_, forced)| *forced);
            // Only the newest matters, and not at all if it is already on its
            // way.
            self.niri_queued = (forced || !loaded.errors.is_empty() || *running != current)
                .then(|| (loaded.clone(), forced));
            return;
        }
        if !force && loaded.errors.is_empty() && self.niri_applied.as_ref() == Some(&current) {
            return;
        }
        let (loaded, paths) = (loaded.clone(), self.paths.clone());
        let input = self.input.clone();
        let spawned = thread::Builder::new()
            .name("niri-config".into())
            .spawn(move || {
                let request = halfling_niri::Request::default();
                let report = halfling_niri::apply(&loaded, &paths, "halfling", request);
                // Fails only during shutdown.
                let _ = input.send(Msg::Generated(report.outcome));
            });
        match spawned {
            Ok(_) => self.niri_running = Some(current),
            Err(error) => log::error!("cannot write niri's config: {error}"),
        }
    }

    fn generated(&mut self, outcome: Outcome) {
        let current = self.niri_running.take();
        let repeated = match (&self.niri_outcome, &outcome) {
            // The same error, whatever was written along with it.
            (
                Some(Outcome::UserError { error: old, .. }),
                Outcome::UserError { error: new, .. },
            ) => old == new,
            (old, new) => old.as_ref() == Some(new),
        };
        match &outcome {
            Outcome::Installed { changed, validated } if !changed.is_empty() => {
                log::info!("niri config written: {}", changed.join(", "));
                if !validated {
                    log::warn!("niri is not on PATH, so its config was not checked");
                }
            }
            Outcome::Installed { .. } | Outcome::Disabled => {}
            _ if repeated => {}
            Outcome::UserError { error, .. } => log::error!(
                "user.kdl has an error, so niri's config leaves it out until it is fixed: {error}"
            ),
            Outcome::Failed { error, fallback } => {
                let kept = if *fallback {
                    "installed the built-in defaults instead"
                } else {
                    "niri's files are unchanged"
                };
                log::error!("cannot write niri's config, {kept}: {error}");
            }
            Outcome::Unmanaged => log::warn!(
                "niri's config.kdl is not halfling's; `halflingctl niri adopt` takes it over"
            ),
            Outcome::Kept { errors } => {
                log::error!("niri's files are unchanged while a config file is rejected: {errors}");
            }
        }
        self.niri_applied = match &outcome {
            Outcome::Installed { .. } | Outcome::UserError { .. } | Outcome::Disabled => current,
            _ => None,
        };
        self.niri_outcome = Some(outcome);

        if let Some((loaded, force)) = self.niri_queued.take() {
            self.sync_niri(&loaded, force);
        }
        if self.niri_running.is_none() {
            for (reply, response) in self.niri_waiting.drain(..) {
                let _ = reply.send(response);
            }
        }
    }

    /// Re-reads the config and stylesheet. If a file is invalid the previous
    /// config stays and the reasons are returned. `force` also regenerates
    /// niri's files when `[niri]` has not changed.
    fn reload(&mut self, force: bool) -> Result<(), String> {
        self.styles.reload_user();

        let loaded = halfling_config::load(&self.paths);
        let problems = problems(&loaded);
        if problems != self.reported {
            let context = if loaded.errors.is_empty() {
                ""
            } else {
                "keeping the previous config: "
            };
            log_problems(&loaded, context);
            self.reported = problems;
        }
        // Before the early return: a rejected file is something to record.
        self.sync_niri(&loaded, force);
        if !loaded.errors.is_empty() {
            let errors: Vec<_> = loaded.errors.iter().map(ToString::to_string).collect();
            return Err(errors.join("\n"));
        }

        if loaded.config != self.config {
            let old = std::mem::replace(&mut self.config, loaded.config);
            log::info!("config reloaded");
            if !self.config.osd.enabled {
                self.osd.hide();
            }
            if old.appearance != self.config.appearance {
                self.apply_appearance();
            }
            if old.bar != self.config.bar {
                if old.bar.enabled != self.config.bar.enabled {
                    self.bar_override = None;
                }
                // Anchors, size and modules all change the surface; start over.
                self.remove_bars(|_| true);
                self.sync_bars();
            }
        }
        Ok(())
    }

    fn apply_appearance(&mut self) {
        let appearance = &self.config.appearance;
        adw::StyleManager::default().set_color_scheme(match appearance.color_scheme {
            // `Default` follows the desktop's preference.
            ColorScheme::System => adw::ColorScheme::Default,
            ColorScheme::Light => adw::ColorScheme::ForceLight,
            ColorScheme::Dark => adw::ColorScheme::ForceDark,
        });
        self.styles.set_font(&appearance.font);
    }

    fn bar_visible(&self) -> bool {
        self.bar_override.unwrap_or(self.config.bar.enabled)
    }

    fn remove_bars(&mut self, gone: impl Fn(&gdk::Monitor) -> bool) {
        self.bars.retain(|(monitor, bar)| {
            let remove = gone(monitor);
            if remove {
                bar.widget().destroy();
            }
            !remove
        });
    }

    /// Gives every bar the current state of its output.
    fn update_bars(&self) {
        for (monitor, bar) in &self.bars {
            bar.emit(Update::Niri(output_state(&self.snapshot, monitor)));
        }
    }

    /// Everything a new bar on this monitor starts from.
    fn current(&self, monitor: &gdk::Monitor) -> Vec<Update> {
        vec![
            Update::Niri(output_state(&self.snapshot, monitor)),
            Update::Audio(self.services.audio.state()),
            Update::Network(self.services.network.state()),
            Update::Bluetooth(self.services.bluetooth.state()),
            Update::Battery(self.services.battery.state()),
        ]
    }

    /// Makes the bars match the monitors and whether bars are wanted.
    fn sync_bars(&mut self) {
        let monitors: Vec<gdk::Monitor> = match gdk::Display::default() {
            Some(display) if self.bar_visible() => display
                .monitors()
                .iter::<gdk::Monitor>()
                .filter_map(Result::ok)
                .collect(),
            _ => Vec::new(),
        };
        self.remove_bars(|monitor| !monitors.contains(monitor));
        for monitor in monitors {
            if self.bars.iter().any(|(known, _)| *known == monitor) {
                continue;
            }
            // GTK lists a new monitor before it knows its connector, and niri
            // may have nothing more to say once the name is there.
            if monitor.connector().is_none() {
                let input = self.input.clone();
                monitor.connect_connector_notify(move |_| {
                    let _ = input.send(Msg::MonitorNamed);
                });
            }
            let bar = BarWindow::builder()
                .launch(BarInit {
                    monitor: monitor.clone(),
                    config: self.config.bar.clone(),
                    niri: self.niri.clone(),
                    shell: self.input.clone(),
                    current: self.current(&monitor),
                })
                .detach();
            self.bars.push((monitor, bar));
        }
    }
}

/// Sends the changes of the services the bar shows to the shell.
fn subscribe(services: &Services, input: &relm4::Sender<Msg>) -> [Subscription; 4] {
    // A failed send happens only during shutdown.
    let send = |input: relm4::Sender<Msg>| {
        move |update| {
            let _ = input.send(Msg::Service(update));
        }
    };
    let (audio, network, bluetooth, battery) = (
        send(input.clone()),
        send(input.clone()),
        send(input.clone()),
        send(input.clone()),
    );
    [
        services
            .audio
            .subscribe(move |state| audio(Update::Audio(state.clone()))),
        services
            .network
            .subscribe(move |state| network(Update::Network(state.clone()))),
        services
            .bluetooth
            .subscribe(move |state| bluetooth(Update::Bluetooth(state.clone()))),
        services
            .battery
            .subscribe(move |state| battery(Update::Battery(state.clone()))),
    ]
}

/// The response to a request on a service.
fn answer(result: Result<Response, Error>) -> Response {
    result.unwrap_or_else(|error| {
        let message = error.to_string();
        match error {
            Error::Unavailable(_) => Response::Unavailable { message },
            Error::Invalid(_) => Response::Error { message },
        }
    })
}

/// What niri says about the output shown on this monitor.
fn output_state(snapshot: &Snapshot, monitor: &gdk::Monitor) -> OutputState {
    monitor
        .connector()
        .and_then(|name| snapshot.outputs.get(name.as_str()).cloned())
        .unwrap_or_default()
}

/// Rejected files are errors and unknown keys warnings, at startup and after.
fn log_problems(loaded: &Loaded, context: &str) {
    for error in &loaded.errors {
        log::error!("{context}{error}");
    }
    for warning in &loaded.warnings {
        log::warn!("{warning}");
    }
}

fn problems(loaded: &Loaded) -> Vec<String> {
    let errors = loaded.errors.iter().map(ToString::to_string);
    let warnings = loaded.warnings.iter().map(ToString::to_string);
    errors.chain(warnings).collect()
}
