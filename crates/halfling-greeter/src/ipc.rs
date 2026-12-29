//! greetd's protocol, greetd-ipc(7): a length of four bytes in the machine's
//! own order, then that much JSON. One request, one reply, by turns.
//!
//! halfling has its own few lines rather than the `greetd_ipc` crate: that one
//! is GPL-3.0-only, allocates whatever length it is told, and leaves copies of
//! the password behind.

use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use halfling_auth::secret::{self, Secret};
use serde::{Deserialize, Serialize};

/// Longer than anything greetd sends.
const LONGEST_REPLY: usize = 4 * 1024 * 1024;

#[derive(Debug)]
pub enum Request {
    CreateSession {
        username: String,
    },
    /// `None` acknowledges a message that asks nothing.
    Answer(Option<Secret>),
    StartSession {
        cmd: Vec<String>,
        env: Vec<String>,
    },
    CancelSession,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Visible,
    Secret,
    Info,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    Success,
    Error {
        /// Authentication failed, which is not a fault of anything.
        auth: bool,
        description: String,
    },
    Message {
        kind: Kind,
        text: String,
    },
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Wire {
    Success,
    Error {
        error_type: String,
        #[serde(default)]
        description: String,
    },
    AuthMessage {
        auth_message_type: Kind,
        #[serde(default)]
        auth_message: String,
    },
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Outgoing<'a> {
    CreateSession {
        username: &'a str,
    },
    PostAuthMessageResponse {
        response: Option<&'a str>,
    },
    StartSession {
        cmd: &'a [String],
        env: &'a [String],
    },
    CancelSession,
}

/// Bytes that may hold a password: wiped when dropped.
pub struct Frame(Vec<u8>);

impl Frame {
    pub fn bytes(&self) -> &[u8] {
        &self.0
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        secret::wipe(&mut self.0);
    }
}

/// The request as it goes over the socket. An answer that is not UTF-8 cannot
/// be put into JSON and is refused.
pub fn encode(request: &Request) -> io::Result<Frame> {
    let (outgoing, longest) = match request {
        Request::CreateSession { username } => (
            Outgoing::CreateSession { username },
            username.len() * 6 + 128,
        ),
        Request::Answer(answer) => {
            let response = match answer {
                Some(answer) => Some(
                    std::str::from_utf8(answer.bytes())
                        .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?,
                ),
                None => None,
            };
            let length = response.map_or(0, str::len);
            (
                Outgoing::PostAuthMessageResponse { response },
                length * 6 + 128,
            )
        }
        Request::StartSession { cmd, env } => (
            Outgoing::StartSession { cmd, env },
            cmd.iter()
                .chain(env)
                .map(|s| s.len() * 6 + 4)
                .sum::<usize>()
                + 128,
        ),
        Request::CancelSession => (Outgoing::CancelSession, 128),
    };
    // Room for the worst case up front: a buffer that grew would leave an
    // unwiped copy behind.
    let mut frame = Frame(Vec::with_capacity(longest + 4));
    frame.0.extend_from_slice(&[0; 4]);
    serde_json::to_writer(&mut frame.0, &outgoing)?;
    let length = u32::try_from(frame.0.len() - 4)
        .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    frame.0[..4].copy_from_slice(&length.to_ne_bytes());
    Ok(frame)
}

pub fn read_reply(from: &mut impl Read) -> io::Result<Reply> {
    let mut length = [0; 4];
    from.read_exact(&mut length)?;
    let length = u32::from_ne_bytes(length) as usize;
    if length > LONGEST_REPLY {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "a reply of an impossible length",
        ));
    }
    let mut body = vec![0; length];
    from.read_exact(&mut body)?;
    let reply: Wire = serde_json::from_slice(&body)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    Ok(match reply {
        Wire::Success => Reply::Success,
        Wire::Error {
            error_type,
            description,
        } => Reply::Error {
            auth: error_type == "auth_error",
            description,
        },
        Wire::AuthMessage {
            auth_message_type,
            auth_message,
        } => Reply::Message {
            kind: auth_message_type,
            text: auth_message,
        },
    })
}

/// What the connection has to report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Heard {
    Connected,
    Reply(Reply),
    /// The connection is gone, or was never made.
    Lost(String),
}

