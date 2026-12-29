//! The threads that talk to niri's socket.

use std::io;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use niri_ipc::socket::Socket;
use niri_ipc::{Action, Event, Request, Response};

use crate::state::{Snapshot, Tracker};

const FIRST_RETRY: Duration = Duration::from_millis(500);
const LAST_RETRY: Duration = Duration::from_secs(10);

/// What the event stream has to say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Seen {
    /// What niri shows now.
    Snapshot(Snapshot),
    /// niri has taken a screenshot; the path is that of the file, if one was
    /// written.
    Captured(Option<String>),
}

pub(crate) fn spawn(
    socket: Option<PathBuf>,
    mut on_change: impl FnMut(Seen) -> bool + Send + 'static,
) {
    thread::Builder::new()
        .name("niri-events".into())
        .spawn(move || {
            let Some(socket) = socket else {
                // The variable cannot appear later in this process.
                log::warn!("NIRI_SOCKET is not set; no workspaces or window titles");
                on_change(Seen::Snapshot(Snapshot::default()));
                return;
            };
            let mut retry = FIRST_RETRY;
            let mut reported = false;
            loop {
                let mut last = None;
                // niri's state helper panics on an inconsistent stream; start
                // over rather than losing the thread.
                let result = panic::catch_unwind(AssertUnwindSafe(|| {
                    follow(&socket, &mut |seen: Seen| {
                        retry = FIRST_RETRY;
                        reported = false;
                        if let Seen::Snapshot(snapshot) = &seen {
                            if last.as_ref() == Some(snapshot) {
                                return true;
                            }
                            last = Some(snapshot.clone());
                        }
                        on_change(seen)
                    })
                }));
                match result {
                    Ok(Ok(())) => return,
                    Ok(Err(error)) if !reported => {
                        log::warn!("lost niri ({error}); retrying");
                        reported = true;
                    }
                    Ok(Err(error)) => log::debug!("niri still unreachable: {error}"),
                    Err(_) => log::error!("niri event stream was inconsistent; reconnecting"),
                }
                if !on_change(Seen::Snapshot(Snapshot::default())) {
                    return;
                }
                thread::sleep(retry);
                retry = (retry * 2).min(LAST_RETRY);
            }
        })
        .expect("spawn niri thread");
}

/// Reads events until the stream fails (`Err`) or the consumer is gone (`Ok`).
fn follow(socket: &Path, on_seen: &mut impl FnMut(Seen) -> bool) -> io::Result<()> {
    let mut socket = Socket::connect_to(socket)?;
    match socket.send(Request::EventStream)? {
        Ok(Response::Handled) => {}
        other => return Err(io::Error::other(format!("unexpected reply: {other:?}"))),
    }
    let mut read_event = socket.read_events();
    let mut tracker = Tracker::default();
    loop {
        match read_event() {
            Ok(Event::ScreenshotCaptured { path }) => {
                if !on_seen(Seen::Captured(path)) {
                    return Ok(());
                }
            }
            Ok(event) => {
                tracker.apply(event);
                if !on_seen(Seen::Snapshot(tracker.snapshot())) {
                    return Ok(());
                }
            }
            // An event this niri-ipc version does not know. The line is consumed.
            Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                log::debug!("skipping an unreadable niri event: {error}");
            }
            Err(error) => return Err(error),
        }
    }
}

pub(crate) fn send_action(socket: Option<PathBuf>, action: Action) {
    let Some(socket) = socket else { return };
    thread::spawn(move || {
        let reply = crate::socket::send(&socket, &Request::Action(action), crate::PATIENCE);
        match reply {
            Ok(Ok(_)) => {}
            Ok(Err(message)) => log::warn!("niri refused an action: {message}"),
            Err(error) => log::warn!("could not send an action to niri: {error}"),
        }
    });
}
