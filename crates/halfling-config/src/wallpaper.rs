//! The `[wallpaper]` section: which picture each output shows, and the changes
//! made to it by the browser, the settings application and `halflingctl`. No
//! GTK, and nothing here reads a picture.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};

use crate::capture::Dirs;
use crate::edit::{Edit, Scalar};

/// `path` for no picture, only the color.
pub const NO_PICTURE: &str = "none";
/// In `directories`, the standard places.
pub const DEFAULT_DIRECTORIES: &str = "default";

/// The color behind the picture when `color` is not set: the window color of
/// each style.
pub const DARK_COLOR: &str = "#222226";
pub const LIGHT_COLOR: &str = "#fafafb";

/// Overrides where the pictures that come with halfling are looked for.
pub const DATA_ENV: &str = "HALFLING_DATA_DIR";

/// How a picture is put on an output.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Fit {
    /// Covers the output, cropped from the center.
    #[default]
    Fill,
    /// Whole, with the color around it.
    Fit,
    /// Covers the output, out of proportion if need be.
    Stretch,
    /// At its own size in the middle.
    Center,
    /// At its own size, repeated.
    Tile,
}

impl Fit {
    pub const ALL: [Self; 5] = [
        Self::Fill,
        Self::Fit,
        Self::Stretch,
        Self::Center,
        Self::Tile,
    ];

    /// The name in the file and on a command line.
    pub fn name(self) -> &'static str {
        match self {
            Self::Fill => "fill",
            Self::Fit => "fit",
            Self::Stretch => "stretch",
            Self::Center => "center",
            Self::Tile => "tile",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Fill => "Fill",
            Self::Fit => "Fit",
            Self::Stretch => "Stretch",
            Self::Center => "Center",
            Self::Tile => "Tile",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|fit| fit.name() == name)
    }
}

/// The desktop background.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Wallpaper {
    /// Off draws nothing and leaves niri's own background.
    pub enabled: bool,
    /// The picture: an absolute path or one under `~`. Empty is the one that
    /// comes with halfling, `none` is the color alone.
    #[serde(deserialize_with = "picture_path")]
    pub path: String,
    /// The picture for the dark style, `path` if empty.
    #[serde(deserialize_with = "picture_path")]
    pub path_dark: String,
    pub fit: Fit,
    /// Behind and around the picture, `#rrggbb`. Empty follows the style.
    #[serde(deserialize_with = "color")]
    pub color: String,
    /// Whether niri's overview shows the picture behind the workspaces.
    pub in_overview_backdrop: bool,
    /// Where the browser looks; `default` stands for the standard places.
    #[serde(deserialize_with = "directories")]
    pub directories: Vec<String>,
    /// Whether the lock screen shows the picture, blurred.
    pub use_on_lock: bool,
    /// Whether the login screen does.
    pub use_on_login: bool,
    /// Per output, by connector name.
    pub outputs: BTreeMap<String, WallpaperOutput>,
}

/// What one output does differently.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WallpaperOutput {
    #[serde(
        deserialize_with = "optional_path",
        skip_serializing_if = "Option::is_none"
    )]
    pub path: Option<String>,
    #[serde(
        deserialize_with = "optional_path",
        skip_serializing_if = "Option::is_none"
    )]
    pub path_dark: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fit: Option<Fit>,
}

impl Default for Wallpaper {
    fn default() -> Self {
        Self {
            enabled: true,
            path: String::new(),
            path_dark: String::new(),
            fit: Fit::Fill,
            color: String::new(),
            in_overview_backdrop: true,
            directories: vec![DEFAULT_DIRECTORIES.into()],
            use_on_lock: true,
            use_on_login: true,
            outputs: BTreeMap::new(),
        }
    }
}

/// What one output is to show.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Choice {
    /// `None` for the color alone.
    pub picture: Option<PathBuf>,
    pub fit: Fit,
    pub color: [u8; 3],
}