enum Command {
    Connect,
    Send(Request),
}

/// The connection to greetd, on a thread of its own: a reply can be as long in
/// coming as PAM likes.
pub struct Client(mpsc::Sender<Command>);

impl Client {
    pub fn start(
        socket: Option<std::path::PathBuf>,
        report: impl Fn(Heard) + Send + 'static,
    ) -> io::Result<Self> {
        let (commands, inbox) = mpsc::channel();
        thread::Builder::new()
            .name("greetd".into())
            .spawn(move || serve(socket.as_deref(), &inbox, &report))?;
        Ok(Self(commands))
    }

    /// Makes a new connection, dropping the old one.
    pub fn connect(&self) {
        // The thread lives as long as this does.
        let _ = self.0.send(Command::Connect);
    }

    pub fn send(&self, request: Request) {
        let _ = self.0.send(Command::Send(request));
    }
}

fn exchange(stream: &mut UnixStream, request: &Request) -> io::Result<Reply> {
    stream.write_all(encode(request)?.bytes())?;
    read_reply(stream)
}

/// Has greetd forget the session a login screen that died was setting up. It
/// would refuse the next one's first login otherwise.
pub fn cancel(socket: &Path) -> io::Result<()> {
    // greetd does not answer while a PAM module blocks.
    let patience = Some(Duration::from_secs(5));
    let mut stream = UnixStream::connect(socket)?;
    stream.set_read_timeout(patience)?;
    stream.set_write_timeout(patience)?;
    // An error only says that there was nothing to cancel.
    exchange(&mut stream, &Request::CancelSession).map(|_| ())
}

