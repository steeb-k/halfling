//! The installed applications: reading their desktop entries, searching them,
//! remembering which are used and starting them. Plain Rust, no GTK.
//!
//! [`scan`] reads the directories it is given, [`search::results`] orders what
//! was found, [`plan`] turns an entry into a command and [`launch`] carries it
//! out.

mod entry;
mod exec;
mod launch;
mod scan;
pub mod search;
pub mod terminals;
mod usage;

use std::env;
use std::ffi::OsString;
use std::path::PathBuf;

pub use exec::{ExecError, Fields, expand};
pub use launch::{
    ActivationError, Activator, Plan, SessionBus, Spawner, Started, find_program, launch, plan,
    usable_token,
};
pub use scan::scan;
pub use search::SearchText;
pub use usage::Usage;

/// What halfling calls its desktop in `OnlyShowIn` and `NotShowIn`, then whose
/// entries it shows as well.
pub const DESKTOPS: [&str; 2] = ["halfling", "GNOME"];

/// Where to look. Given explicitly, so that tests look nowhere else.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Environment {
    /// The `applications` directories, the one that wins first.
    pub directories: Vec<PathBuf>,
    /// `PATH`.
    pub path: Vec<PathBuf>,
    /// The language of messages, such as `de_DE.UTF-8`.
    pub locale: Option<String>,
}

impl Environment {
    pub fn from_env() -> Self {
        Self::resolve(|name| env::var_os(name))
    }

    fn resolve(var: impl Fn(&str) -> Option<OsString>) -> Self {
        let set = |name: &str| var(name).filter(|value| !value.is_empty());
        // The specification says to ignore relative directories.
        let data_home = set("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| set("HOME").map(|home| PathBuf::from(home).join(".local/share")));
        let data_dirs =
            set("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into());
        let mut directories: Vec<PathBuf> = Vec::new();
        for directory in data_home
            .into_iter()
            .chain(env::split_paths(&data_dirs))
            .filter(|path| path.is_absolute())
        {
            let applications = directory.join("applications");
            if !directories.contains(&applications) {
                directories.push(applications);
            }
        }
        Self {
            directories,
            path: set("PATH")
                .map(|path| env::split_paths(&path).collect())
                .unwrap_or_default(),
            locale: ["LC_ALL", "LC_MESSAGES", "LANG"]
                .into_iter()
                .find_map(set)
                .and_then(|value| value.into_string().ok()),
        }
    }
}

/// One application that is to be shown.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct App {
    /// The desktop file id, `.desktop` included.
    pub id: String,
    /// The desktop file.
    pub file: PathBuf,
    pub name: String,
    pub generic_name: Option<String>,
    pub comment: Option<String>,
    pub keywords: Vec<String>,
    /// An icon name or an absolute path.
    pub icon: Option<String>,
    /// As in the file, apart from the general string escapes.
    pub exec: Option<String>,
    /// The working directory.
    pub directory: Option<String>,
    pub terminal: bool,
    /// `Categories`, such as `TerminalEmulator`.
    pub categories: Vec<String>,
    /// `X-TerminalArgExec`: what introduces a command to run, for a terminal
    /// emulator that says so.
    pub terminal_arg_exec: Option<String>,
    pub dbus_activatable: bool,
    pub actions: Vec<Action>,
    /// What searching looks at.
    pub search: SearchText,
}

impl App {
    /// The line under the name.
    pub fn description(&self) -> Option<&str> {
        self.comment.as_deref().or(self.generic_name.as_deref())
    }
}

/// An entry of `Actions=`, such as "New Private Window".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Action {
    pub id: String,
    pub name: String,
    pub icon: Option<String>,
    pub exec: Option<String>,
}

#[cfg(test)]
pub(crate) mod fixtures {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::{Path, PathBuf};

    /// A fresh directory for one test.
    pub fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("halfling-apps-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    pub fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    pub fn program(path: &Path) {
        write(path, "#!/bin/sh\n");
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_environment_says_where_to_look() {
        let vars = [
            ("HOME", "/home/u"),
            ("XDG_DATA_DIRS", "/a:relative:/b:/a"),
            ("PATH", "/bin:/usr/bin"),
            ("LANG", "de_DE.UTF-8"),
        ];
        let environment = Environment::resolve(|name| {
            vars.iter()
                .find(|(known, _)| *known == name)
                .map(|(_, value)| OsString::from(value))
        });
        assert_eq!(
            environment.directories,
            [
                "/home/u/.local/share/applications",
                "/a/applications",
                "/b/applications"
            ]
            .map(PathBuf::from)
        );
        assert_eq!(environment.path.len(), 2);
        assert_eq!(environment.locale.as_deref(), Some("de_DE.UTF-8"));
    }
}
