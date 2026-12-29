//! The login screen's runtime directory, through which it tells the biometric
//! helper what it wants. See [`halfling_auth::greeter`].

use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use halfling_auth::greeter;

pub struct Runtime {
    dir: PathBuf,
    /// Held while this login screen runs.
    _alive: Option<File>,
}

/// Puts an empty file there, unless there is anything there already. A link is
/// never followed.
fn put(path: &Path) -> io::Result<()> {
    if greeter::exists(path) {
        return Ok(());
    }
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .open(path)
    {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error),
    }
}

/// Removes a file, a link or an empty directory.
fn take_away(path: &Path) {
    let removed = std::fs::remove_file(path).or_else(|_| std::fs::remove_dir(path));
    if let Err(error) = removed
        && error.kind() != io::ErrorKind::NotFound
    {
        log::warn!("cannot remove {}: {error}", path.display());
    }
}

impl Runtime {
    /// Clears what an earlier login screen left, and says that this one is
    /// here. Without a directory that the flag can be written to, it does not
    /// say so: a scan that cannot be ended must not start, and the helper
    /// starts none without the lock.
    pub fn open(dir: &Path) -> Self {
        let flag = dir.join(greeter::PASSWORD_ONLY);
        take_away(&flag);
        take_away(&dir.join(greeter::CONFIRM));
        take_away(&dir.join(greeter::RECOVER));
        let alive = put(&flag)
            .and_then(|()| {
                take_away(&flag);
                greeter::stay_alive(dir)
            })
            .inspect_err(|error| {
                log::warn!(
                    "no fingerprint or face login: {} cannot be used: {error}",
                    dir.display()
                );
            })
            .ok();
        Self {
            dir: dir.into(),
            _alive: alive,
        }
    }

    pub fn password_only(&self, on: bool) {
        let flag = self.dir.join(greeter::PASSWORD_ONLY);
        if !on {
            take_away(&flag);
        } else if let Err(error) = put(&flag) {
            log::warn!("cannot ask for the password alone: {error}");
        }
    }

    /// Outlives this login screen: it is for the one after the next logout.
    pub fn face_waits(&self, on: bool) {
        let path = self.dir.join(greeter::FACE_WAITS);
        if !on {
            take_away(&path);
        } else if let Err(error) = put(&path) {
            log::warn!("cannot keep the camera waiting: {error}");
        }
    }

    /// Asks for greetd to be restarted. The unit that does it decides whether
    /// it may.
    pub fn recover(&self) {
        if let Err(error) = put(&self.dir.join(greeter::RECOVER)) {
            log::warn!("cannot ask for the login service to be restarted: {error}");
        }
    }

    pub fn confirm(&self) {
        let path = self.dir.join(greeter::CONFIRM);
        if let Err(error) = put(&path) {
            log::warn!("cannot confirm: {error}");
        }
    }

    pub fn forget_confirmation(&self) {
        take_away(&self.dir.join(greeter::CONFIRM));
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        self.password_only(false);
        self.forget_confirmation();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halfling_auth::greeter::{ALIVE, Alive, CONFIRM, PASSWORD_ONLY};

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("halfling-rt-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_flag_is_gone_at_the_start_and_the_end() {
        let dir = scratch("flag");
        std::fs::write(dir.join(PASSWORD_ONLY), "left over").unwrap();
        std::fs::create_dir(dir.join(CONFIRM)).unwrap();
        let runtime = Runtime::open(&dir);
        assert!(!greeter::exists(&dir.join(PASSWORD_ONLY)));
        assert!(!greeter::exists(&dir.join(CONFIRM)));
        assert!(Alive::open(&dir).unwrap().is_held());
        runtime.password_only(true);
        runtime.confirm();
        runtime.face_waits(true);
        runtime.recover();
        assert!(greeter::exists(&dir.join(greeter::RECOVER)));
        assert!(greeter::exists(&dir.join(PASSWORD_ONLY)));
        drop(runtime);
        assert!(!greeter::exists(&dir.join(PASSWORD_ONLY)));
        assert!(!greeter::exists(&dir.join(CONFIRM)));
        // Another test starting a program holds a copy of every open file until
        // that program runs, the lock's among them.
        let released = (0..100).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(20));
            !Alive::open(&dir).unwrap().is_held()
        });
        assert!(released);
        assert!(greeter::exists(&dir.join(greeter::FACE_WAITS)));
        let next = Runtime::open(&dir);
        assert!(!greeter::exists(&dir.join(greeter::RECOVER)));
        assert!(greeter::exists(&dir.join(greeter::FACE_WAITS)));
        next.face_waits(false);
        assert!(!greeter::exists(&dir.join(greeter::FACE_WAITS)));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_link_where_the_flag_goes_is_not_written_through() {
        let dir = scratch("link");
        let runtime = Runtime::open(&dir);
        std::os::unix::fs::symlink(dir.join("target"), dir.join(PASSWORD_ONLY)).unwrap();
        runtime.password_only(true);
        assert!(!greeter::exists(&dir.join("target")));
        runtime.password_only(false);
        assert!(!greeter::exists(&dir.join(PASSWORD_ONLY)));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_directory_that_cannot_be_used_means_no_biometrics() {
        let dir = scratch("unusable");
        let runtime = Runtime::open(&dir.join("missing"));
        runtime.password_only(true);
        assert!(!greeter::exists(&dir.join("missing").join(ALIVE)));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
