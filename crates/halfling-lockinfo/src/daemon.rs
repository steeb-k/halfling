//! Reaching `halfling-lockd`, the lock daemon.
//!
//! It holds a file lock for as long as it runs, and takes one request on a
//! socket: to lock. There is no request to unlock, nor any other. Both live in
//! `$XDG_RUNTIME_DIR/halfling`, which only the user can write.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use crate::marker::flock;

const LOCK: &[u8] = b"lock\n";
const OK: &[u8] = b"ok\n";

/// How long the daemon is given to answer before the asker goes its own way.
const PATIENCE: Duration = Duration::from_secs(1);

#[derive(Debug, Clone)]
pub struct Endpoint {
    dir: PathBuf,
}

/// Held by the running daemon.
#[derive(Debug)]
pub struct Server {
    _file: File,
    pub listener: UnixListener,
}

impl Endpoint {
    pub fn new(runtime_dir: &Path) -> Self {
        Self {
            dir: runtime_dir.join("halfling"),
        }
    }

    /// `None` without `$XDG_RUNTIME_DIR`.
    pub fn from_env() -> Option<Self> {
        let dir = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
        dir.is_absolute().then(|| Self::new(&dir))
    }

    fn pid_file(&self) -> PathBuf {
        self.dir.join("lockd.pid")
    }

    fn socket(&self) -> PathBuf {
        self.dir.join("lockd.sock")
    }

    /// Makes this process the daemon. `None` if another one is running.
    pub fn serve(&self) -> io::Result<Option<Server>> {
        match fs::DirBuilder::new().mode(0o700).create(&self.dir) {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
            _ => {}
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(self.pid_file())?;
        // `running` holds a shared lock for an instant.
        let mut held = false;
        for _ in 0..20 {
            held = flock(&file, libc::LOCK_EX | libc::LOCK_NB);
            if held {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        if !held {
            return Ok(None);
        }
        // Left by a daemon that is gone, as the file lock shows.
        match fs::remove_file(self.socket()) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let listener = UnixListener::bind(self.socket())?;
        listener.set_nonblocking(true)?;
        Ok(Some(Server {
            _file: file,
            listener,
        }))
    }

    /// Whether a daemon is running.
    pub fn running(&self) -> bool {
        let Ok(file) = File::open(self.pid_file()) else {
            return false;
        };
        // Released when the file is closed here.
        !flock(&file, libc::LOCK_SH | libc::LOCK_NB)
    }

    /// Asks the daemon to lock. True once it has taken the request on; false
    /// if there is none, or it does not answer in time. Blocks.
    pub fn ask_lock(&self) -> bool {
        let ask = || -> io::Result<bool> {
            let mut stream = UnixStream::connect(self.socket())?;
            stream.set_read_timeout(Some(PATIENCE))?;
            stream.set_write_timeout(Some(PATIENCE))?;
            stream.write_all(LOCK)?;
            let mut answer = [0; OK.len()];
            stream.read_exact(&mut answer)?;
            Ok(answer == OK)
        };
        ask().unwrap_or(false)
    }
}

/// The daemon's side of one connection: calls `lock` if that is what was
/// asked, and says so. Gives a client that says nothing little time, as this
/// runs on the daemon's main loop.
pub fn answer(mut stream: UnixStream, lock: impl FnOnce()) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_millis(200)))?;
    stream.set_write_timeout(Some(Duration::from_millis(200)))?;
    let mut request = [0; LOCK.len()];
    stream.read_exact(&mut request)?;
    if request == LOCK {
        lock();
        stream.write_all(OK)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn directory(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("halfling-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn only_a_running_daemon_takes_a_request() {
        let dir = directory("lockd");
        let endpoint = Endpoint::new(&dir);
        assert!(!endpoint.running());
        assert!(!endpoint.ask_lock());

        let server = endpoint.serve().unwrap().expect("nobody else");
        assert!(endpoint.running());
        assert!(endpoint.serve().unwrap().is_none(), "one at a time");

        server.listener.set_nonblocking(false).unwrap();
        let asker = {
            let endpoint = endpoint.clone();
            thread::spawn(move || endpoint.ask_lock())
        };
        let mut locked = 0;
        answer(server.listener.accept().unwrap().0, || locked += 1).unwrap();
        assert!(asker.join().unwrap());
        assert_eq!(locked, 1);

        drop(server);
        assert!(!endpoint.running());
        assert!(!endpoint.ask_lock());
        // What it left behind does not stop the next one.
        assert!(endpoint.serve().unwrap().is_some());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn nothing_but_locking_can_be_asked() {
        let (mut near, far) = UnixStream::pair().unwrap();
        near.write_all(b"open\n").unwrap();
        let mut locked = false;
        answer(far, || locked = true).unwrap();
        assert!(!locked);
        let mut said = Vec::new();
        near.read_to_end(&mut said).unwrap();
        assert!(said.is_empty());
    }
}
