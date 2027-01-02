//! The config as the settings application sees it: the merged values, where
//! each comes from, what `user.kdl` overrides, and writing to the user file.

use std::cell::{Cell, Ref, RefCell};
use std::fs;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

#[cfg(test)]
use halfling_config::edit::Scalar;
use halfling_config::edit::{self, Edit, Prepared};
use halfling_config::shortcuts::Binds;
use halfling_config::{Loaded, Origin, Origins, Paths};
use halfling_niri::{UserKdl, check_config_with_niri};

/// The longest the program stays for it. niri has 5 s for each answer.
const FINISH: Duration = Duration::from_secs(15);

/// The files' text, to notice changes by.
type Contents = Vec<Option<Vec<u8>>>;

struct Snapshot {
    contents: Contents,
    loaded: Loaded,
    origins: Origins,
}

pub struct Store {
    paths: Paths,
    snapshot: RefCell<Snapshot>,
    user_kdl: RefCell<UserKdl>,
    /// The shell brings niri's files up to the config. Without it, this
    /// program does.
    shell: Cell<bool>,
    /// Something was left to the shell since it last answered.
    left: Cell<bool>,
}

/// The one thread that brings niri's files up to the config.
#[derive(Default)]
struct Generating {
    running: bool,
    /// Something changed since it last read the config.
    again: bool,
}

static GENERATING: Mutex<Generating> = Mutex::new(Generating {
    running: false,
    again: false,
});
static GENERATED: Condvar = Condvar::new();

fn generating() -> MutexGuard<'static, Generating> {
    GENERATING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Waits for niri's files, before the program ends.
pub fn finish() {
    let _ = GENERATED.wait_timeout_while(generating(), FINISH, |now| now.running);
}

impl Store {
    pub fn new(paths: Paths) -> Self {
        let snapshot = RefCell::new(read(&paths));
        let user_kdl = RefCell::new(user_kdl(&paths));
        Self {
            paths,
            snapshot,
            user_kdl,
            shell: Cell::new(true),
            left: Cell::default(),
        }
    }

    pub fn paths(&self) -> &Paths {
        &self.paths
    }

    pub fn loaded(&self) -> Ref<'_, Loaded> {
        Ref::map(self.snapshot.borrow(), |snapshot| &snapshot.loaded)
    }

    pub fn origin(&self, key: &[&str]) -> Origin {
        self.snapshot.borrow().origins.of(key)
    }

    pub fn user_kdl(&self) -> Ref<'_, UserKdl> {
        self.user_kdl.borrow()
    }

    /// The shortcuts without the user file.
    pub fn base_binds(&self) -> Binds {
        edit::without_user(&self.paths).config.niri.binds
    }

    pub fn set_shell(&self, running: bool) {
        self.shell.set(running);
        // It went before it could have seen the last changes, perhaps.
        if self.left.replace(false) && !running {
            self.generate();
        }
    }

    /// Reads the files again. True if anything changed.
    pub fn refresh(&self) -> bool {
        let user = user_kdl(&self.paths);
        let mut changed = user != *self.user_kdl.borrow();
        if changed {
            self.user_kdl.replace(user);
        }
        if contents(&self.paths) != self.snapshot.borrow().contents {
            *self.snapshot.borrow_mut() = read(&self.paths);
            changed = true;
        }
        changed
    }

    /// Writes one key of the user file. The error is the writer's reason for
    /// refusing, and nothing has changed.
    #[cfg(test)]
    pub fn write(&self, key: &[&str], value: Scalar) -> Result<(), String> {
        self.change(&[Edit::set(key.iter().copied(), value)])
    }

    /// Writes several keys in one step. What niri is to read is shown to niri
    /// first.
    pub fn change(&self, edits: &[Edit]) -> Result<(), String> {
        let prepared = edit::prepare(&self.paths, edits).map_err(|error| error.to_string())?;
        let niri = edits
            .iter()
            .any(|edit| edit.key.first().is_some_and(|part| part == "niri"));
        self.commit(&prepared, niri)
    }

    /// Writes `[niri.binds]` as `new`, made from `old`.
    pub fn change_binds(&self, old: &Binds, new: &Binds) -> Result<(), String> {
        let prepared = edit::prepare_binds(&self.paths, old, new).map_err(|e| e.to_string())?;
        self.commit(&prepared, true)
    }

    fn commit(&self, prepared: &Prepared, niri: bool) -> Result<(), String> {
        if niri {
            let after = prepared.loaded(&self.paths);
            // Refused only if it is this change that niri cannot take.
            if let Err(error) = check_config_with_niri(&after.config.niri)
                && check_config_with_niri(&self.loaded().config.niri).is_ok()
            {
                return Err(error);
            }
        }
        prepared.commit().map_err(|error| error.to_string())?;
        self.refresh();
        if niri {
            self.generate();
        }
        Ok(())
    }

    /// Brings niri's files up to the config, if there is no shell to.
    pub fn generate(&self) {
        if self.paths.niri.is_none() {
            return;
        }
        if self.shell.get() {
            self.left.set(true);
            return;
        }
        let mut now = generating();
        now.again = true;
        if std::mem::replace(&mut now.running, true) {
            return;
        }
        drop(now);
        let paths = self.paths.clone();
        thread::spawn(move || {
            loop {
                {
                    let mut now = generating();
                    if !std::mem::replace(&mut now.again, false) {
                        now.running = false;
                        GENERATED.notify_all();
                        return;
                    }
                }
                let loaded = halfling_config::load(&paths);
                halfling_niri::apply(
                    &loaded,
                    &paths,
                    "halfling-settings",
                    halfling_niri::Request::default(),
                );
            }
        });
    }
}

fn user_kdl(paths: &Paths) -> UserKdl {
    paths.niri.as_deref().map(UserKdl::read).unwrap_or_default()
}

fn contents(paths: &Paths) -> Contents {
    paths.files().map(|file| fs::read(&file).ok()).collect()
}

fn read(paths: &Paths) -> Snapshot {
    // The contents first: a write between the two is then seen next time.
    let contents = contents(paths);
    let loaded = halfling_config::load(paths);
    let origins = Origins::load(paths, &loaded);
    Snapshot {
        contents,
        loaded,
        origins,
    }
}
