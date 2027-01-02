//! Where the config layers live.

use std::env;
use std::path::{Path, PathBuf};

/// The system layer, written by Nix or by a distribution package.
pub const SYSTEM_CONFIG: &str = "/etc/halfling/config.toml";

/// The system layer that nothing generates: what the settings application has an
/// administrator write, on every OS. It comes after [`SYSTEM_CONFIG`] and before
/// the user file.
pub const LOCAL_CONFIG: &str = "/var/lib/halfling/config.toml";

/// Overrides [`SYSTEM_CONFIG`], for tests and development.
pub const SYSTEM_CONFIG_ENV: &str = "HALFLING_SYSTEM_CONFIG";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    pub system: PathBuf,
    /// `None` when neither `XDG_CONFIG_HOME` nor `HOME` is usable.
    pub user: Option<PathBuf>,
    /// The user stylesheet, next to the user file.
    pub style: Option<PathBuf>,
    /// niri's config directory, which halfling generates into.
    pub niri: Option<PathBuf>,
    /// Where halfling records what it did (`$XDG_STATE_HOME/halfling`).
    pub state: Option<PathBuf>,
}

impl Paths {
    pub fn from_env() -> Self {
        let var = |name| env::var_os(name).map(PathBuf::from);
        Self::resolve(
            var(SYSTEM_CONFIG_ENV),
            var("XDG_CONFIG_HOME"),
            var("XDG_STATE_HOME"),
            var("HOME"),
        )
    }

    fn resolve(
        system: Option<PathBuf>,
        xdg_config_home: Option<PathBuf>,
        xdg_state_home: Option<PathBuf>,
        home: Option<PathBuf>,
    ) -> Self {
        // The XDG spec says to ignore relative values.
        let home = home.filter(|path| path.is_absolute());
        let xdg = |value: Option<PathBuf>, fallback: &str| {
            value
                .filter(|path| path.is_absolute())
                .or_else(|| home.as_ref().map(|home| home.join(fallback)))
        };
        let base = xdg(xdg_config_home, ".config");
        let state = xdg(xdg_state_home, ".local/state").map(|dir| dir.join("halfling"));
        let niri = base.as_ref().map(|base| base.join("niri"));
        let dir = base.map(|base| base.join("halfling"));
        Self {
            system: system
                .filter(|path| !path.as_os_str().is_empty())
                .unwrap_or_else(|| SYSTEM_CONFIG.into()),
            user: dir.as_ref().map(|dir| dir.join("config.toml")),
            style: dir.map(|dir| dir.join("style.css")),
            niri,
            state,
        }
    }

    /// The writable system layer. Only next to the real system file: where that is
    /// put elsewhere (tests, development), nothing of the machine is read.
    pub fn local(&self) -> Option<PathBuf> {
        (self.system == Path::new(SYSTEM_CONFIG)).then(|| LOCAL_CONFIG.into())
    }

    /// The config files, lowest layer first.
    pub fn files(&self) -> impl Iterator<Item = PathBuf> {
        std::iter::once(self.system.clone())
            .chain(self.local())
            .chain(self.user.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xdg_config_home_wins_over_home() {
        let paths = Paths::resolve(None, Some("/x".into()), None, Some("/home/u".into()));
        assert_eq!(paths.system, PathBuf::from(SYSTEM_CONFIG));
        assert_eq!(paths.user, Some("/x/halfling/config.toml".into()));
        assert_eq!(paths.style, Some("/x/halfling/style.css".into()));
        assert_eq!(paths.niri, Some("/x/niri".into()));
        assert_eq!(paths.state, Some("/home/u/.local/state/halfling".into()));
    }

    #[test]
    fn the_local_layer_is_between_the_system_and_the_user() {
        let paths = Paths::resolve(None, Some("/x".into()), None, None);
        let files: Vec<PathBuf> = paths.files().collect();
        assert_eq!(
            files,
            [
                PathBuf::from("/etc/halfling/config.toml"),
                PathBuf::from("/var/lib/halfling/config.toml"),
                PathBuf::from("/x/halfling/config.toml"),
            ]
        );
    }

    #[test]
    fn a_system_file_put_elsewhere_has_no_local_layer() {
        let paths = Paths::resolve(Some("/t/system.toml".into()), Some("/x".into()), None, None);
        assert_eq!(paths.local(), None);
        assert_eq!(paths.files().count(), 2);
    }

    #[test]
    fn relative_xdg_config_home_is_ignored() {
        let paths = Paths::resolve(None, Some("rel".into()), None, Some("/home/u".into()));
        assert_eq!(
            paths.user,
            Some("/home/u/.config/halfling/config.toml".into())
        );
    }
}
