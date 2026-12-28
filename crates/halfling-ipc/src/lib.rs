//! The protocol between `halflingctl` and the shell: a Unix socket carrying one
//! JSON object per line each way. No GTK.

use std::env;
use std::fmt;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

pub mod state;

/// Overrides the socket path, used by tests.
pub const SOCKET_ENV: &str = "HALFLING_SOCKET";

/// Longest line either side accepts, newline included.
const MAX_LINE: u64 = 64 * 1024;

/// How long `request`'s sender waits for the answer. Longer than
/// [`server_patience`], so that the shell's own explanation arrives.
pub fn client_patience(request: &Request) -> Duration {
    server_patience(request) + Duration::from_secs(1)
}

/// How long the shell's control socket waits for its main loop to answer. A
/// reload is answered once niri's files are written, and each generation may
/// wait out `niri validate`; one can already be running when it is asked for.
pub fn server_patience(request: &Request) -> Duration {
    match request {
        Request::Reload => Duration::from_secs(14),
        _ => Duration::from_secs(4),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "request", rename_all = "kebab-case")]
pub enum Request {
    Ping,
    Version,
    /// Re-read the config files and the stylesheet now.
    Reload,
    Bar {
        action: BarAction,
    },
    /// Every service's state.
    Status,
    Volume {
        action: VolumeAction,
    },
    /// Toggle the default input's mute.
    MicMute,
    QuickSettings {
        action: QuickSettingsAction,
    },
    /// Lock the screen.
    Lock,
    Brightness {
        action: BrightnessAction,
    },
    PowerProfile {
        action: ProfileAction,
    },
    Quit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VolumeAction {
    Up,
    Down,
    /// Toggle.
    Mute,
    /// Percent.
    Set(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BrightnessAction {
    Up,
    Down,
    /// Percent.
    Set(u32),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProfileAction {
    Get,
    Set(String),
    /// Activate the profile after the active one.
    Cycle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QuickSettingsAction {
    Toggle,
    Show {
        /// What to open with; `None` for just the panel.
        page: Option<Page>,
    },
    Hide,
}

/// A part of the quick settings panel that can be opened directly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Page {
    /// The power menu.
    Power,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BarAction {
    Toggle,
    Show,
    Hide,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "response", rename_all = "kebab-case")]
pub enum Response {
    Ok,
    Pong,
    Version {
        version: String,
    },
    Bar {
        visible: bool,
    },
    Error {
        message: String,
    },
    /// What the request needs is missing on this machine.
    Unavailable {
        message: String,
    },
    Status(Box<state::Status>),
    PowerProfile {
        active: String,
    },
}

/// `$HALFLING_SOCKET`, or else `$XDG_RUNTIME_DIR/halfling.sock`.
pub fn socket_path() -> Option<PathBuf> {
    resolve_socket(env::var_os(SOCKET_ENV), env::var_os("XDG_RUNTIME_DIR"))
}

fn resolve_socket(
    explicit: Option<std::ffi::OsString>,
    runtime_dir: Option<std::ffi::OsString>,
) -> Option<PathBuf> {
    let set =
        |value: Option<std::ffi::OsString>| value.filter(|v| !v.is_empty()).map(PathBuf::from);
    set(explicit).or_else(|| set(runtime_dir).map(|dir| dir.join("halfling.sock")))
}

/// Writes one message as a line.
pub fn write_message(mut to: impl Write, message: &impl Serialize) -> io::Result<()> {
    let mut line = serde_json::to_string(message)?;
    line.push('\n');
    to.write_all(line.as_bytes())?;
    to.flush()
}

/// Reads one line, without its newline. `None` at end of stream.
pub fn read_line(from: impl BufRead) -> io::Result<Option<String>> {
    let mut line = String::new();
    if from.take(MAX_LINE).read_line(&mut line)? == 0 {
        return Ok(None);
    }
    if line.ends_with('\n') {
        line.pop();
    } else if line.len() as u64 >= MAX_LINE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "message too long",
        ));
    }
    Ok(Some(line))
}

#[derive(Debug)]
pub enum ClientError {
    /// Nothing is listening on the socket.
    NotRunning,
    Io(io::Error),
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotRunning => f.write_str("halfling is not running"),
            Self::Io(error) => write!(f, "talking to halfling: {error}"),
        }
    }
}

