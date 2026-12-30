//! The threads that talk to niri's socket.

use std::io;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use niri_ipc::socket::Socket;
use niri_ipc::{Action, Event, Request, Response};

use crate::screenshot::{self, Features};
use crate::state::{Snapshot, Tracker};

const FIRST_RETRY: Duration = Duration::from_millis(500);
const LAST_RETRY: Duration = Duration::from_secs(10);

/// What the event stream has to say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Seen {
    /// What niri shows now.
    Snapshot(Snapshot),
    /// What this niri offers: asked on each connection, and nothing while
    /// there is none.
    Features(Features),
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
                if !on_change(Seen::Features(Features::default()))
                    || !on_change(Seen::Snapshot(Snapshot::default()))
                {
                    return;
                }
                thread::sleep(retry);
                retry = (retry * 2).min(LAST_RETRY);
            }
        })
        .expect("spawn niri thread");
}

/// Reads events until the stream fails (`Err`) or the consumer is gone (`Ok`).
fn follow(path: &Path, on_seen: &mut impl FnMut(Seen) -> bool) -> io::Result<()> {
    let mut socket = Socket::connect_to(path)?;
    match socket.send(Request::EventStream)? {
        Ok(Response::Handled) => {}
        other => return Err(io::Error::other(format!("unexpected reply: {other:?}"))),
    }
    // Before anything that could lead to a capture.
    if !on_seen(Seen::Features(screenshot::features(path)?)) {
        return Ok(());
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
        let request = Request::Action(action);
        let reply = crate::socket::send::<Response>(&socket, &request, crate::PATIENCE);
        match reply {
            Ok(Ok(_)) => {}
            Ok(Err(message)) => log::warn!("niri refused an action: {message}"),
            Err(error) => log::warn!("could not send an action to niri: {error}"),
        }
    });
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;

    use super::*;

    /// What is seen of a niri that answers the question about features with
    /// `answer`, over two connections.
    fn seen(name: &str, answers: [&'static str; 2]) -> Vec<Features> {
        let path =
            std::env::temp_dir().join(format!("halfling-watch-{name}-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let server = thread::spawn(move || {
            for answer in answers {
                let accept = |reply: &str| {
                    let (mut stream, _) = listener.accept().unwrap();
                    let mut line = String::new();
                    BufReader::new(&stream).read_line(&mut line).unwrap();
                    writeln!(stream, "{reply}").unwrap();
                    stream
                };
                // The stream ends once both have been answered.
                let events = accept(r#"{"Ok":"Handled"}"#);
                drop(accept(answer));
                drop(events);
            }
        });
        let mut features = Vec::new();
        for _ in answers {
            let ended = follow(&path, &mut |seen| {
                if let Seen::Features(offered) = seen {
                    features.push(offered);
                }
                true
            });
            assert!(ended.is_err());
        }
        server.join().unwrap();
        std::fs::remove_file(path).unwrap();
        features
    }

    #[test]
    fn features_are_asked_again_on_each_connection() {
        let patched = r#"{"Ok":{"Features":["screenshot-result"]}}"#;
        let unpatched = r#"{"Err":"error parsing request"}"#;
        let result = Features {
            result: true,
            ..Features::default()
        };
        assert_eq!(
            seen("again", [patched, unpatched]),
            [result, Features::default()]
        );
    }
}