/// The pictures that come with halfling: `share/backgrounds/halfling` beside
/// the running program.
pub fn packaged_directory() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os(DATA_ENV) {
        return Some(PathBuf::from(dir).join("backgrounds/halfling"));
    }
    let exe = std::env::current_exe().ok()?;
    Some(exe.parent()?.parent()?.join("share/backgrounds/halfling"))
}

/// The one shown when none is chosen.
pub fn default_picture(packaged: Option<&Path>, dark: bool) -> Option<PathBuf> {
    let name = if dark {
        "halfling-dark.svg"
    } else {
        "halfling.svg"
    };
    Some(packaged?.join(name))
}

/// A list as [`crate::edit::set`] takes one.
pub fn string_array(items: &[String]) -> String {
    let array: toml_edit::Array = items.iter().map(String::as_str).collect();
    toml_edit::Value::from(array).to_string()
}

/// `#rgb` or `#rrggbb`.
pub fn parse_color(text: &str) -> Option<[u8; 3]> {
    let digits = text.strip_prefix('#')?;
    if !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let pair = |at: usize| u8::from_str_radix(digits.get(at..at + 2)?, 16).ok();
    let one = |at: usize| Some(u8::from_str_radix(digits.get(at..at + 1)?, 16).ok()? * 17);
    match digits.len() {
        3 => Some([one(0)?, one(1)?, one(2)?]),
        6 => Some([pair(0)?, pair(2)?, pair(4)?]),
        _ => None,
    }
}

impl Wallpaper {
    pub fn color(&self, dark: bool) -> [u8; 3] {
        let fallback = if dark { DARK_COLOR } else { LIGHT_COLOR };
        parse_color(&self.color)
            .or_else(|| parse_color(fallback))
            .unwrap_or_default()
    }

    /// The path, as the file says it, that `output` uses in this style; empty
    /// for the picture that comes with halfling. An output's own settings come
    /// before the general ones.
    pub fn path_for(&self, output: Option<&str>, dark: bool) -> &str {
        let own = output.and_then(|name| self.outputs.get(name));
        let own_dark = own.and_then(|own| own.path_dark.as_deref());
        let own_light = own.and_then(|own| own.path.as_deref());
        let general_dark = Some(self.path_dark.as_str()).filter(|path| !path.is_empty());
        let chosen = if dark {
            own_dark
                .filter(|path| !path.is_empty())
                .or(own_light.filter(|path| !path.is_empty()))
                .or(general_dark)
        } else {
            own_light.filter(|path| !path.is_empty())
        };
        chosen.unwrap_or(&self.path)
    }

    pub fn fit_for(&self, output: Option<&str>) -> Fit {
        output
            .and_then(|name| self.outputs.get(name))
            .and_then(|own| own.fit)
            .unwrap_or(self.fit)
    }

    /// What `output` shows, `packaged` being [`packaged_directory`].
    pub fn choice(
        &self,
        output: Option<&str>,
        dark: bool,
        dirs: &Dirs,
        packaged: Option<&Path>,
    ) -> Choice {
        let picture = match self.path_for(output, dark) {
            NO_PICTURE => None,
            "" => default_picture(packaged, dark),
            path => dirs.expand(path),
        };
        Choice {
            picture,
            fit: self.fit_for(output),
            color: self.color(dark),
        }
    }
}

/// A picture chosen, by the browser or a command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pick {
    /// One picture for both styles, or for `none`.
    Both(String),
    /// A light picture and its dark companion.
    Pair(String, String),
    /// Only the dark style's.
    Dark(String),
}

/// A change to what is shown: everywhere, or on one output.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Selection {
    pub output: Option<String>,
    pub pick: Option<Pick>,
    pub fit: Option<Fit>,
    /// `#rrggbb`; goes with no picture.
    pub color: Option<String>,
}

impl Selection {
    pub fn is_empty(&self) -> bool {
        self.pick.is_none() && self.fit.is_none() && self.color.is_none()
    }