impl std::error::Error for ClientError {}

impl From<io::Error> for ClientError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Sends one request and waits for the answer. Returns the response both
/// parsed and as the raw line.
pub fn send(socket: &Path, request: &Request) -> Result<(Response, String), ClientError> {
    let stream = UnixStream::connect(socket).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => ClientError::NotRunning,
        _ => ClientError::Io(error),
    })?;
    let patience = client_patience(request);
    stream.set_read_timeout(Some(patience))?;
    stream.set_write_timeout(Some(patience))?;
    write_message(&stream, request)?;

    let line = read_line(BufReader::new(&stream))?.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "connection closed without an answer",
        )
    })?;
    let response = serde_json::from_str(&line).map_err(io::Error::from)?;
    Ok((response, line))
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixListener;

    use super::*;

    fn round_trip<T>(value: T, wire: &str)
    where
        T: Serialize + for<'de> Deserialize<'de> + PartialEq + fmt::Debug,
    {
        assert_eq!(serde_json::to_string(&value).unwrap(), wire);
        assert_eq!(serde_json::from_str::<T>(wire).unwrap(), value);
    }

    #[test]
    fn requests_on_the_wire() {
        round_trip(Request::Ping, r#"{"request":"ping"}"#);
        round_trip(Request::Version, r#"{"request":"version"}"#);
        round_trip(Request::Reload, r#"{"request":"reload"}"#);
        round_trip(Request::Quit, r#"{"request":"quit"}"#);
        round_trip(
            Request::Bar {
                action: BarAction::Toggle,
            },
            r#"{"request":"bar","action":"toggle"}"#,
        );
    }

    #[test]
    fn service_requests_on_the_wire() {
        round_trip(Request::Status, r#"{"request":"status"}"#);
        round_trip(Request::MicMute, r#"{"request":"mic-mute"}"#);
        for (action, wire) in [
            (VolumeAction::Up, r#""up""#),
            (VolumeAction::Down, r#""down""#),
            (VolumeAction::Mute, r#""mute""#),
            (VolumeAction::Set(40), r#"{"set":40}"#),
        ] {
            round_trip(
                Request::Volume { action },
                &format!(r#"{{"request":"volume","action":{wire}}}"#),
            );
        }
        for (action, wire) in [
            (BrightnessAction::Up, r#""up""#),
            (BrightnessAction::Down, r#""down""#),
            (BrightnessAction::Set(5), r#"{"set":5}"#),
        ] {
            round_trip(
                Request::Brightness { action },
                &format!(r#"{{"request":"brightness","action":{wire}}}"#),
            );
        }
        for (action, wire) in [
            (ProfileAction::Get, r#""get""#),
            (ProfileAction::Cycle, r#""cycle""#),
            (
                ProfileAction::Set("power-saver".into()),
                r#"{"set":"power-saver"}"#,
            ),
        ] {
            round_trip(
                Request::PowerProfile { action },
                &format!(r#"{{"request":"power-profile","action":{wire}}}"#),
            );
        }
    }

    #[test]
    fn panel_and_lock_requests_on_the_wire() {
        round_trip(Request::Lock, r#"{"request":"lock"}"#);
        for (action, wire) in [
            (QuickSettingsAction::Toggle, r#""toggle""#),
            (QuickSettingsAction::Hide, r#""hide""#),
            (
                QuickSettingsAction::Show { page: None },
                r#"{"show":{"page":null}}"#,
            ),
            (
                QuickSettingsAction::Show {
                    page: Some(Page::Power),
                },
                r#"{"show":{"page":"power"}}"#,
            ),
        ] {
            round_trip(
                Request::QuickSettings { action },
                &format!(r#"{{"request":"quick-settings","action":{wire}}}"#),
            );
        }
    }

    #[test]
    fn the_client_outwaits_the_shell() {
        for request in [Request::Ping, Request::Reload] {
            assert!(client_patience(&request) > server_patience(&request));
        }
    }

    #[test]
    fn service_responses_on_the_wire() {
        round_trip(
            Response::Unavailable {
                message: "no backlight".into(),
            },
            r#"{"response":"unavailable","message":"no backlight"}"#,
        );
        round_trip(
            Response::PowerProfile {
                active: "balanced".into(),
            },
            r#"{"response":"power-profile","active":"balanced"}"#,
        );
        // The topics sit beside the tag, so that `status --json` is flat.
        round_trip(
            Response::Status(Box::default()),
            concat!(
                r#"{"response":"status","#,
                r#""audio":{"available":false,"volume":0.0,"muted":false,"output_name":null,"#,
                r#""input_present":false,"input_muted":false},"#,
                r#""network":{"available":false,"primary":"none","connected":false,"#,
                r#""connecting":false,"wifi_present":false,"wifi_enabled":false,"#,
                r#""wifi_name":null,"wifi_strength":null},"#,
                r#""bluetooth":{"available":false,"powered":false,"connected_devices":0},"#,
                r#""battery":{"available":false,"level":0.0,"charging":false,"#,
                r#""seconds_to_empty":null,"seconds_to_full":null},"#,
                r#""power_profile":{"available":false,"active":null,"profiles":[]},"#,
                r#""brightness":{"available":false,"level":0.0,"device":null}}"#,
            ),
        );
    }

    #[test]
    fn responses_on_the_wire() {
        round_trip(Response::Ok, r#"{"response":"ok"}"#);
        round_trip(Response::Pong, r#"{"response":"pong"}"#);
        round_trip(
            Response::Version {
                version: "1.2.3".into(),
            },
            r#"{"response":"version","version":"1.2.3"}"#,
        );
        round_trip(
            Response::Bar { visible: false },
            r#"{"response":"bar","visible":false}"#,
        );
        round_trip(
            Response::Error {
                message: "a\nb".into(),
            },
            r#"{"response":"error","message":"a\nb"}"#,
        );
    }

    #[test]
    fn lines_are_split_and_bounded() {
        let mut input: &[u8] = b"one\ntwo\n";
        assert_eq!(read_line(&mut input).unwrap().unwrap(), "one");
        assert_eq!(read_line(&mut input).unwrap().unwrap(), "two");
        assert_eq!(read_line(&mut input).unwrap(), None);

        let long = vec![b'x'; MAX_LINE as usize + 1];
        assert!(read_line(long.as_slice()).is_err());
    }

    #[test]
    fn socket_path_resolution() {
        let os = |s: &str| Some(std::ffi::OsString::from(s));
        assert_eq!(resolve_socket(os("/a"), os("/run")), Some("/a".into()));
        assert_eq!(
            resolve_socket(None, os("/run")),
            Some("/run/halfling.sock".into())
        );
        assert_eq!(resolve_socket(os(""), None), None);
    }

    #[test]
    fn client_talks_to_a_listener() {
        let dir = env::temp_dir().join(format!("halfling-ipc-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("s");
        assert!(matches!(
            send(&socket, &Request::Ping),
            Err(ClientError::NotRunning)
        ));

        let listener = UnixListener::bind(&socket).unwrap();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let line = read_line(BufReader::new(&stream)).unwrap().unwrap();
            assert_eq!(line, r#"{"request":"ping"}"#);
            write_message(&stream, &Response::Pong).unwrap();
        });
        let (response, raw) = send(&socket, &Request::Ping).unwrap();
        server.join().unwrap();
        assert_eq!(response, Response::Pong);
        assert_eq!(raw, r#"{"response":"pong"}"#);

        // The listener is gone but its socket file remains.
        assert!(matches!(
            send(&socket, &Request::Ping),
            Err(ClientError::NotRunning)
        ));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