fn serve(socket: Option<&Path>, inbox: &mpsc::Receiver<Command>, report: &dyn Fn(Heard)) {
    let mut stream = None;
    while let Ok(command) = inbox.recv() {
        match command {
            Command::Connect => {
                let made = match socket {
                    Some(path) => UnixStream::connect(path),
                    None => Err(io::Error::other("GREETD_SOCK is not set")),
                };
                match made {
                    Ok(made) => {
                        stream = Some(made);
                        report(Heard::Connected);
                    }
                    Err(error) => {
                        stream = None;
                        report(Heard::Lost(error.to_string()));
                    }
                }
            }
            Command::Send(request) => {
                let Some(open) = &mut stream else {
                    report(Heard::Lost("not connected".into()));
                    continue;
                };
                match exchange(open, &request) {
                    Ok(reply) => report(Heard::Reply(reply)),
                    Err(error) => {
                        stream = None;
                        report(Heard::Lost(error.to_string()));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixListener;

    use super::*;

    fn framed(json: &str) -> Vec<u8> {
        let mut bytes = (json.len() as u32).to_ne_bytes().to_vec();
        bytes.extend_from_slice(json.as_bytes());
        bytes
    }

    fn json(request: &Request) -> String {
        let frame = encode(request).unwrap();
        let bytes = frame.bytes();
        let length = u32::from_ne_bytes(bytes[..4].try_into().unwrap()) as usize;
        assert_eq!(length, bytes.len() - 4);
        String::from_utf8(bytes[4..].to_vec()).unwrap()
    }

    #[test]
    fn requests_are_written_as_greetd_reads_them() {
        assert_eq!(
            json(&Request::CreateSession {
                username: "ada".into()
            }),
            r#"{"type":"create_session","username":"ada"}"#
        );
        assert_eq!(
            json(&Request::Answer(Secret::copy_of(b"p\"w\n"))),
            r#"{"type":"post_auth_message_response","response":"p\"w\n"}"#
        );
        assert_eq!(
            json(&Request::Answer(None)),
            r#"{"type":"post_auth_message_response","response":null}"#
        );
        assert_eq!(
            json(&Request::StartSession {
                cmd: vec!["niri".into()],
                env: vec!["A=b".into()]
            }),
            r#"{"type":"start_session","cmd":["niri"],"env":["A=b"]}"#
        );
        assert_eq!(
            json(&Request::CancelSession),
            r#"{"type":"cancel_session"}"#
        );
    }

    #[test]
    fn the_worst_password_does_not_move_the_buffer() {
        let nasty = [1u8; halfling_auth::secret::LONGEST];
        let frame = encode(&Request::Answer(Secret::copy_of(&nasty))).unwrap();
        assert_eq!(frame.0.capacity(), nasty.len() * 6 + 132);
    }

    #[test]
    fn replies_are_read() {
        let read = |text: &str| read_reply(&mut framed(text).as_slice()).unwrap();
        assert_eq!(read(r#"{"type":"success"}"#), Reply::Success);
        assert_eq!(
            read(r#"{"type":"error","error_type":"auth_error","description":"no"}"#),
            Reply::Error {
                auth: true,
                description: "no".into()
            }
        );
        assert_eq!(
            read(r#"{"type":"error","error_type":"error","description":"busy"}"#),
            Reply::Error {
                auth: false,
                description: "busy".into()
            }
        );
        assert_eq!(
            read(
                r#"{"type":"auth_message","auth_message_type":"secret","auth_message":"Password: "}"#
            ),
            Reply::Message {
                kind: Kind::Secret,
                text: "Password: ".into()
            }
        );
    }

    #[test]
    fn malformed_replies_are_errors_and_not_panics() {
        for bytes in [
            Vec::new(),
            vec![1, 0],
            u32::MAX.to_ne_bytes().to_vec(),
            100u32.to_ne_bytes().to_vec(),
            framed(""),
            framed("{"),
            framed("[]"),
            framed(r#"{"type":"surprise"}"#),
            framed(r#"{"type":"auth_message","auth_message_type":"song"}"#),
        ] {
            assert!(read_reply(&mut bytes.as_slice()).is_err(), "{bytes:?}");
        }
    }

    #[test]
    fn a_very_long_message_is_read() {
        let text = "x".repeat(1 << 20);
        let body = format!(
            r#"{{"type":"auth_message","auth_message_type":"info","auth_message":"{text}"}}"#
        );
        assert_eq!(
            read_reply(&mut framed(&body).as_slice()).unwrap(),
            Reply::Message {
                kind: Kind::Info,
                text
            }
        );
    }

    #[test]
    fn a_left_over_session_is_cancelled() {
        let dir = std::env::temp_dir().join(format!("halfling-cancel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sock");
        assert!(cancel(&path).is_err());
        let listener = UnixListener::bind(&path).unwrap();
        let greetd = thread::spawn(move || {
            let (mut peer, _) = listener.accept().unwrap();
            let mut length = [0; 4];
            peer.read_exact(&mut length).unwrap();
            let mut body = vec![0; u32::from_ne_bytes(length) as usize];
            peer.read_exact(&mut body).unwrap();
            peer.write_all(&framed(r#"{"type":"success"}"#)).unwrap();
            String::from_utf8(body).unwrap()
        });
        cancel(&path).unwrap();
        assert_eq!(greetd.join().unwrap(), r#"{"type":"cancel_session"}"#);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The thread against a socket of the test's own, which hangs up.
    #[test]
    fn a_lost_connection_is_reported_and_can_be_made_again() {
        let dir = std::env::temp_dir().join(format!("halfling-ipc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sock");
        let listener = UnixListener::bind(&path).unwrap();
        let (tell, heard) = mpsc::channel();
        let client = Client::start(Some(path), move |said| {
            let _ = tell.send(said);
        })
        .unwrap();

        client.connect();
        let (mut peer, _) = listener.accept().unwrap();
        assert_eq!(heard.recv().unwrap(), Heard::Connected);
        client.send(Request::CancelSession);
        let mut length = [0; 4];
        peer.read_exact(&mut length).unwrap();
        let mut body = vec![0; u32::from_ne_bytes(length) as usize];
        peer.read_exact(&mut body).unwrap();
        peer.write_all(&framed(r#"{"type":"success"}"#)).unwrap();
        assert_eq!(heard.recv().unwrap(), Heard::Reply(Reply::Success));

        drop(peer);
        client.send(Request::CancelSession);
        assert!(matches!(heard.recv().unwrap(), Heard::Lost(_)));
        client.send(Request::CancelSession);
        assert!(matches!(heard.recv().unwrap(), Heard::Lost(_)));
        client.connect();
        let _peer = listener.accept().unwrap();
        assert_eq!(heard.recv().unwrap(), Heard::Connected);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