    /// `config` with this change made, as [`Self::edits`] would make it.
    pub fn apply_to(&self, config: &mut Wallpaper) {
        if let Some(color) = &self.color {
            config.color = color.clone();
        }
        if let Some(name) = &self.output {
            let own = config.outputs.entry(name.clone()).or_default();
            match &self.pick {
                Some(Pick::Both(path)) => {
                    own.path = Some(path.clone());
                    own.path_dark = None;
                }
                Some(Pick::Pair(light, dark)) => {
                    own.path = Some(light.clone());
                    own.path_dark = Some(dark.clone());
                }
                Some(Pick::Dark(path)) => own.path_dark = Some(path.clone()),
                None => {}
            }
            if let Some(fit) = self.fit {
                own.fit = Some(fit);
            }
            return;
        }
        for own in config.outputs.values_mut() {
            match &self.pick {
                Some(Pick::Both(_) | Pick::Pair(..)) => {
                    own.path = None;
                    own.path_dark = None;
                }
                Some(Pick::Dark(_)) => own.path_dark = None,
                None => {}
            }
            if self.fit.is_some() {
                own.fit = None;
            }
        }
        match &self.pick {
            Some(Pick::Both(path)) => {
                config.path = path.clone();
                config.path_dark = String::new();
            }
            Some(Pick::Pair(light, dark)) => {
                config.path = light.clone();
                config.path_dark = dark.clone();
            }
            Some(Pick::Dark(path)) => config.path_dark = path.clone(),
            None => {}
        }
        if let Some(fit) = self.fit {
            config.fit = fit;
        }
    }

    /// The changes to the user file. `current` says which outputs have
    /// settings of their own to be cleared.
    pub fn edits(&self, current: &Wallpaper) -> Vec<Edit> {
        let mut edits = Vec::new();
        let text = |value: &str| Scalar::Text(value.to_owned());
        if let Some(color) = &self.color {
            edits.push(Edit::set(["wallpaper", "color"], text(color)));
        }
        let (path, dark) = match &self.pick {
            Some(Pick::Both(path)) => (Some(path), Some(None)),
            Some(Pick::Pair(light, dark)) => (Some(light), Some(Some(dark))),
            Some(Pick::Dark(path)) => (None, Some(Some(path))),
            None => (None, None),
        };
        match &self.output {
            Some(name) => {
                let key = |key: &'static str| ["wallpaper", "outputs", name.as_str(), key];
                if let Some(path) = path {
                    edits.push(Edit::set(key("path"), text(path)));
                }
                match dark {
                    Some(Some(dark)) => edits.push(Edit::set(key("path_dark"), text(dark))),
                    Some(None) => edits.push(Edit::unset(key("path_dark"))),
                    None => {}
                }
                if let Some(fit) = self.fit {
                    edits.push(Edit::set(key("fit"), text(fit.name())));
                }
            }
            None => {
                for (name, own) in &current.outputs {
                    let key = |key: &'static str| ["wallpaper", "outputs", name.as_str(), key];
                    if path.is_some() && own.path.is_some() {
                        edits.push(Edit::unset(key("path")));
                    }
                    if dark.is_some() && own.path_dark.is_some() {
                        edits.push(Edit::unset(key("path_dark")));
                    }
                    if self.fit.is_some() && own.fit.is_some() {
                        edits.push(Edit::unset(key("fit")));
                    }
                }
                if let Some(path) = path {
                    edits.push(Edit::set(["wallpaper", "path"], text(path)));
                }
                match dark {
                    Some(Some(dark)) => {
                        edits.push(Edit::set(["wallpaper", "path_dark"], text(dark)));
                    }
                    // Said outright, so that a lower layer's is overridden.
                    Some(None) => edits.push(Edit::set(["wallpaper", "path_dark"], text(""))),
                    None => {}
                }
                if let Some(fit) = self.fit {
                    edits.push(Edit::set(["wallpaper", "fit"], text(fit.name())));
                }
            }
        }
        edits
    }
}

/// The changes that make every output show the same.
pub fn same_on_all(current: &Wallpaper) -> Vec<Edit> {
    current
        .outputs
        .keys()
        .map(|name| Edit::unset(["wallpaper", "outputs", name.as_str()]))
        .collect()
}

