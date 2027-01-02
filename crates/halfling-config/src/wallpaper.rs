//! The `[wallpaper]` section: which picture each output shows, and the changes
//! made to it by the browser, the settings application and `halflingctl`. No
//! GTK, and nothing here reads a picture.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};

use crate::capture::Dirs;
use crate::edit::{Edit, Scalar};
use crate::{Bar, Position};

/// `path` for the wallpaper halfling draws itself, which an empty one means
/// too.
pub const GENERATED: &str = "generated";
/// The arrangement of it, the same for everyone.
pub const DEFAULT_SEED: u32 = 3;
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
    /// The picture: an absolute path or one under `~`. `generated`, or empty,
    /// is the wallpaper halfling draws itself; `none` is a solid color.
    #[serde(deserialize_with = "picture_path")]
    pub path: String,
    pub fit: Fit,
    /// The solid color, `#rrggbb`, where `path` is `none`. Empty follows the
    /// style. Behind a picture the color always follows the style.
    #[serde(deserialize_with = "color")]
    pub color: String,
    /// Where the browser looks; `default` stands for the standard places.
    #[serde(deserialize_with = "directories")]
    pub directories: Vec<String>,
    /// Whether the login screen shows halfling's own, blurred. Read from the
    /// system's file.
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fit: Option<Fit>,
}

impl Default for Wallpaper {
    fn default() -> Self {
        Self {
            path: String::new(),
            fit: Fit::Fill,
            color: String::new(),
            directories: vec![DEFAULT_DIRECTORIES.into()],
            use_on_login: true,
            outputs: BTreeMap::new(),
        }
    }
}

/// Whether `path` is one of the default pictures that halfling's packages once
/// installed, and no longer do.
fn removed_default(path: &str) -> bool {
    let Some((prefix, name)) = path.rsplit_once("/share/backgrounds/halfling/") else {
        return false;
    };
    matches!(name, "halfling.svg" | "halfling-dark.svg")
        && (matches!(prefix, "/usr" | "/run/current-system/sw" | "~/.nix-profile")
            || prefix.starts_with("/etc/profiles/per-user/")
            || prefix.ends_with("/.nix-profile")
            || prefix
                .strip_prefix("/nix/store/")
                .is_some_and(|package| !package.contains('/') && package.contains("-halfling-")))
}

/// What one output is to show.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Choice {
    /// `None` for the color alone and for the generated wallpaper.
    pub picture: Option<PathBuf>,
    /// The seed, where halfling draws the wallpaper itself.
    pub generated: Option<u32>,
    pub fit: Fit,
    pub color: [u8; 3],
}

/// `share/backgrounds/halfling` beside the running program: what it is under is
/// where the standard folders look for the system's backgrounds. halfling
/// installs no picture of its own.
pub fn packaged_directory() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os(DATA_ENV) {
        return Some(PathBuf::from(dir).join("backgrounds/halfling"));
    }
    let exe = std::env::current_exe().ok()?;
    Some(exe.parent()?.parent()?.join("share/backgrounds/halfling"))
}

/// The logical pixels a bar takes from the left, top, right and bottom edges,
/// which the generated wallpaper keeps out of.
pub fn reserved(bar: &Bar, visible: bool) -> [u32; 4] {
    let mut edges = [0; 4];
    if visible {
        let at = match bar.position {
            Position::Left => 0,
            Position::Top => 1,
            Position::Right => 2,
            Position::Bottom => 3,
        };
        edges[at] = bar.size;
    }
    edges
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
    /// The color behind a picture in this style.
    pub fn backdrop(dark: bool) -> [u8; 3] {
        parse_color(if dark { DARK_COLOR } else { LIGHT_COLOR }).unwrap_or_default()
    }

    /// The solid color, where that is what is shown.
    pub fn color(&self, dark: bool) -> [u8; 3] {
        parse_color(&self.color).unwrap_or_else(|| Self::backdrop(dark))
    }

    /// The path, as the file says it, that `output` uses; empty for the
    /// wallpaper halfling draws itself, and `generated` for a default picture
    /// that no longer comes with it. An output's own settings come before the
    /// general ones.
    pub fn path_for(&self, output: Option<&str>) -> &str {
        let own = output
            .and_then(|name| self.outputs.get(name))
            .and_then(|own| own.path.as_deref())
            .filter(|path| !path.is_empty());
        let chosen = own.unwrap_or(&self.path);
        if removed_default(chosen) {
            GENERATED
        } else {
            chosen
        }
    }

    pub fn fit_for(&self, output: Option<&str>) -> Fit {
        output
            .and_then(|name| self.outputs.get(name))
            .and_then(|own| own.fit)
            .unwrap_or(self.fit)
    }

    /// What `output` shows.
    pub fn choice(&self, output: Option<&str>, dark: bool, dirs: &Dirs) -> Choice {
        let path = self.path_for(output);
        let (picture, generated) = match path {
            NO_PICTURE => (None, None),
            "" | GENERATED => (None, Some(DEFAULT_SEED)),
            path => (dirs.expand(path), None),
        };
        // Only a solid color is the user's.
        let color = if path == NO_PICTURE {
            self.color(dark)
        } else {
            Self::backdrop(dark)
        };
        Choice {
            picture,
            generated,
            fit: self.fit_for(output),
            color,
        }
    }
}

