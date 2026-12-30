//! The terminal's socket. A directory only the user can enter, a socket only
//! the user can write, and a look at who is calling. What is taken from it is
//! one bare word; see [`halfling_ipc::terminal`].

use std::fs::{self, DirBuilder};
use std::io::{self, BufReader};
use std::os::fd::AsRawFd as _;
use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use futures_channel::mpsc::UnboundedSender;
use halfling_ipc::terminal::TerminalRequest;
use halfling_ipc::{Response, read_line, write_message};

/// A request, and where its answer goes.
pub type Call = (TerminalRequest, mpsc::Sender<Response>);

pub struct Server {
    path: PathBuf,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

impl Server {
    /// Fails with `AddrInUse` if a terminal is listening already.
    pub fn start(path: &Path, calls: UnboundedSender<Call>) -> io::Result<Self> {
        if let Some(dir) = path.parent() {
            match DirBuilder::new().mode(0o700).create(dir) {
                Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
                _ => {}
            }
        }
        let listener = bind(path)?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        thread::Builder::new().name("ipc".into()).spawn(move || {
            for stream in listener.incoming() {
                match stream {
                    Ok(stream) => {
                        let calls = calls.clone();
                        thread::spawn(move || {
                            if let Err(error) = serve(&stream, &calls) {
                                log::debug!("control connection: {error}");
                            }
                        });
                    }
                    Err(error) => {
                        log::warn!("control socket: {error}");
                        thread::sleep(Duration::from_secs(1));
                    }
                }
            }
        })?;
        Ok(Self {
            path: path.to_owned(),
        })
    }
}

fn bind(path: &Path) -> io::Result<UnixListener> {
    match UnixListener::bind(path) {
        Err(error) if error.kind() == io::ErrorKind::AddrInUse => {
            if UnixStream::connect(path).is_ok() {
                return Err(error);
            }
            // Left behind by one that was killed.
            fs::remove_file(path)?;
            UnixListener::bind(path)
        }
        other => other,
    }
}

/// The user at the other end.
fn peer(stream: &UnixStream) -> io::Result<u32> {
    let mut credentials = libc::ucred {
        pid: 0,
        uid: u32::MAX,
        gid: u32::MAX,
    };
    let mut length = size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: the buffer is as long as `length` says.
    let status = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut credentials).cast(),
            &mut length,
        )
    };
    if status != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(credentials.uid)
}

fn serve(stream: &UnixStream, calls: &UnboundedSender<Call>) -> io::Result<()> {
    // SAFETY: getuid cannot fail.
    if peer(stream)? != unsafe { libc::getuid() } {
        return Err(io::Error::other("another user"));
    }
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    let mut reader = BufReader::new(stream);
    while let Some(line) = read_line(&mut reader)? {
        let response = match serde_json::from_str::<TerminalRequest>(&line) {
            Ok(request) => ask(calls, request),
            Err(error) => Response::Error {
                message: format!("bad request: {error}"),
            },
        };
        write_message(stream, &response)?;
    }
    Ok(())
}

fn ask(calls: &UnboundedSender<Call>, request: TerminalRequest) -> Response {
    let (reply, answer) = mpsc::channel();
    calls
        .unbounded_send((request, reply))
        .ok()
        .and_then(|()| answer.recv_timeout(Duration::from_secs(5)).ok())
        .unwrap_or_else(|| Response::Error {
            message: "the terminal did not answer".into(),
        })
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use futures_util::StreamExt as _;

    use super::*;

    #[test]
    fn it_is_private_and_takes_only_the_words_it_knows() {
        let dir = std::env::temp_dir().join(format!("halfling-term-server-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("halfling/terminal.sock");
        let (send, mut calls) = futures_channel::mpsc::unbounded::<Call>();
        let server = Server::start(&path, send.clone()).unwrap();
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(path.parent().unwrap()), 0o700);
        assert_eq!(mode(&path), 0o600);
        // One terminal at a time.
        let second = Server::start(&path, send).err().unwrap();
        assert_eq!(second.kind(), io::ErrorKind::AddrInUse);

        let seen = thread::spawn(move || {
            let (request, reply) = glib::MainContext::new().block_on(calls.next()).unwrap();
            reply.send(Response::Ok).unwrap();
            request
        });
        let stream = UnixStream::connect(&path).unwrap();
        let mut reader = BufReader::new(&stream);
        (&stream).write_all(b"{\"run\":\"reboot\"}\n").unwrap();
        let answer = read_line(&mut reader).unwrap().unwrap();
        assert!(answer.contains("bad request"), "{answer}");
        (&stream).write_all(b"\"hide\"\n").unwrap();
        assert_eq!(
            serde_json::from_str::<Response>(&read_line(&mut reader).unwrap().unwrap()).unwrap(),
            Response::Ok
        );
        assert_eq!(seen.join().unwrap(), TerminalRequest::Hide);
        drop(server);
        assert!(!path.exists());
        fs::remove_dir_all(dir).unwrap();
    }
}