fn usable_path(path: &str) -> bool {
    (path == "~" || path.starts_with("~/") || path.starts_with('/'))
        && !path.chars().any(char::is_control)
}

fn checked_path<E: serde::de::Error>(path: String) -> Result<String, E> {
    if path.is_empty() || path == NO_PICTURE || usable_path(&path) {
        Ok(path)
    } else {
        Err(E::custom(format!(
            "the picture {path:?} is not an absolute path, one under ~, or \"{NO_PICTURE}\""
        )))
    }
}

fn picture_path<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    checked_path(String::deserialize(deserializer)?)
}

fn optional_path<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    checked_path(String::deserialize(deserializer)?).map(Some)
}

fn color<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let color = String::deserialize(deserializer)?;
    if !color.is_empty() && parse_color(&color).is_none() {
        return Err(D::Error::custom(format!(
            "the color {color:?} is not #rgb or #rrggbb"
        )));
    }
    Ok(color)
}

fn directories<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<String>, D::Error> {
    let directories = Vec::<String>::deserialize(deserializer)?;
    if let Some(bad) = directories
        .iter()
        .find(|dir| *dir != DEFAULT_DIRECTORIES && !usable_path(dir))
    {
        return Err(D::Error::custom(format!(
            "the directory {bad:?} is not \"{DEFAULT_DIRECTORIES}\", an absolute path or one under ~"
        )));
    }
    Ok(directories)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::{Paths, edit, load_layers};

    fn config(text: &str) -> Wallpaper {
        let loaded = load_layers([(PathBuf::from("/x.toml"), Ok(text.to_owned()))]);
        assert!(
            loaded.errors.is_empty() && loaded.warnings.is_empty(),
            "{:?} {:?}",
            loaded.errors,
            loaded.warnings
        );
        loaded.config.wallpaper
    }

    fn dirs() -> Dirs {
        Dirs::new(Some("/home/u".into()), "")
    }

    #[test]
    fn the_defaults() {
        let wallpaper = config("");
        assert!(wallpaper.enabled && wallpaper.in_overview_backdrop);
        assert!(wallpaper.use_on_lock && wallpaper.use_on_login);
        assert_eq!(wallpaper.fit, Fit::Fill);
        assert_eq!(wallpaper.directories, ["default"]);
        assert_eq!(wallpaper.color(true), [0x22, 0x22, 0x26]);
        assert_eq!(wallpaper.color(false), [0xfa, 0xfa, 0xfb]);
        let packaged = Path::new("/p");
        let choice = wallpaper.choice(None, true, &dirs(), Some(packaged));
        assert_eq!(choice.picture, Some("/p/halfling-dark.svg".into()));
        let choice = wallpaper.choice(None, false, &dirs(), Some(packaged));
        assert_eq!(choice.picture, Some("/p/halfling.svg".into()));
        assert_eq!(wallpaper.choice(None, true, &dirs(), None).picture, None);
    }

    #[test]
    fn scheme_and_output_decide_the_picture() {
        let wallpaper = config(
            r#"
            [wallpaper]
            path = "~/light.png"
            path_dark = "/dark.png"
            fit = "tile"
            [wallpaper.outputs."DP-1"]
            path = "/one.png"
            [wallpaper.outputs."DP-2"]
            path_dark = "/two-dark.png"
            fit = "center"
            [wallpaper.outputs."DP.3"]
            path = "none"
            "#,
        );
        let at = |output, dark| wallpaper.path_for(output, dark);
        assert_eq!(at(None, false), "~/light.png");
        assert_eq!(at(None, true), "/dark.png");
        assert_eq!(at(Some("eDP-1"), true), "/dark.png");
        // An output's one picture serves both styles.
        assert_eq!(at(Some("DP-1"), false), "/one.png");
        assert_eq!(at(Some("DP-1"), true), "/one.png");
        assert_eq!(at(Some("DP-2"), false), "~/light.png");
        assert_eq!(at(Some("DP-2"), true), "/two-dark.png");
        assert_eq!(wallpaper.fit_for(Some("DP-2")), Fit::Center);
        assert_eq!(wallpaper.fit_for(Some("DP-1")), Fit::Tile);
        let choice = wallpaper.choice(Some("DP.3"), true, &dirs(), None);
        assert_eq!(choice.picture, None);
        let choice = wallpaper.choice(None, false, &dirs(), None);
        assert_eq!(choice.picture, Some("/home/u/light.png".into()));
    }

    #[test]
    fn bad_values_are_refused() {
        for line in [
            "path = \"relative.png\"",
            "path_dark = \"a\\nb\"",
            "color = \"red\"",
            "color = \"#12345\"",
            "color = \"#1234567\"",
            "color = \"#é\"",
            "fit = \"cover\"",
            "directories = [\"pictures\"]",
            "outputs = { \"DP-1\" = { path = \"x\" } }",
        ] {
            let text = format!("[wallpaper]\n{line}");
            let loaded = load_layers([(PathBuf::from("/x.toml"), Ok(text))]);
            assert_eq!(loaded.errors.len(), 1, "{line}");
        }
        assert_eq!(parse_color("#abc"), Some([0xaa, 0xbb, 0xcc]));
        assert_eq!(parse_color("#0A0b0C"), Some([10, 11, 12]));
    }

    #[test]
    fn it_survives_a_round_trip() {
        let wallpaper = config(
            "[wallpaper]\npath = \"/a\"\nfit = \"stretch\"\ndirectories = [\"default\", \"~/w\"]\n\
             [wallpaper.outputs.\"DP-1\"]\nfit = \"fit\"",
        );
        let text = crate::Config {
            wallpaper: wallpaper.clone(),
            ..crate::Config::default()
        }
        .to_toml();
        assert_eq!(config_of(&text), wallpaper);
    }

    fn config_of(text: &str) -> Wallpaper {
        load_layers([(PathBuf::from("/x.toml"), Ok(text.to_owned()))])
            .config
            .wallpaper
    }

    /// What the preview shows is what the file says after Apply.
    #[test]
    fn a_selection_writes_what_it_previews() {
        let dir = std::env::temp_dir().join(format!("halfling-wall-sel-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let paths = Paths {
            system: dir.join("system.toml"),
            user: Some(dir.join("config.toml")),
            style: None,
            niri: None,
            state: None,
        };
        fs::write(&paths.system, "[wallpaper]\npath_dark = \"/sys-dark\"\n").unwrap();
        let load = || crate::load(&paths).config.wallpaper;
        let pick = |output: Option<&str>, pick, fit| Selection {
            output: output.map(str::to_owned),
            pick,
            fit,
            color: None,
        };
        let steps = [
            pick(
                Some("DP-1"),
                Some(Pick::Both("/one".into())),
                Some(Fit::Fit),
            ),
            pick(
                Some("Some.Screen 2"),
                Some(Pick::Pair("/l".into(), "/d".into())),
                None,
            ),
            pick(None, Some(Pick::Dark("/night".into())), None),
            pick(None, None, Some(Fit::Center)),
            pick(None, Some(Pick::Both("/all".into())), None),
            Selection {
                pick: Some(Pick::Both(NO_PICTURE.into())),
                color: Some("#102030".into()),
                ..Selection::default()
            },
        ];
        for step in steps {
            let before = load();
            let mut expected = before.clone();
            step.apply_to(&mut expected);
            edit::apply(&paths, &step.edits(&before)).unwrap();
            let after = load();
            for output in [None, Some("DP-1"), Some("Some.Screen 2")] {
                for dark in [false, true] {
                    assert_eq!(
                        (after.path_for(output, dark), after.fit_for(output)),
                        (expected.path_for(output, dark), expected.fit_for(output)),
                        "{step:?} {output:?} {dark}"
                    );
                }
            }
            assert_eq!(after.color, expected.color);
        }
        // The general choice cleared the outputs'.
        assert_eq!(load().path_for(Some("DP-1"), true), NO_PICTURE);
        edit::apply(&paths, &same_on_all(&load())).unwrap();
        assert!(load().outputs.is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }
}
