//! The config as the settings application sees it: the merged values, where
//! each comes from, and writing one to the user file.

use std::cell::{Ref, RefCell};
use std::fs;

use halfling_config::edit::{self, Edit, Scalar};
use halfling_config::{Loaded, Origin, Origins, Paths};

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
}

impl Store {
    pub fn new(paths: Paths) -> Self {
        let snapshot = RefCell::new(read(&paths));
        Self { paths, snapshot }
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

    /// Reads the files again. True if either changed.
    pub fn refresh(&self) -> bool {
        if contents(&self.paths) == self.snapshot.borrow().contents {
            return false;
        }
        *self.snapshot.borrow_mut() = read(&self.paths);
        true
    }

    /// Writes one key of the user file. The error is the writer's reason for
    /// refusing, and nothing has changed.
    pub fn write(&self, key: &[&str], value: Scalar) -> Result<(), String> {
        edit::apply(&self.paths, &[Edit::set(key.iter().copied(), value)])
            .map_err(|error| error.to_string())?;
        self.refresh();
        Ok(())
    }
}

fn contents(paths: &Paths) -> Contents {
    paths.files().map(|file| fs::read(file).ok()).collect()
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
