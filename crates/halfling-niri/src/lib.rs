//! niri, seen from the shell: plain state in, a few actions out. Nothing from
//! `niri_ipc` is exposed. No GTK.

mod state;
mod watch;

use std::path::PathBuf;

pub use state::{OutputState, Snapshot, Workspace};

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
