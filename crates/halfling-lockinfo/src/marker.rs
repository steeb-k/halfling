//! How the shell knows that the session is locked: the locker holds a file lock
//! for as long as it lives, and leaves a note from before it asks for the lock
//! until it has unlocked. A note without the file lock is a locker that died.
//!
//! Both live in `$XDG_RUNTIME_DIR/halfling`, which only the user can write.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Marker {
    /// `$NIRI_SOCKET`, which differs between runs of niri.
    pub niri: String,
    pub pid: i32,
    /// The compositor has confirmed that the lock is on screen.
    pub shown: bool,
    pub tries: Tries,
}

/// How often fingerprint and face have failed since the session was locked.
/// Kept in the note so that a locker that takes over goes on counting.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tries {
    pub fingerprint: u32,
    pub face: u32,
    /// The camera has been given its reason to look.
    pub woken: bool,
}

impl Marker {
    fn render(&self) -> String {
        format!(
            "niri={}\npid={}\nshown={}\nfingerprint={}\nface={}\nwoken={}\n",
            self.niri,
            self.pid,
            u8::from(self.shown),
            self.tries.fingerprint,
            self.tries.face,
            u8::from(self.tries.woken),
        )
    }

    fn parse(text: &str) -> Option<Self> {
        let value = |key: &str| {
            text.lines()
                .find_map(|line| line.strip_prefix(key)?.strip_prefix('='))
        };
        let count = |key: &str| value(key).and_then(|n| n.parse().ok()).unwrap_or(0);
        Some(Self {
            niri: value("niri")?.to_owned(),
            pid: value("pid")?.parse().ok()?,
            shown: value("shown")? == "1",
            tries: Tries {
                fingerprint: count("fingerprint"),
                face: count("face"),
                woken: value("woken") == Some("1"),
            },
        })
    }
}

#[derive(Debug, Clone)]
pub struct Files {
    dir: PathBuf,
}

/// Held by the running locker.
#[derive(Debug)]
pub struct Instance {
    _file: File,
}

impl Files {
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

    fn lock_file(&self) -> PathBuf {
        self.dir.join("lock.pid")
    }

    fn marker_file(&self) -> PathBuf {
        self.dir.join("lock.state")
    }

    fn open_lock(&self) -> io::Result<File> {
        match fs::DirBuilder::new().mode(0o700).create(&self.dir) {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
            _ => {}
        }
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(self.lock_file())
    }

    /// Makes this process the locker. `None` if another one is running.
    pub fn acquire(&self) -> io::Result<Option<Instance>> {
        let file = self.open_lock()?;
        // The shell's probe holds a shared lock for an instant.
        for _ in 0..20 {
            if flock(&file, libc::LOCK_EX | libc::LOCK_NB) {
                return Ok(Some(Instance { _file: file }));
            }
            thread::sleep(Duration::from_millis(10));
        }
        Ok(None)
    }

    /// Whether a locker is running.
    pub fn alive(&self) -> bool {
        let Ok(file) = File::open(self.lock_file()) else {
            return false;
        };
        // Released when the file is closed here.
        !flock(&file, libc::LOCK_SH | libc::LOCK_NB)
    }

    pub fn read(&self) -> Option<Marker> {
        Marker::parse(&fs::read_to_string(self.marker_file()).ok()?)
    }

    pub fn write(&self, marker: &Marker) -> io::Result<()> {
        let temporary = self.dir.join("lock.state.new");
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&temporary)?;
        file.write_all(marker.render().as_bytes())?;
        fs::rename(temporary, self.marker_file())
    }

    fn fallback_file(&self) -> PathBuf {
        self.dir.join("lock.fallback")
    }

    /// Notes that halfling's lock screen stood in for a custom lock command,
    /// for the shell to say after unlocking.
    pub fn note_fallback(&self, niri: &str) -> io::Result<()> {
        fs::write(self.fallback_file(), niri)
    }

    /// Whether there is such a note from this run of niri. It is gone after.
    pub fn take_fallback(&self, niri: &str) -> bool {
        let Ok(noted) = fs::read_to_string(self.fallback_file()) else {
            return false;
        };
        fs::remove_file(self.fallback_file()).is_ok() && noted == niri
    }

    pub fn remove(&self) {
        if let Err(error) = fs::remove_file(self.marker_file())
            && error.kind() != io::ErrorKind::NotFound
        {
            log::error!("cannot remove the lock note: {error}");
        }
    }
}

pub(crate) fn flock(file: &File, operation: i32) -> bool {
    // SAFETY: the descriptor is open for as long as `file` lives.
    unsafe { libc::flock(file.as_raw_fd(), operation) == 0 }
}

/// The running niri, as the marker names it.
pub fn niri_instance() -> String {
    std::env::var("NIRI_SOCKET").unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_marker_reads_back() {
        let marker = Marker {
            niri: "/run/user/1000/niri.wayland-1.42.sock".into(),
            pid: 7,
            shown: true,
            tries: Tries {
                fingerprint: 5,
                face: 1,
                woken: true,
            },
        };
        assert_eq!(Marker::parse(&marker.render()), Some(marker));
        assert_eq!(Marker::parse("shown=1\n"), None);
        // As written before the counts were added.
        let old = Marker::parse("niri=a\npid=7\nshown=1\n").unwrap();
        assert_eq!(old.tries, Tries::default());
    }

    #[test]
    fn one_locker_at_a_time_and_its_death_shows() {
        let dir = std::env::temp_dir().join(format!("halfling-marker-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let files = Files::new(&dir);
        assert!(!files.alive());
        let held = files.acquire().unwrap().expect("nobody else");
        assert!(files.alive());
        assert!(files.acquire().unwrap().is_none());
        drop(held);
        assert!(!files.alive());

        assert!(!files.take_fallback("a"));
        files.note_fallback("a").unwrap();
        assert!(files.take_fallback("a"));
        assert!(!files.take_fallback("a"), "said once");
        files.note_fallback("old").unwrap();
        assert!(!files.take_fallback("a"));
        assert!(!files.take_fallback("old"), "gone");
        fs::remove_dir_all(&dir).unwrap();
    }
}
