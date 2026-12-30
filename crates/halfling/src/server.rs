//! The control socket. Each connection has its own thread, which hands requests
//! to the main loop and writes back the answers.

use std::io::{self, BufReader};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use halfling_ipc::{Request, Response, read_line, server_patience, write_message};
use relm4::Sender;

use crate::app::Msg;

/// Idle connections are closed after this long.
const IDLE: Duration = Duration::from_secs(10);

/// Removes the socket when dropped.
pub struct Server {
    path: PathBuf,
}

impl Server {
    /// Fails with `AddrInUse` if another halfling is listening.
    pub fn start(input: Sender<Msg>) -> io::Result<Self> {
        let path = halfling_ipc::socket_path()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "XDG_RUNTIME_DIR is not set"))?;
        let listener = bind(&path)?;
        thread::Builder::new().name("ipc".into()).spawn(move || {
            for stream in listener.incoming() {
                match stream {
                    Ok(stream) => {
                        let input = input.clone();
                        thread::spawn(move || {
                            if let Err(error) = serve(&stream, &input) {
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
        Ok(Self { path })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn bind(path: &Path) -> io::Result<UnixListener> {
    match UnixListener::bind(path) {
        Err(error) if error.kind() == io::ErrorKind::AddrInUse => {
            if UnixStream::connect(path).is_ok() {
                return Err(io::Error::new(
                    io::ErrorKind::AddrInUse,
                    format!("another halfling is listening on {}", path.display()),
                ));
            }
            // Left behind by a shell that was killed.
            std::fs::remove_file(path)?;
            UnixListener::bind(path)
        }
        other => other,
    }
}

/// Tells the shell when a connection that asked for a display change closes,
/// however it does.
struct Lease<'a> {
    connection: u64,
    held: bool,
    input: &'a Sender<Msg>,
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        if self.held {
            // Fails only during shutdown.
            let _ = self.input.send(Msg::Disconnected(self.connection));
        }
    }
}

fn serve(stream: &UnixStream, input: &Sender<Msg>) -> io::Result<()> {
    static CONNECTIONS: AtomicU64 = AtomicU64::new(0);

    let mut lease = Lease {
        connection: CONNECTIONS.fetch_add(1, Ordering::Relaxed),
        held: false,
        input,
    };
    stream.set_read_timeout(Some(IDLE))?;
    stream.set_write_timeout(Some(IDLE))?;
    let mut reader = BufReader::new(stream);
    while let Some(line) = read_line(&mut reader)? {
        let request: Request = match serde_json::from_str(&line) {
            Ok(request) => request,
            Err(error) => {
                let message = format!("bad request: {error}");
                write_message(stream, &Response::Error { message })?;
                continue;
            }
        };
        let quit = request == Request::Quit;
        if matches!(
            request,
            Request::DisplayApply { .. } | Request::DisplayReset
        ) {
            lease.held = true;
            // Held open for as long as the change is pending, saying nothing.
            stream.set_read_timeout(None)?;
        }
        let response = ask(input, lease.connection, request);
        write_message(stream, &response)?;
        if quit {
            let _ = input.send(Msg::Quit);
            break;
        }
    }
    Ok(())
}

fn ask(input: &Sender<Msg>, connection: u64, request: Request) -> Response {
    let (reply, answer) = mpsc::channel();
    let patience = server_patience(&request);
    let response = match input.send(Msg::Ipc(request, connection, reply)) {
        Ok(()) => answer.recv_timeout(patience).ok(),
        Err(_) => None,
    };
    response.unwrap_or_else(|| Response::Error {
        message: "the shell did not answer".into(),
    })
}
