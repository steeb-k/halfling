//! Which layer a value comes from, for the settings application to say.

use std::fs;
use std::path::Path;

use crate::{Loaded, Paths};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// Compiled into halfling.
    Default,
    /// The system file.
    System,
    /// The user file.
    User,
}

/// The keys each file names.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Origins {
    system: toml::Table,
    local: toml::Table,
    user: toml::Table,
}

impl Origins {
    /// A file that `loaded` rejected gives no values, so it is left out here
    /// too.
    pub fn load(paths: &Paths, loaded: &Loaded) -> Self {
        let table = |file: &Path| {
            if loaded.errors.iter().any(|error| error.file == file) {
                return toml::Table::new();
            }
            fs::read_to_string(file)
                .ok()
                .and_then(|text| toml::from_str(&text).ok())
                .unwrap_or_default()
        };
        Self {
            system: table(&paths.system),
            local: paths.local().as_deref().map(table).unwrap_or_default(),
            user: paths.user.as_deref().map(table).unwrap_or_default(),
        }
    }

    /// Where the value of the key with these parts comes from.
    pub fn of(&self, key: &[&str]) -> Origin {
        if names(&self.user, key) {
            Origin::User
        } else if names(&self.local, key) || names(&self.system, key) {
            Origin::System
        } else {
            Origin::Default
        }
    }
}

fn names(table: &toml::Table, key: &[&str]) -> bool {
    let Some((first, rest)) = key.split_first() else {
        return false;
    };
    let mut value = table.get(*first);
    for part in rest {
        value = value.and_then(|value| value.get(part));
    }
    value.is_some()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn the_highest_accepted_file_wins() {
        let dir = std::env::temp_dir().join(format!("halfling-origin-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let paths = Paths {
            system: dir.join("system.toml"),
            user: Some(dir.join("user.toml")),
            style: None,
            niri: None,
            state: None,
        };
        let user: &PathBuf = paths.user.as_ref().unwrap();
        fs::write(&paths.system, "[bar]\nsize = 40\nposition = \"left\"\n").unwrap();
        fs::write(user, "[bar]\nsize = 41\n").unwrap();
        let origins = Origins::load(&paths, &crate::load(&paths));
        assert_eq!(origins.of(&["bar", "size"]), Origin::User);
        assert_eq!(origins.of(&["bar", "position"]), Origin::System);
        assert_eq!(origins.of(&["bar", "enabled"]), Origin::Default);

        fs::write(user, "[bar]\nsize = 4\n").unwrap();
        let origins = Origins::load(&paths, &crate::load(&paths));
        assert_eq!(origins.of(&["bar", "size"]), Origin::System);
        fs::remove_dir_all(&dir).unwrap();
    }
}
