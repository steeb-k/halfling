//! niri, seen from the shell: plain state in, a few actions out, and the
//! config files halfling writes for it. Nothing from `niri_ipc` is exposed.
//! No GTK.

mod install;
mod render;
mod state;
mod status;
mod watch;

use std::path::PathBuf;

use halfling_config::{Loaded, Paths};

pub use install::{
    Entry, Outcome, Report, Request, VALIDATE_PATIENCE, Validation, entry_owner, generate,
    user_skipped, validate_with_niri,
};
pub use render::{ENTRY, Files, MARKER, RenderError, USER, render};
pub use state::{OutputState, Snapshot, Workspace};
pub use status::{Record, last_record, record};

/// Generates into niri's own config directory, as the shell and `halflingctl`
/// do, and records the result for `halflingctl niri status`.
pub fn apply(loaded: &Loaded, paths: &Paths, source: &str, request: Request) -> Report {
    let report = match &paths.niri {
        Some(dir) => generate(loaded, dir, request, &validate_with_niri),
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
    /// that thread whenever the snapshot changes. If niri cannot be reached or
    /// the stream drops, the snapshot becomes empty and it retries, until
    /// `on_change` returns false.
    pub fn watch(&self, on_change: impl FnMut(Snapshot) -> bool + Send + 'static) {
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

    /// Focuses the workspace with this [`Workspace::id`]. Does not block.
    pub fn focus_workspace(&self, id: u64) {
        watch::send_action(
            self.socket.clone(),
            niri_ipc::Action::FocusWorkspace {
                reference: niri_ipc::WorkspaceReferenceArg::Id(id),
            },
        );
    }
}
