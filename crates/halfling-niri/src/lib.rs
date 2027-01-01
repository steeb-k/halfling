//! niri, seen from the shell: plain state in, a few actions out, and the
//! config files halfling writes for it. Nothing from `niri_ipc` is exposed.
//! No GTK.

mod computer;
mod displays;
pub mod gestures;
mod install;
pub mod maximize;
pub mod memory;
mod overview_search;
mod render;
pub mod rules;
mod screenshot;
mod socket;
mod state;
mod status;
mod user;
mod watch;
mod windows;

use std::io;
use std::path::{Path, PathBuf};

use halfling_config::{Loaded, Paths};
use halfling_ipc::display::Display;

pub mod blur;

pub use computer::{Computer, fill as fill_computer_keyboard, read as computer_keyboard};
pub use displays::{Verdict, check_change, config_key, differences, named, user_output_names};
pub use install::{
    Entry, Outcome, Report, Request, VALIDATE_PATIENCE, Validation, entry_owner, generate,
    user_skipped, validate_with_niri,
};
pub use render::{ENTRY, Files, MARKER, RenderError, USER, render};
pub use screenshot::{Features, Screenshot, Shot, ShotResult};
pub use socket::PATIENCE;
pub use state::{OutputState, Snapshot, Workspace};
pub use status::{Record, last_record, record};
pub use user::{UserKdl, check_config, check_config_with_niri};
pub use watch::Seen;
pub use windows::{Desktop, OpenWindow, PICK_PATIENCE, Place};

/// How often to start over because the config changed while it was applied.
/// Each round is owed to an edit by someone else, who does the same.
const ROUNDS: usize = 5;

/// Generates into niri's own config directory, as the shell and `halflingctl`
/// do, and records the result for `halflingctl niri status`.
///
/// Whoever writes last may have read the config first, and would leave an
/// older state behind for good. So the config is read again afterwards.
pub fn apply(loaded: &Loaded, paths: &Paths, source: &str, request: Request) -> Report {
    // Unpatched niri rejects the section, and with it the whole config.
    let request = Request {
        swipes: request.swipes || gestures::supported(),
        swipe_lock: request.swipe_lock || gestures::lock_supported(),
        swipe_lock_only: request.swipe_lock_only || gestures::lock_only_supported(),
        maximize_request: request.maximize_request || maximize::supported(),
        window_memory: request.window_memory || memory::supported(),
        ..request
    };
    let report = match &paths.niri {
        Some(dir) => generate_latest(
            loaded,
            &|| halfling_config::load(paths),
            dir,
            request,
            &computer::read,
            &validate_with_niri,
        ),
        None => Report {
            outcome: Outcome::Failed {
                error: "neither XDG_CONFIG_HOME nor HOME is set".into(),
                fallback: false,
            },
            backup: None,
        },
    };
    if !request.dry_run
        && let Some(state) = &paths.state
        && let Err(error) = record(state, source, &report.outcome)
    {
        log::warn!("cannot record the result in {}: {error}", state.display());
    }
    report
}

fn generate_latest(
    loaded: &Loaded,
    reload: &dyn Fn() -> Loaded,
    dir: &Path,
    request: Request,
    computer: &dyn Fn() -> Option<Computer>,
    validate: &dyn Fn(&Path) -> Validation,
) -> Report {
    let mut report = generate(loaded, dir, request, computer, validate);
    if request.dry_run {
        return report;
    }
    let mut used = loaded.clone();
    for _ in 1..ROUNDS {
        let now = reload();
        // A rejected file changes nothing about what is in place.
        if now.config == used.config || !now.errors.is_empty() {
            break;
        }
        let again = generate(&now, dir, request, computer, validate);
        report = Report {
            outcome: again.outcome,
            backup: report.backup.or(again.backup),
        };
        used = now;
    }
    report
}

fn unexpected(response: &niri_ipc::Response) -> io::Error {
    io::Error::other(format!("unexpected reply from niri: {response:?}"))
}

/// The `screenshot-path` of the user's `user.kdl` in niri's directory `dir`,
/// which wins over halfling's: `Some(None)` is `null`, saving nothing. `None`
/// if it sets none, or if the file is left out for an error.
pub fn user_screenshot_path(dir: &Path) -> Option<Option<String>> {
    // Included only by an entry of halfling's, and not by one that skips it.
    if entry_owner(dir) != Entry::Ours || user_skipped(dir) {
        return None;
    }
    displays::user_screenshot_path_in(&dir.join(USER), displays::INCLUDE_DEPTH)
}

/// A handle on the running compositor. Cheap to clone.
#[derive(Debug, Clone)]
pub struct Niri {
    socket: Option<PathBuf>,
}

impl Niri {
    /// Uses `$NIRI_SOCKET`.
    pub fn from_env() -> Self {
        Self {
            socket: std::env::var_os(niri_ipc::socket::SOCKET_PATH_ENV).map(PathBuf::from),
        }
    }

