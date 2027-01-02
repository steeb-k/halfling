//! The protocol of the dropdown terminal, `halfling-terminal`, which has a
//! socket of its own so that it works whether or not the shell does.
//!
//! Security rests on the shape of [`TerminalRequest`]: every request is a bare
//! word with no argument, so there is nothing to say that could be typed into
//! a terminal or name a program to run, and no response carries anything of
//! what a terminal shows.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::Response;

/// Overrides the socket path, used by tests.
pub const SOCKET_ENV: &str = "HALFLING_TERMINAL_SOCKET";
/// The systemd user unit that runs the terminal.
pub const UNIT: &str = "halfling-terminal.service";

/// One JSON string per line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TerminalRequest {
    Toggle,
    Show,
    Hide,
    /// A tab running the configured command, and the terminal shown.
    NewTab,
    /// Show the slide, and put things back as they were.
    Preview,
    /// End the terminal and what runs in it.
    Quit,
    /// The screen is being captured: do not hide for losing the keyboard.
    /// Good for [`HOLD_SECONDS`] only, so the sender says it again.
    Hold,
    /// The capture is over; hiding on a lost keyboard goes on as before.
    Release,
}

/// How long one `Hold` lasts. Should the shell die, the terminal is free
/// again after this.
pub const HOLD_SECONDS: u64 = 6;

impl TerminalRequest {
    /// Whether it is worth starting a terminal that is not running for this.
    pub fn starts(self) -> bool {
        !matches!(self, Self::Hide | Self::Quit | Self::Hold | Self::Release)
    }

    /// Whether it may be done while the session is locked.
    pub fn allowed_locked(self) -> bool {
        matches!(self, Self::Hide | Self::Quit | Self::Release)
    }
}

/// `$XDG_RUNTIME_DIR/halfling/terminal.sock`, a directory only the user can
/// enter.
pub fn socket_path() -> Option<PathBuf> {
    resolve(
        std::env::var_os(SOCKET_ENV),
        std::env::var_os("XDG_RUNTIME_DIR"),
    )
}

fn resolve(
    explicit: Option<std::ffi::OsString>,
    runtime_dir: Option<std::ffi::OsString>,
) -> Option<PathBuf> {
    let set =
        |value: Option<std::ffi::OsString>| value.filter(|v| !v.is_empty()).map(PathBuf::from);
    set(explicit).or_else(|| set(runtime_dir).map(|dir| dir.join("halfling/terminal.sock")))
}

/// Starts the unit, and returns once it says it is ready.
pub fn start_unit() -> Result<(), String> {
    let status = Command::new("systemctl")
        .args(["--user", "start", UNIT])
        .status()
        .map_err(|error| format!("systemctl: {error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!(
            "{UNIT} did not start; see `journalctl --user -u {UNIT}`"
        ))
    }
}

/// Sends `request`, starting the terminal with `start` if it is needed and not
/// there. Blocks.
pub fn send(
    socket: &Path,
    request: TerminalRequest,
    start: impl FnOnce() -> Result<(), String>,
) -> Result<Response, String> {
    match ask(socket, request) {
        Err(error) if not_there(&error) => {
            if !request.starts() {
                return Ok(Response::Ok);
            }
            start()?;
            ask(socket, request).map_err(|error| format!("the terminal: {error}"))
        }
        other => other.map_err(|error| format!("the terminal: {error}")),
    }
}

fn not_there(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
    )
}

fn ask(socket: &Path, request: TerminalRequest) -> io::Result<Response> {
    let stream = std::os::unix::net::UnixStream::connect(socket)?;
    let patience = Some(std::time::Duration::from_secs(10));
    stream.set_read_timeout(patience)?;
    stream.set_write_timeout(patience)?;
    crate::write_message(&stream, &request)?;
    let line = crate::read_line(&mut io::BufReader::new(&stream))?
        .ok_or_else(|| io::Error::other("it closed the connection"))?;
    serde_json::from_str(&line).map_err(io::Error::other)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::os::unix::net::UnixListener;

    use super::*;

    #[test]
    fn a_request_is_a_bare_word_and_nothing_else_is_taken() {
        for (request, text) in [
            (TerminalRequest::Toggle, "\"toggle\""),
            (TerminalRequest::NewTab, "\"new-tab\""),
            (TerminalRequest::Quit, "\"quit\""),
            (TerminalRequest::Hold, "\"hold\""),
            (TerminalRequest::Release, "\"release\""),
        ] {
            assert_eq!(serde_json::to_string(&request).unwrap(), text);
            assert_eq!(
                serde_json::from_str::<TerminalRequest>(text).unwrap(),
                request
            );
        }
        for hostile in [
            r#""run""#,
            r#""toggle; reboot""#,
            r#"{"new-tab":{"command":["sh"]}}"#,
            r#"{"new-tab":"sh"}"#,
            r#"{"request":"toggle","text":"x"}"#,
            r#"["toggle"]"#,
            r#""""#,
        ] {
            assert!(
                serde_json::from_str::<TerminalRequest>(hostile).is_err(),
                "{hostile}"
            );
        }
    }

    #[test]
    fn the_socket_is_in_the_private_runtime_directory() {
        let os = |s: &str| Some(std::ffi::OsString::from(s));
        assert_eq!(
            resolve(None, os("/run/user/1")),
            Some("/run/user/1/halfling/terminal.sock".into())
        );
        assert_eq!(resolve(os("/a"), os("/b")), Some("/a".into()));
        assert_eq!(resolve(None, None), None);
    }

    #[test]
    fn it_is_started_only_when_needed() {
        let dir = std::env::temp_dir().join(format!("halfling-term-ipc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("s");
        let _ = std::fs::remove_file(&socket);

        let started = Cell::new(0);
        let fail = || {
            started.set(started.get() + 1);
            Err("no".to_owned())
        };
        // Nothing to hide or quit where nothing runs.
        assert_eq!(send(&socket, TerminalRequest::Hide, fail), Ok(Response::Ok));
        assert_eq!(send(&socket, TerminalRequest::Quit, fail), Ok(Response::Ok));
        assert_eq!(started.get(), 0);
        assert_eq!(
            send(&socket, TerminalRequest::Toggle, fail),
            Err("no".into())
        );
        assert_eq!(started.get(), 1);

        // Started, and then asked once more.
        let server = std::cell::RefCell::new(None);
        let answer = send(&socket, TerminalRequest::Toggle, || {
            let listener = UnixListener::bind(&socket).unwrap();
            server.replace(Some(std::thread::spawn(move || {
                let (stream, _) = listener.accept().unwrap();
                let line = crate::read_line(&mut io::BufReader::new(&stream)).unwrap();
                assert_eq!(line.as_deref(), Some("\"toggle\""));
                crate::write_message(&stream, &Response::Ok).unwrap();
            })));
            Ok(())
        });
        assert_eq!(answer, Ok(Response::Ok));
        server.into_inner().unwrap().join().unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }
}
