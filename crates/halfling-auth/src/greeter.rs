//! What the login screen and its biometric helper agree on. The login screen
//! runs as the `greeter` user; the helper runs as root inside greetd's PAM
//! stack (`pam_exec`).
//!
//! Everything in the runtime directory is written by an unprivileged user, so
//! root only ever asks whether something is there. Nothing in it can grant a
//! login; it can only switch biometrics off or end a scan.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// Owned by the greeter user, mode 0755.
pub const RUNTIME_DIR: &str = "/run/halfling-greeter";
/// While this exists, no biometric module is run, and a running one is ended.
pub const PASSWORD_ONLY: &str = "password-only";
/// The person pressed Enter to confirm a recognized face.
pub const CONFIRM: &str = "confirm";
/// Somebody has logged in since the login screen last saw any input. The camera
/// would otherwise log a person who has just logged out straight back in.
pub const FACE_WAITS: &str = "face-waits";
/// The login screen asks for greetd to be restarted, because it is hung. A
/// systemd path unit watches for it; see `data/halfling-greeter-recover`.
pub const RECOVER: &str = "recover";
/// Locked by a running login screen. Without it there is nobody to show a
/// fingerprint or face prompt to, and no biometrics.
pub const ALIVE: &str = "greeter.lock";

/// The PAM services the helper runs, one per factor.
pub const FINGERPRINT_SERVICE: &str = "halfling-greeter-fingerprint";
pub const FACE_SERVICE: &str = "halfling-greeter-face";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Factor {
    Fingerprint,
    Face,
}

impl Factor {
    pub fn name(self) -> &'static str {
        match self {
            Self::Fingerprint => "fingerprint",
            Self::Face => "face",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "fingerprint" => Some(Self::Fingerprint),
            "face" => Some(Self::Face),
            _ => None,
        }
    }

    pub fn service(self) -> &'static str {
        match self {
            Self::Fingerprint => FINGERPRINT_SERVICE,
            Self::Face => FACE_SERVICE,
        }
    }
}

/// What the helper says, one line each. `pam_exec` passes every line on as a
/// PAM information message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Line {
    /// The module said this.
    Said(Factor, String),
    /// The module asks this: only ever to confirm a recognized face.
    Asks(Factor, String),
    /// The factor did not run because of [`FACE_WAITS`].
    Waits(Factor),
    /// The module succeeded: this login is the factor's doing.
    Success(Factor),
    /// The module is done and did not succeed.
    End(Factor),
}

const PREFIX: &str = "halfling:";
/// Longest text passed on. greetd cannot carry much more than this.
const LONGEST: usize = 1000;

impl Line {
    pub fn encode(&self) -> String {
        let (factor, kind, text) = match self {
            Self::Said(factor, text) => (factor, "said", text.as_str()),
            Self::Asks(factor, text) => (factor, "asks", text.as_str()),
            Self::Waits(factor) => (factor, "waits", ""),
            Self::Success(factor) => (factor, "success", ""),
            Self::End(factor) => (factor, "end", ""),
        };
        let text: String = text
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .take(LONGEST)
            .collect();
        format!("{PREFIX}{}:{kind}:{text}", factor.name())
    }

    /// `None` for a message that is not from the helper.
    pub fn parse(message: &str) -> Option<Self> {
        let mut parts = message.strip_prefix(PREFIX)?.splitn(3, ':');
        let factor = Factor::from_name(parts.next()?)?;
        let kind = parts.next()?;
        let text = parts.next()?.to_owned();
        Some(match kind {
            "said" => Self::Said(factor, text),
            "asks" => Self::Asks(factor, text),
            "waits" => Self::Waits(factor),
            "success" => Self::Success(factor),
            "end" => Self::End(factor),
            _ => return None,
        })
    }
}

/// Whether there is anything at all at `path`: a file, a directory, a dangling
/// link. What cannot be looked at counts as there, which only ever means no
/// biometrics.
pub fn exists(path: &Path) -> bool {
    match std::fs::symlink_metadata(path) {
        Ok(_) => true,
        Err(error) => error.kind() != io::ErrorKind::NotFound,
    }
}