/// A change to what is shown: everywhere, or on one output.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Selection {
    pub output: Option<String>,
    /// A picture: a path, `generated` or `none`.
    pub pick: Option<String>,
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
            if let Some(path) = &self.pick {
                own.path = Some(path.clone());
            }
            if let Some(fit) = self.fit {
                own.fit = Some(fit);
            }
            return;
        }
        for own in config.outputs.values_mut() {
            if self.pick.is_some() {
                own.path = None;
            }
            if self.fit.is_some() {
                own.fit = None;
            }
        }
        if let Some(path) = &self.pick {
            config.path = path.clone();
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
        match &self.output {
            Some(name) => {
                let key = |key: &'static str| ["wallpaper", "outputs", name.as_str(), key];
                if let Some(path) = &self.pick {
                    edits.push(Edit::set(key("path"), text(path)));
                }
                if let Some(fit) = self.fit {
                    edits.push(Edit::set(key("fit"), text(fit.name())));
                }
            }
            None => {
                for (name, own) in &current.outputs {
                    let key = |key: &'static str| ["wallpaper", "outputs", name.as_str(), key];
                    if self.pick.is_some() && own.path.is_some() {
                        edits.push(Edit::unset(key("path")));
                    }
                    if self.fit.is_some() && own.fit.is_some() {
                        edits.push(Edit::unset(key("fit")));
                    }
                }
                if let Some(path) = &self.pick {
                    edits.push(Edit::set(["wallpaper", "path"], text(path)));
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
    if path.is_empty() || path == NO_PICTURE || path == GENERATED || usable_path(&path) {
        Ok(path)
    } else {
        Err(E::custom(format!(
            "the picture {path:?} is not an absolute path, one under ~, \"{GENERATED}\" or \"{NO_PICTURE}\""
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
        assert!(wallpaper.use_on_login);
        assert_eq!(wallpaper.fit, Fit::Fill);
        assert_eq!(wallpaper.directories, ["default"]);
        assert_eq!(wallpaper.color(true), [0x22, 0x22, 0x26]);
        assert_eq!(wallpaper.color(false), [0xfa, 0xfa, 0xfb]);
        assert_eq!(Wallpaper::backdrop(true), wallpaper.color(true));
        // Nothing said is the generated wallpaper in the shipped arrangement,
        // in both styles.
        for dark in [false, true] {
            let choice = wallpaper.choice(None, dark, &dirs());
            assert_eq!((choice.picture, choice.generated), (None, Some(3)));
        }
    }

    #[test]
    fn the_generated_wallpaper_is_in_the_shipped_arrangement() {
        let wallpaper = config(
            "[wallpaper]\npath = \"/a\"\n[wallpaper.outputs.\"DP-1\"]\npath = \"generated\"",
        );
        let at = |output| wallpaper.choice(output, false, &dirs());
        assert_eq!(at(None).generated, None);
        assert_eq!(at(Some("DP-1")).generated, Some(DEFAULT_SEED));
        assert_eq!(at(Some("DP-1")).picture, None);
        let selection = Selection {
            pick: Some(GENERATED.into()),
            ..Selection::default()
        };
        let mut chosen = wallpaper.clone();
        selection.apply_to(&mut chosen);
        assert_eq!(
            chosen.choice(Some("DP-1"), true, &dirs()).generated,
            Some(DEFAULT_SEED)
        );
    }

    #[test]
    fn a_removed_default_picture_is_the_generated_wallpaper() {
        for path in [
            "/usr/share/backgrounds/halfling/halfling.svg",
            "/run/current-system/sw/share/backgrounds/halfling/halfling-dark.svg",
            "/etc/profiles/per-user/u/share/backgrounds/halfling/halfling.svg",
            "~/.nix-profile/share/backgrounds/halfling/halfling.svg",
            "/home/u/.nix-profile/share/backgrounds/halfling/halfling.svg",
            "/nix/store/abc-halfling-0.1.0/share/backgrounds/halfling/halfling.svg",
        ] {
            for text in [
                format!("[wallpaper]\npath = \"{path}\""),
                format!("[wallpaper]\noutputs = {{ \"DP-1\" = {{ path = \"{path}\" }} }}"),
            ] {
                let choice = config(&text).choice(Some("DP-1"), true, &dirs());
                assert_eq!(
                    (choice.picture, choice.generated),
                    (None, Some(3)),
                    "{text}"
                );
            }
        }
        // Anything else is taken at its word, there or not.
        for path in [
            "/usr/share/backgrounds/halfling/other.svg",
            "/usr/share/backgrounds/halfling.svg",
            "/home/u/share/backgrounds/halfling/halfling.svg",
            "~/.local/share/backgrounds/halfling/halfling.svg",
            "/nix/store/abc-other-1/share/backgrounds/halfling/halfling.svg",
        ] {
            let choice =
                config(&format!("[wallpaper]\npath = \"{path}\"")).choice(None, true, &dirs());
            assert!(
                choice.picture.is_some() && choice.generated.is_none(),
                "{path}"
            );
        }
    }

    #[test]
    fn a_bar_is_reserved_for_on_its_edge() {
        let mut bar = Bar::default();
        for (position, edges) in [
            (Position::Left, [32, 0, 0, 0]),
            (Position::Top, [0, 32, 0, 0]),
            (Position::Right, [0, 0, 32, 0]),
            (Position::Bottom, [0, 0, 0, 32]),
        ] {
            bar.position = position;
            assert_eq!(reserved(&bar, true), edges);
            assert_eq!(reserved(&bar, false), [0; 4]);
        }
    }

    #[test]
    fn the_output_decides_the_picture() {
        let wallpaper = config(
            r##"
            [wallpaper]
            path = "~/light.png"
            fit = "tile"
            color = "#102030"
            [wallpaper.outputs."DP-1"]
            path = "/one.png"
            [wallpaper.outputs."DP-2"]
            fit = "center"
            [wallpaper.outputs."DP.3"]
            path = "none"
            "##,
        );
        let at = |output| wallpaper.path_for(output);
        assert_eq!(at(None), "~/light.png");
        assert_eq!(at(Some("eDP-1")), "~/light.png");
        assert_eq!(at(Some("DP-1")), "/one.png");
        assert_eq!(at(Some("DP-2")), "~/light.png");
        assert_eq!(wallpaper.fit_for(Some("DP-2")), Fit::Center);
        assert_eq!(wallpaper.fit_for(Some("DP-1")), Fit::Tile);
        // The color is the user's only where it is all there is.
        let choice = wallpaper.choice(Some("DP.3"), true, &dirs());
        assert_eq!((choice.picture, choice.color), (None, [0x10, 0x20, 0x30]));
        let choice = wallpaper.choice(None, false, &dirs());
        assert_eq!(choice.picture, Some("/home/u/light.png".into()));
        assert_eq!(choice.color, [0xfa, 0xfa, 0xfb]);
        let choice = wallpaper.choice(None, true, &dirs());
        assert_eq!(choice.color, [0x22, 0x22, 0x26]);
    }

    #[test]
    fn retired_keys_are_ignored() {
        let loaded = load_layers([(
            PathBuf::from("/x.toml"),
            Ok(
                "[wallpaper]\nenabled = false\npath_dark = \"/d.png\"\nseed = 7\n\
                in_overview_backdrop = false\nuse_on_lock = false\n\
                [wallpaper.outputs.\"DP-1\"]\npath = \"/one.png\"\npath_dark = \"/d1.png\""
                    .to_owned(),
            ),
        )]);
        assert!(loaded.errors.is_empty(), "{:?}", loaded.errors);
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        assert_eq!(loaded.config.wallpaper.path_for(Some("DP-1")), "/one.png");
    }

    #[test]
    fn bad_values_are_refused() {
        for line in [
            "path = \"relative.png\"",
            "path = \"a\\nb\"",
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
        let load = || crate::load(&paths).config.wallpaper;
        let pick = |output: Option<&str>, pick: Option<&str>, fit| Selection {
            output: output.map(str::to_owned),
            pick: pick.map(str::to_owned),
            fit,
            color: None,
        };
        let steps = [
            pick(Some("DP-1"), Some("/one"), Some(Fit::Fit)),
            pick(Some("Some.Screen 2"), Some("/l"), None),
            pick(None, None, Some(Fit::Center)),
            pick(None, Some("/all"), None),
            Selection {
                pick: Some(NO_PICTURE.into()),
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
                assert_eq!(
                    (after.path_for(output), after.fit_for(output)),
                    (expected.path_for(output), expected.fit_for(output)),
                    "{step:?} {output:?}"
                );
            }
            assert_eq!(after.color, expected.color);
        }
        // The general choice cleared the outputs'.
        assert_eq!(load().path_for(Some("DP-1")), NO_PICTURE);
        edit::apply(&paths, &same_on_all(&load())).unwrap();
        assert!(load().outputs.is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }
}
