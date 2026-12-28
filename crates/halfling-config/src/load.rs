//! Reading, checking and merging the layers.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::{Config, Paths};

/// The result of loading every layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loaded {
    /// The merge of the defaults and every layer that was accepted.
    pub config: Config,
    pub warnings: Vec<Warning>,
    /// One per rejected file. A rejected file contributes nothing to `config`.
    pub errors: Vec<ConfigError>,
}

/// A key that halfling does not know. It is ignored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Warning {
    pub file: PathBuf,
    pub key: String,
}

impl fmt::Display for Warning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}: unknown key `{}` ignored",
            self.file.display(),
            self.key
        )
    }
}

/// Why a file was rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    pub file: PathBuf,
    /// 1-based, when the problem is at a particular place.
    pub line: Option<usize>,
    /// Dotted key, when the problem is with a particular value.
    pub key: Option<String>,
    pub message: String,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.file.display())?;
        if let Some(line) = self.line {
            write!(f, ":{line}")?;
        }
        if let Some(key) = &self.key {
            write!(f, ": key `{key}`")?;
        }
        write!(f, ": {}", self.message)
    }
}

impl std::error::Error for ConfigError {}

/// Loads the system and user files over the compiled-in defaults. A missing
/// file is skipped.
pub fn load(paths: &Paths) -> Loaded {
    let layers = paths.files().filter_map(|file| read(file));
    load_layers(layers)
}