    /// Follows niri's event stream on a new thread, calling `on_change` from
    /// that thread whenever the snapshot changes or a screenshot is taken. If niri cannot be reached or
    /// the stream drops, the snapshot becomes empty and it retries, until
    /// `on_change` returns false.
    pub fn watch(&self, on_change: impl FnMut(Seen) -> bool + Send + 'static) {
        watch::spawn(self.socket.clone(), on_change);
    }

    /// Has niri run `command` through `sh -c`, so that it outlives halfling.
    /// Does not block. False if there is no niri to ask.
    pub fn spawn_sh(&self, command: &str) -> bool {
        watch::send_action(
            self.socket.clone(),
            niri_ipc::Action::SpawnSh {
                command: command.to_owned(),
            },
        );
        self.socket.is_some()
    }

    /// Ends the session, without niri asking again. Does not block. False if
    /// there is no niri to ask.
    pub fn quit(&self) -> bool {
        watch::send_action(
            self.socket.clone(),
            niri_ipc::Action::Quit {
                skip_confirmation: true,
            },
        );
        self.socket.is_some()
    }

    /// Turns every display off, until input or [`Self::power_on_displays`].
    /// Does not block.
    pub fn power_off_displays(&self) {
        watch::send_action(self.socket.clone(), niri_ipc::Action::PowerOffMonitors {});
    }

    /// Does not block.
    pub fn power_on_displays(&self) {
        watch::send_action(self.socket.clone(), niri_ipc::Action::PowerOnMonitors {});
    }

    /// Every connected output, by connector name. Blocks: not for a main loop.
    pub fn displays(&self) -> io::Result<Vec<Display>> {
        match self.ask(niri_ipc::Request::Outputs)? {
            niri_ipc::Response::Outputs(outputs) => Ok(displays::from_niri(outputs)),
            other => Err(unexpected(&other)),
        }
    }

    /// The connector of the focused output. Blocks.
    pub fn focused_output(&self) -> io::Result<Option<String>> {
        match self.ask(niri_ipc::Request::FocusedOutput)? {
            niri_ipc::Response::FocusedOutput(output) => Ok(output.map(|output| output.name)),
            other => Err(unexpected(&other)),
        }
    }

    /// The running niri's version. Blocks.
    pub fn version(&self) -> io::Result<String> {
        match self.ask(niri_ipc::Request::Version)? {
            niri_ipc::Response::Version(version) => Ok(version),
            other => Err(unexpected(&other)),
        }
    }

    /// Focuses a window of the application with this id, if it has one.
    /// Blocks.
    pub fn focus_app(&self, app_id: &str) -> io::Result<()> {
        let windows = match self.ask(niri_ipc::Request::Windows)? {
            niri_ipc::Response::Windows(windows) => windows,
            other => return Err(unexpected(&other)),
        };
        if let Some(window) = windows
            .iter()
            .find(|window| window.app_id.as_deref() == Some(app_id))
        {
            let action = niri_ipc::Action::FocusWindow { id: window.id };
            self.ask(niri_ipc::Request::Action(action))?;
        }
        Ok(())
    }

    /// Has niri start a program, so that it is not halfling's child. Does not
    /// block. False if there is no niri to ask.
    /// Does nothing if the overview is closed.
    pub fn close_overview(&self) {
        watch::send_action(self.socket.clone(), niri_ipc::Action::CloseOverview {});
    }

    pub fn spawn(&self, command: Vec<String>) -> bool {
        watch::send_action(self.socket.clone(), niri_ipc::Action::Spawn { command });
        self.socket.is_some()
    }

    /// Makes the output with this connector name the focused one. Blocks.
    pub fn focus_output(&self, name: &str) -> io::Result<()> {
        self.act(niri_ipc::Action::FocusMonitor {
            output: name.to_owned(),
        })
    }

    fn act(&self, action: niri_ipc::Action) -> io::Result<()> {
        self.ask(niri_ipc::Request::Action(action)).map(drop)
    }

    /// One request and its answer, given up on after [`PATIENCE`].
    fn ask(&self, request: niri_ipc::Request) -> io::Result<niri_ipc::Response> {
        self.ask_within(request, PATIENCE)
    }

    fn ask_within(
        &self,
        request: niri_ipc::Request,
        patience: std::time::Duration,
    ) -> io::Result<niri_ipc::Response> {
        socket::send(self.path()?, &request, patience)?.map_err(io::Error::other)
    }

    fn path(&self) -> io::Result<&Path> {
        self.socket
            .as_deref()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "NIRI_SOCKET is not set"))
    }

    /// Focuses the workspace with this [`Workspace::id`]. Does not block.
    pub fn focus_workspace(&self, id: u64) {
        watch::send_action(
            self.socket.clone(),
            niri_ipc::Action::FocusWorkspace {
                reference: niri_ipc::WorkspaceReferenceArg::Id(id),
                skip_animation: false,
            },
        );
    }
}
