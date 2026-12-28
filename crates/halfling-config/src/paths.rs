//! Where the config layers live.

use std::env;
use std::path::PathBuf;

/// The system layer, written by Nix or by a distribution package.
pub const SYSTEM_CONFIG: &str = "/etc/halfling/config.toml";

/// Overrides [`SYSTEM_CONFIG`], for tests and development.
pub const SYSTEM_CONFIG_ENV: &str = "HALFLING_SYSTEM_CONFIG";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    pub system: PathBuf,
    /// `None` when neither `XDG_CONFIG_HOME` nor `HOME` is usable.
    pub user: Option<PathBuf>,
    /// The user stylesheet, next to the user file.
    pub style: Option<PathBuf>,
}

impl Paths {
    pub fn from_env() -> Self {
        let var = |name| env::var_os(name).map(PathBuf::from);
        Self::resolve(var(SYSTEM_CONFIG_ENV), var("XDG_CONFIG_HOME"), var("HOME"))
    }

    fn resolve(
        system: Option<PathBuf>,
        xdg_config_home: Option<PathBuf>,
        home: Option<PathBuf>,
    ) -> Self {
        // The XDG spec says to ignore relative values.
        let base = xdg_config_home
            .filter(|path| path.is_absolute())
            .or_else(|| {
                home.filter(|path| path.is_absolute())
                    .map(|home| home.join(".config"))
            });
        let dir = base.map(|base| base.join("halfling"));
        Self {
            system: system
                .filter(|path| !path.as_os_str().is_empty())
                .unwrap_or_else(|| SYSTEM_CONFIG.into()),
            user: dir.as_ref().map(|dir| dir.join("config.toml")),
            style: dir.map(|dir| dir.join("style.css")),
        }
    }

    /// The config files, lowest layer first.
    pub fn files(&self) -> impl Iterator<Item = &PathBuf> {
        std::iter::once(&self.system).chain(self.user.as_ref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xdg_config_home_wins_over_home() {
        let paths = Paths::resolve(None, Some("/x".into()), Some("/home/u".into()));
        assert_eq!(paths.system, PathBuf::from(SYSTEM_CONFIG));
        assert_eq!(paths.user, Some("/x/halfling/config.toml".into()));
        assert_eq!(paths.style, Some("/x/halfling/style.css".into()));
    }

    #[test]
    fn relative_xdg_config_home_is_ignored() {
        let paths = Paths::resolve(None, Some("rel".into()), Some("/home/u".into()));
        assert_eq!(
            paths.user,
            Some("/home/u/.config/halfling/config.toml".into())
        );
    }
}
