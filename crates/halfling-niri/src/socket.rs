//! One request to niri that does not wait for ever. `niri_ipc`'s socket has no
//! way to set a time limit.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde::de::DeserializeOwned;

/// How long niri has to answer.
pub const PATIENCE: Duration = Duration::from_secs(3);

/// Longest answer read.
const MOST: u64 = 16 * 1024 * 1024;

fn no_answer(error: io::Error) -> io::Error {
    match error.kind() {
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => {
            io::Error::new(io::ErrorKind::TimedOut, "niri did not answer")
        }
        _ => error,
    }
}

/// Sends `request` and reads niri's reply: `niri_ipc`'s own types, or plain
/// JSON for what they do not know.
pub(crate) fn send<T: DeserializeOwned>(
    socket: &Path,
    request: &impl Serialize,
    patience: Duration,
) -> io::Result<Result<T, String>> {
    let start = Instant::now();
    let mut stream = UnixStream::connect(socket)?;
    stream.set_write_timeout(Some(patience))?;
    let mut line = serde_json::to_string(request)?;
    line.push('\n');
    stream.write_all(line.as_bytes()).map_err(no_answer)?;

    let left = patience
        .saturating_sub(start.elapsed())
        .max(Duration::from_millis(1));
    stream.set_read_timeout(Some(left))?;
    line.clear();
    BufReader::new(stream)
        .take(MOST)
        .read_line(&mut line)
        .map_err(no_answer)?;
    Ok(serde_json::from_str(&line)?)
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixListener;
    use std::thread;

    use niri_ipc::{Reply, Request};

    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let path =
            std::env::temp_dir().join(format!("halfling-niri-{name}-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        path
    }

    #[test]
    fn a_silent_niri_is_given_up_on() {
        let path = scratch("silent");
        // Accepts and says nothing, as a stopped process does.
        let listener = UnixListener::bind(&path).unwrap();
        let start = Instant::now();
        let patience = Duration::from_millis(100);
        let error = send::<niri_ipc::Response>(&path, &Request::Version, patience).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert_eq!(error.to_string(), "niri did not answer");
        assert!(start.elapsed() < Duration::from_secs(5));
        drop(listener);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn an_answer_is_read() {
        let path = scratch("answer");
        let listener = UnixListener::bind(&path).unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            assert_eq!(line, "\"Version\"\n");
            stream.write_all(b"{\"Ok\":{\"Version\":\"x\"}}\n").unwrap();
        });
        let reply: Reply = send(&path, &Request::Version, PATIENCE).unwrap();
        assert!(matches!(reply, Ok(niri_ipc::Response::Version(v)) if v == "x"));
        server.join().unwrap();
        std::fs::remove_file(path).unwrap();
    }
}
