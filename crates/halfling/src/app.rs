//! The shell's root component: it owns the config and the service handles and
//! keeps one bar per monitor.

use std::path::PathBuf;
use std::sync::mpsc;

use gtk::prelude::*;
use gtk::{gdk, glib};
use halfling_config::{ColorScheme, Config, Loaded, Paths, niri::Niri as NiriConfig};
use halfling_ipc::{BarAction, Request, Response};
use halfling_niri::{Niri, Outcome, OutputState, Snapshot};
use relm4::{Component, ComponentController, ComponentParts, ComponentSender, Controller};
use relm4::{SimpleComponent, adw};

use crate::bar::{BarInit, BarWindow};
use crate::server::Server;
use crate::style::Styles;
use crate::watch;

#[derive(Debug)]
pub enum Msg {
    Niri(Snapshot),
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
    niri_applied: Option<(NiriConfig, Option<Vec<u8>>)>,
    /// The last generation's result, so each problem is logged once.
    niri_outcome: Option<Outcome>,
}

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
            Msg::FilesChanged => {
                let _ = self.reload(false);
            }
            Msg::MonitorsChanged => self.sync_bars(),
            Msg::MonitorNamed => self.update_bars(),
            Msg::Ipc(request, reply) => {
                let response = self.handle(request);
                // The client may have given up.
                let _ = reply.send(response);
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
            // The server sends `Msg::Quit` once the answer is written.
            Request::Quit => Response::Ok,
        }
    }

    fn user_kdl(&self) -> Option<PathBuf> {
        Some(self.paths.niri.as_ref()?.join(halfling_niri::USER))
    }

    /// Brings niri's files in line with the config, if `[niri]` or `user.kdl`
    /// is new or `force` asks for it regardless. Only files that differ are written, and
    /// niri notices those itself.
    fn sync_niri(&mut self, loaded: &Loaded, force: bool) {
        let niri = &loaded.config.niri;
        // Read before generating: a later edit then differs and is picked up.
        let user = self.user_kdl().and_then(|path| std::fs::read(path).ok());
        let current = Some((niri.clone(), user));
        if !force && loaded.errors.is_empty() && self.niri_applied == current {
            return;
        }
        let request = halfling_niri::Request::default();
        let outcome = halfling_niri::apply(loaded, &self.paths, "halfling", request).outcome;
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
            bar.emit(output_state(&self.snapshot, monitor));
        }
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
                    state: output_state(&self.snapshot, &monitor),
                })
                .detach();
            self.bars.push((monitor, bar));
        }
    }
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