fn try_lock(file: &File, how: libc::c_int) -> bool {
    // SAFETY: an open descriptor.
    unsafe { libc::flock(file.as_raw_fd(), how | libc::LOCK_NB) == 0 }
}

/// Opens without following a link or waiting on a pipe. Nobody but the greeter
/// user and root may open what is created: whoever can open a file can lock it,
/// and so pass for a login screen or keep one from starting scans.
fn open(path: &Path, create: bool) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(create)
        .create(create)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("not a file"));
    }
    Ok(file)
}

/// The login screen's side of [`ALIVE`]: held for as long as the result lives.
pub fn stay_alive(runtime: &Path) -> io::Result<File> {
    let file = open(&runtime.join(ALIVE), true)?;
    // A helper asking holds a shared lock for an instant.
    for _ in 0..100 {
        if try_lock(&file, libc::LOCK_EX) {
            return Ok(file);
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    Err(io::Error::other("another login screen holds the lock"))
}

/// The helper's side: whether a login screen is there.
pub struct Alive(File);

impl Alive {
    pub fn open(runtime: &Path) -> Option<Self> {
        open(&runtime.join(ALIVE), false).ok().map(Self)
    }

    pub fn is_held(&self) -> bool {
        if try_lock(&self.0, libc::LOCK_SH) {
            // SAFETY: an open descriptor.
            unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN) };
            false
        } else {
            true
        }
    }
}

pub fn runtime_dir() -> PathBuf {
    PathBuf::from(RUNTIME_DIR)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn lines_survive_the_trip() {
        for line in [
            Line::Said(Factor::Face, "Please look: at the camera".into()),
            Line::Asks(
                Factor::Face,
                "Face Verified. Press Enter to confirm.".into(),
            ),
            Line::Waits(Factor::Face),
            Line::Success(Factor::Fingerprint),
            Line::End(Factor::Fingerprint),
        ] {
            assert_eq!(Line::parse(&line.encode()), Some(line));
        }
    }

    #[test]
    fn a_line_stays_one_line_and_short() {
        let line = Line::Said(Factor::Face, format!("a\nb{}", "x".repeat(1 << 20))).encode();
        assert!(!line.contains('\n'));
        assert!(line.len() < 1100);
    }

    #[test]
    fn other_messages_are_not_the_helpers() {
        for text in [
            "Password: ",
            "halfling:",
            "halfling:face",
            "halfling:iris:said:x",
            "halfling:face:shout:x",
        ] {
            assert_eq!(Line::parse(text), None, "{text}");
        }
    }

    #[test]
    fn anything_at_the_flags_path_counts() {
        let dir = std::env::temp_dir().join(format!("halfling-flag-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let flag = dir.join(PASSWORD_ONLY);
        assert!(!exists(&flag));
        std::os::unix::fs::symlink("/nowhere/at/all", &flag).unwrap();
        assert!(exists(&flag));
        std::fs::remove_file(&flag).unwrap();
        std::fs::create_dir(&flag).unwrap();
        assert!(exists(&flag));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_lock_tells_whether_a_login_screen_runs() {
        let dir = std::env::temp_dir().join(format!("halfling-alive-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(Alive::open(&dir).is_none());
        let held = stay_alive(&dir).unwrap();
        let mode = std::fs::metadata(dir.join(ALIVE)).unwrap().permissions();
        assert_eq!(mode.mode() & 0o077, 0, "others could hold the lock");
        let asking = Alive::open(&dir).unwrap();
        assert!(asking.is_held());
        drop(held);
        assert!(!asking.is_held());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_link_in_place_of_the_lock_is_not_followed() {
        let dir = std::env::temp_dir().join(format!("halfling-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::os::unix::fs::symlink(dir.join("elsewhere"), dir.join(ALIVE)).unwrap();
        assert!(stay_alive(&dir).is_err());
        assert!(!exists(&dir.join("elsewhere")));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
