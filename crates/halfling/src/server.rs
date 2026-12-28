//! The control socket. Each connection has its own thread, which hands requests
//! to the main loop and writes back the answers.

use std::io::{self, BufReader};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use halfling_ipc::{Request, Response, read_line, write_message};
use relm4::Sender;

use crate::app::Msg;

/// Idle connections are closed after this long.
const IDLE: Duration = Duration::from_secs(10);
/// How long the main loop has to answer; less than the client's patience.
const ANSWER: Duration = Duration::from_secs(4);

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

fn serve(stream: &UnixStream, input: &Sender<Msg>) -> io::Result<()> {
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
        let response = ask(input, request);
        write_message(stream, &response)?;
        if quit {
            let _ = input.send(Msg::Quit);
            break;
        }
    }
    Ok(())
}

fn ask(input: &Sender<Msg>, request: Request) -> Response {
    let (reply, answer) = mpsc::channel();
    let response = match input.send(Msg::Ipc(request, reply)) {
        Ok(()) => answer.recv_timeout(ANSWER).ok(),
        Err(_) => None,
    };
    response.unwrap_or_else(|| Response::Error {
        message: "the shell did not answer".into(),
    })
}