/// The contents of one file, or why it could not be read.
fn read(file: &Path) -> Option<(PathBuf, Result<String, String>)> {
    match std::fs::read_to_string(file) {
        Ok(text) => Some((file.to_owned(), Ok(text))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => Some((file.to_owned(), Err(format!("cannot read: {error}")))),
    }
}

/// [`load`] without the filesystem: layers are given lowest first.
pub fn load_layers(layers: impl IntoIterator<Item = (PathBuf, Result<String, String>)>) -> Loaded {
    let mut config = Config::default();
    let mut merged = toml::Table::new();
    let mut warnings = Vec::new();
    let mut errors = Vec::new();

    for (file, text) in layers {
        let checked = match &text {
            Ok(text) => check(&file, text),
            Err(message) => Err(ConfigError {
                file: file.clone(),
                line: None,
                key: None,
                message: message.clone(),
            }),
        };
        // Files that are valid alone can still clash once merged: an enum may
        // also be written as a table, `position = { top = {} }`.
        let accepted = checked.and_then(|(table, unknown)| {
            let mut candidate = merged.clone();
            merge(&mut candidate, table);
            match Config::deserialize(candidate.clone()) {
                Ok(config) => Ok((config, candidate, unknown)),
                Err(error) => Err(ConfigError {
                    file: file.clone(),
                    line: None,
                    key: None,
                    message: format!("conflicts with a lower layer: {}", error.message()),
                }),
            }
        });
        match accepted {
            Ok((next, table, unknown)) => {
                config = next;
                merged = table;
                warnings.extend(unknown.into_iter().map(|key| Warning {
                    file: file.clone(),
                    key,
                }));
            }
            Err(error) => errors.push(error),
        }
    }

    Loaded {
        config,
        warnings,
        errors,
    }
}

/// Checks one file on its own. Returns its table and the keys nobody knows.
fn check(file: &Path, text: &str) -> Result<(toml::Table, Vec<String>), ConfigError> {
    let syntax = |error: toml::de::Error| ConfigError {
        file: file.to_owned(),
        line: error.span().map(|span| line_of(text, span.start)),
        key: None,
        message: error.message().to_owned(),
    };

    let table: toml::Table = toml::from_str(text).map_err(syntax)?;

    let mut unknown = Vec::new();
    let mut record = |path: serde_ignored::Path<'_>| unknown.push(path.to_string());
    let deserializer = toml::Deserializer::parse(text).map_err(syntax)?;
    let ignoring = serde_ignored::Deserializer::new(deserializer, &mut record);
    serde_path_to_error::deserialize::<_, Config>(ignoring).map_err(|error| {
        let key = error.path().to_string();
        ConfigError {
            key: (key != ".").then_some(key),
            ..syntax(error.into_inner())
        }
    })?;

    Ok((table, unknown))
}

/// Deep merge: tables merge key by key, anything else is replaced.
fn merge(base: &mut toml::Table, over: toml::Table) {
    for (key, value) in over {
        match (base.get_mut(&key), value) {
            (Some(toml::Value::Table(base)), toml::Value::Table(over)) => merge(base, over),
            (_, value) => {
                base.insert(key, value);
            }
        }
    }
}

fn line_of(text: &str, offset: usize) -> usize {
    let end = offset.min(text.len());
    1 + text.as_bytes()[..end]
        .iter()
        .filter(|&&byte| byte == b'\n')
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ColorScheme, Module, Position};

    fn layers(texts: &[&str]) -> Loaded {
        load_layers(
            texts
                .iter()
                .enumerate()
                .map(|(i, text)| (PathBuf::from(format!("/{i}.toml")), Ok(text.to_string()))),
        )
    }

    fn rejected(text: &str) -> ConfigError {
        let mut loaded = layers(&[text]);
        assert_eq!(loaded.config, Config::default());
        assert_eq!(loaded.errors.len(), 1, "{:?}", loaded.errors);
        loaded.errors.remove(0)
    }

    #[test]
    fn no_files_gives_the_defaults() {
        let loaded = layers(&[]);
        assert_eq!(loaded.config, Config::default());
        assert!(loaded.errors.is_empty() && loaded.warnings.is_empty());
    }

    #[test]
    fn later_layers_win_per_key() {
        let system = r#"
            [bar]
            size = 40
            position = "bottom"
            [bar.clock]
            format = "%H"
            format_vertical = "%M"
        "#;
        let user = r#"
            [appearance]
            color_scheme = "dark"
            [bar]
            position = "left"
            end = ["clock"]
            center = []
            [bar.clock]
            format = "%T"
        "#;
        let config = layers(&[system, user]).config;
        assert_eq!(config.bar.size, 40);
        assert_eq!(config.bar.position, Position::Left);
        assert_eq!(config.bar.clock.format, "%T");
        assert_eq!(config.bar.clock.format_vertical, "%M");
        assert_eq!(config.bar.end, [Module::Clock]);
        assert_eq!(config.bar.center, []);
        assert_eq!(config.bar.start, Config::default().bar.start);
        assert_eq!(config.appearance.color_scheme, ColorScheme::Dark);
        assert_eq!(config.appearance.font, "IBM Plex Sans");
    }

    #[test]
    fn unknown_keys_warn_and_are_ignored() {
        let loaded = layers(&["nonsense = 1\n[bar]\nsize = 30\nwobble = true\n[bar.clock]\nx = 1"]);
        assert!(loaded.errors.is_empty(), "{:?}", loaded.errors);
        assert_eq!(loaded.config.bar.size, 30);
        let mut keys: Vec<_> = loaded.warnings.iter().map(|w| w.key.as_str()).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["bar.clock.x", "bar.wobble", "nonsense"]);
    }

    #[test]
    fn wrong_type_names_key_and_line() {
        let error = rejected("[bar]\nenabled = true\nsize = \"big\"\n");
        assert_eq!(error.key.as_deref(), Some("bar.size"));
        assert_eq!(error.line, Some(3));
    }

    #[test]
    fn bad_values_name_key_and_line() {
        for (text, key) in [
            ("[bar]\nposition = \"middle\"", "bar.position"),
            (
                "[appearance]\ncolor_scheme = \"mauve\"",
                "appearance.color_scheme",
            ),
            ("[bar]\nstart = [\"weather\"]", "bar.start[0]"),
            ("[bar]\nsize = 4", "bar.size"),
            ("[bar.clock]\nformat = \"%Q\"", "bar.clock.format"),
            ("[appearance]\nfont = 'a\"b'", "appearance.font"),
        ] {
            let error = rejected(text);
            assert_eq!(error.key.as_deref(), Some(key), "{error}");
            assert_eq!(error.line, Some(2), "{error}");
        }
    }

    #[test]
    fn syntax_errors_name_the_line() {
        let error = rejected("[bar]\nsize = 32\nposition = \n");
        assert_eq!(error.line, Some(3), "{error}");
        assert!(error.to_string().starts_with("/0.toml:3: "), "{error}");
    }

    #[test]
    fn a_rejected_file_leaves_the_other_layers() {
        let loaded = layers(&["[bar]\nsize = 40", "[bar]\nsize = "]);
        assert_eq!(loaded.config.bar.size, 40);
        assert_eq!(loaded.errors.len(), 1);
    }

    #[test]
    fn files_that_clash_when_merged_are_an_error() {
        let loaded = layers(&[
            "[bar]\nposition = { bottom = {} }",
            "[bar]\nposition = { left = {} }",
        ]);
        assert_eq!(loaded.config.bar.position, Position::Bottom);
        assert_eq!(loaded.errors.len(), 1);
        assert_eq!(loaded.errors[0].file, PathBuf::from("/1.toml"));
    }

    #[test]
    fn the_shown_config_loads_back_unchanged() {
        let config = Config::default();
        let text = toml::to_string_pretty(&config).unwrap();
        let loaded = layers(&[&text]);
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        assert_eq!(loaded.config, config);
    }
}
