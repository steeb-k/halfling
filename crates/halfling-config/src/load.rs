//! Reading, checking and merging the layers.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::niri::canonical_key;
use crate::{Config, Paths};

/// Keys that halfling used to read and no longer does, as dotted paths. A config
/// file that still has one loads without a warning and the key is ignored. When
/// a setting is removed from the settings app, add its key here; removing it
/// from the schema is not enough, or the file would warn about it.
pub const RETIRED_KEYS: &[&str] = &[
    // Which windows a layout switch applies to: always all of them.
    "niri.input.keyboard.track_layout",
    // Whether halfling's gestures are on: they always are.
    "gestures.enabled",
    // A custom lock command: halfling always uses its own lock screen.
    "session",
    // Idle times in seconds, now in minutes for each power source.
    "idle.lock_after",
    "idle.display_off_after",
    "idle.suspend_after",
    "idle.locked_display_off_after",
    // The screen is always locked before sleep.
    "idle.lock_before_sleep",
    // The focused window follows the accent; the others are a gray for the
    // style; a window asking for attention has one color.
    "niri.layout.follow_accent",
    "niri.layout.focus_ring.active_color",
    "niri.layout.focus_ring.inactive_color",
    "niri.layout.focus_ring.urgent_color",
    "niri.layout.border.active_color",
    "niri.layout.border.inactive_color",
    "niri.layout.border.urgent_color",
    // Shadows are on or off, and look the same.
    "niri.layout.shadow.softness",
    "niri.layout.shadow.spread",
    "niri.layout.shadow.offset_x",
    "niri.layout.shadow.offset_y",
    "niri.layout.shadow.color",
    "niri.layout.shadow.draw_behind_window",
    // Fixed: the workspace color, and what apps are asked about title bars and
    // maximizing.
    "niri.layout.background_color",
    "niri.window.prefer_no_csd",
    "niri.window.maximize_keeps_border",
    // Going to the workspace already shown does nothing.
    "niri.input.workspace_auto_back_and_forth",
    // The wallpaper: halfling always draws it, in one arrangement, the same for
    // both styles, behind the overview and blurred on the lock screen.
    "wallpaper.enabled",
    "wallpaper.path_dark",
    "wallpaper.seed",
    "wallpaper.in_overview_backdrop",
    "wallpaper.use_on_lock",
    // The bar is always shown.
    "bar.enabled",
    // The clipboard always offers the last copy again, and remembers text up to
    // a fixed length.
    "clipboard.keep_alive",
    "clipboard.max_text_bytes",
    // The dropdown terminal always opens on the focused display.
    "terminal.output",
    // The popup stays up for a fixed time.
    "osd.timeout_ms",
    // The keyboard model is always the computer's.
    "niri.input.keyboard.model",
];

/// Whether `key` (a dotted path, as in a [`Warning`]) is one of [`RETIRED_KEYS`]
/// or inside one: a table stands for everything in it.
pub fn is_retired(key: &str) -> bool {
    // A picture for the dark style, on one display.
    if key
        .strip_prefix("wallpaper.outputs.")
        .is_some_and(|rest| rest.ends_with(".path_dark"))
    {
        return true;
    }
    RETIRED_KEYS.iter().any(|old| {
        key.strip_prefix(old)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
    })
}

/// The result of loading every layer.
#[derive(Debug, Clone, PartialEq)]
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
    let layers = paths.files().filter_map(|file| read(&file));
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
    // The defaults are a real bottom layer: a file that names one output or
    // bind must add to the built-in ones, not replace the whole table.
    let mut merged =
        toml::Table::try_from(Config::default()).expect("the schema is representable in TOML");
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
            override_binds(&mut candidate, &table);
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
    let mut record = |path: serde_ignored::Path<'_>| {
        let key = path.to_string();
        if !is_retired(&key) {
            unknown.push(key);
        }
    };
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

/// The two things about `[niri.binds]` that a plain merge gets wrong. A layer
/// that names an action means a new bind, so nothing of the old one (its
/// arguments, say) may survive. And niri does not care how a key is spelled,
/// so `mod+t` over `Mod+T` is one bind, not two.
fn override_binds(base: &mut toml::Table, over: &toml::Table) {
    let Some(over) = binds(over) else { return };
    let Some(base) = base
        .get_mut("niri")
        .and_then(|niri| niri.get_mut("binds"))
        .and_then(toml::Value::as_table_mut)
    else {
        return;
    };
    for (key, bind) in over {
        let canonical = canonical_key(key);
        let old: Vec<String> = base
            .keys()
            .filter(|known| canonical_key(known) == canonical)
            .cloned()
            .collect();
        for name in old {
            if let Some(value) = base.remove(&name)
                && bind.get("action").is_none()
            {
                base.insert(key.clone(), value);
            }
        }
    }
}

fn binds(table: &toml::Table) -> Option<&toml::Table> {
    table.get("niri")?.get("binds")?.as_table()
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
    use crate::niri::{Arg, Bind, DefaultWidth, Point, PresetWidth};
    use crate::{ColorScheme, Module, PopupPosition, Position};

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
    fn dark_is_the_default_and_the_others_can_be_chosen() {
        let scheme = |text: &str| layers(&[text]).config.appearance.color_scheme;
        assert_eq!(scheme(""), ColorScheme::Dark);
        assert_eq!(scheme("[appearance]\nfont = \"x\""), ColorScheme::Dark);
        for (name, chosen) in [
            ("system", ColorScheme::System),
            ("light", ColorScheme::Light),
            ("dark", ColorScheme::Dark),
        ] {
            let text = format!("[appearance]\ncolor_scheme = \"{name}\"");
            assert_eq!(scheme(&text), chosen);
        }
    }

    #[test]
    fn the_local_layer_wins_over_the_system_file_and_a_broken_one_adds_nothing() {
        let system = "[greeter]\nshow_logo = true\nshow_user_list = false\n";
        let local = "[greeter]\nshow_logo = false\n";
        let config = layers(&[system, local]).config;
        assert!(!config.greeter.show_logo);
        assert!(!config.greeter.show_user_list);
        // A broken middle layer is reported and contributes nothing.
        let loaded = layers(&[system, "[greeter\n"]);
        assert_eq!(loaded.errors.len(), 1);
        assert!(loaded.config.greeter.show_logo);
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
            color_scheme = "light"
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
        assert_eq!(config.appearance.color_scheme, ColorScheme::Light);
        assert_eq!(config.appearance.font, "IBM Plex Sans");
    }

    #[test]
    fn notification_settings_default_and_are_bounded() {
        let defaults = layers(&[]).config.notifications;
        assert_eq!(defaults.position, PopupPosition::TopRight);
        assert_eq!(
            (
                defaults.timeout_ms,
                defaults.max_visible,
                defaults.history_max
            ),
            (5000, 3, 50)
        );
        let loaded = layers(&["[notifications]\nposition = \"bottom-center\"\nhistory_max = 0"]);
        assert!(loaded.errors.is_empty() && loaded.warnings.is_empty());
        assert_eq!(
            loaded.config.notifications.position,
            PopupPosition::BottomCenter
        );
        for line in [
            "position = \"left\"",
            "timeout_ms = 1",
            "max_visible = 0",
            "max_visible = 11",
            "history_max = 501",
        ] {
            let loaded = layers(&[&format!("[notifications]\n{line}")]);
            assert_eq!(loaded.errors.len(), 1, "{line}");
        }
    }

    #[test]
    fn the_clipboard_settings_default_and_are_checked() {
        let defaults = layers(&[]).config.clipboard;
        assert!(defaults.enabled && defaults.persist && defaults.images);
        assert_eq!(
            (defaults.max_entries, defaults.max_image_bytes),
            (200, 20_971_520)
        );
        // A number that is not a step is the nearest step; retired keys are
        // ignored without a word.
        let loaded = layers(&[
            "[clipboard]\nenabled = false\nmax_entries = 5\nmax_image_bytes = 7000000\n\
             keep_alive = false\nmax_text_bytes = 10",
        ]);
        assert!(loaded.errors.is_empty() && loaded.warnings.is_empty());
        assert_eq!(loaded.config.clipboard.max_entries, 25);
        assert_eq!(loaded.config.clipboard.max_image_bytes, 5 << 20);
        for line in [
            "max_entries = 0",
            "max_entries = 1001",
            "max_image_bytes = 200000000",
            "images = 1",
        ] {
            let loaded = layers(&[&format!("[clipboard]\n{line}")]);
            assert_eq!(loaded.errors.len(), 1, "{line}");
        }
    }

    #[test]
    fn the_popup_and_terminal_keys_that_went_are_ignored() {
        let loaded = layers(&["[osd]\nenabled = false\ntimeout_ms = 5\n[terminal]\noutput = \"\""]);
        assert!(loaded.errors.is_empty(), "{:?}", loaded.errors);
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        assert!(!loaded.config.osd.enabled);
    }

    #[test]
    fn the_launcher_settings_are_checked() {
        let defaults = layers(&[]).config.launcher;
        assert_eq!(
            (defaults.terminal.as_str(), defaults.max_results),
            ("kitty", 50)
        );
        assert!(defaults.show_actions);
        for line in ["terminal = ' '", "max_results = 0", "max_results = 501"] {
            let loaded = layers(&[&format!("[launcher]\n{line}")]);
            assert_eq!(loaded.errors.len(), 1, "{line}");
        }
    }

    #[test]
    fn service_sections_default_and_merge() {
        let defaults = layers(&[]).config;
        assert_eq!((defaults.audio.step, defaults.audio.max), (5, 100));
        assert_eq!((defaults.brightness.step, defaults.brightness.min), (5, 1));
        assert!(defaults.osd.enabled);
        assert_eq!(crate::Osd::TIMEOUT.as_millis(), 1500);
        assert_eq!(defaults.bar.end, [Module::Tray, Module::Status]);
        let times = |t: crate::IdleTimes| {
            [
                t.dim_after,
                t.display_off_after,
                t.lock_after,
                t.sleep_after,
            ]
        };
        assert_eq!(times(defaults.idle.battery), [2, 5, 5, 15]);
        assert_eq!(times(defaults.idle.plugged_in), [5, 10, 10, 0]);
        assert_eq!(defaults.lock.fingerprint_max_attempts, 5);

        let loaded = layers(&[
            "[audio]\nmax = 150\n[osd]\nenabled = false",
            "[audio]\nstep = 2\n[brightness]\nmin = 0",
        ]);
        assert!(loaded.errors.is_empty() && loaded.warnings.is_empty());
        let config = loaded.config;
        assert_eq!((config.audio.step, config.audio.max), (2, 150));
        assert_eq!(config.brightness.min, 0);
        assert!(!config.osd.enabled);
    }

    #[test]
    fn service_values_are_checked() {
        for (text, key) in [
            ("[audio]\nstep = 0", "audio.step"),
            ("[audio]\nmax = 151", "audio.max"),
            ("[brightness]\nstep = 101", "brightness.step"),
            ("[brightness]\nmin = 101", "brightness.min"),
            ("[audio]\nstep = -1", "audio.step"),
            (
                "[idle.battery]\nlock_after = 1441",
                "idle.battery.lock_after",
            ),
        ] {
            let error = rejected(text);
            assert_eq!(error.key.as_deref(), Some(key), "{error}");
            assert_eq!(error.line, Some(2), "{error}");
        }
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
    fn retired_keys_load_without_a_warning() {
        let loaded = layers(&[
            "[niri.input.keyboard]\ntrack_layout = \"window\"\nmodel = \"pc104\"\nnumlock = true\nwobble = 1\n[gestures]\nenabled = false",
        ]);
        assert!(loaded.errors.is_empty(), "{:?}", loaded.errors);
        assert!(loaded.config.niri.input.keyboard.numlock);
        assert!(loaded.config.gestures.enabled);
        let keys: Vec<_> = loaded.warnings.iter().map(|w| w.key.as_str()).collect();
        assert!(loaded.config.niri.input.keyboard.model.is_empty());
        assert_eq!(keys, ["niri.input.keyboard.wobble"]);
    }

    #[test]
    fn an_old_default_is_our_default() {
        let loaded = layers(&[
            "[niri.input.touchpad]\ntap = \"default\"\ndrag_lock = \"default\"\n\
             accel_profile = \"default\"\nscroll_method = \"default\"\n\
             tap_button_map = \"default\"\nclick_method = \"default\"\n\
             [niri.input.mouse]\naccel_profile = \"default\"",
        ]);
        assert!(loaded.errors.is_empty(), "{:?}", loaded.errors);
        assert_eq!(loaded.config, Config::default());
    }

    #[test]
    fn retired_window_settings_load_without_a_word() {
        let loaded = layers(&[
            "[niri.layout]\nfollow_accent = false\nbackground_color = \"red\"\n\
             [niri.layout.focus_ring]\nactive_color = \"#fff\"\nwidth = 2\n\
             [niri.layout.border]\nurgent_color = \"#fff\"\n\
             [niri.layout.shadow]\nenabled = true\nsoftness = 3\noffset_x = 1\ncolor = \"#000\"\n\
             [niri.window]\nprefer_no_csd = false\nmaximize_keeps_border = false\n\
             [niri.input]\nworkspace_auto_back_and_forth = true",
        ]);
        assert!(loaded.errors.is_empty(), "{:?}", loaded.errors);
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        assert_eq!(loaded.config.niri.layout.focus_ring.width, 2);
        assert!(loaded.config.niri.layout.shadow.enabled);
    }

    #[test]
    fn a_rule_that_still_has_a_corner_radius_loads_without_it() {
        let loaded = layers(&[
            "[[niri.window_rules]]\nname = \"a\"\nopacity = 0.5\ncorner_radius = [1, 2, 3, 4]",
        ]);
        assert!(loaded.errors.is_empty(), "{:?}", loaded.errors);
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        let rule = &loaded.config.niri.window_rules[0];
        assert_eq!(rule.opacity, Some(0.5));
        assert!(!rule.to_table().contains_key("corner_radius"));
    }

    #[test]
    fn the_hot_corner_is_off_until_asked_for() {
        assert!(!Config::default().niri.misc.hot_corners);
    }

    #[test]
    fn spaces_are_never_negative() {
        let loaded =
            layers(&["[niri.layout]\ngaps = -4\n[niri.layout.struts]\nleft = -10\nright = 7"]);
        assert!(loaded.errors.is_empty(), "{:?}", loaded.errors);
        let layout = &loaded.config.niri.layout;
        assert_eq!(layout.gaps, 0);
        assert_eq!((layout.struts.left, layout.struts.right), (0, 7));
    }

    #[test]
    fn the_width_of_a_new_column_is_a_proportion_of_at_least_a_quarter() {
        let width = |text: &str| layers(&[text]).config.niri.layout.default_column_width;
        let of = |p| DefaultWidth::Width(PresetWidth::Proportion(p));
        assert_eq!(width("[niri.layout]\ndefault_column_width = 0.1"), of(0.25));
        assert_eq!(width("[niri.layout]\ndefault_column_width = 3"), of(1.0));
        assert_eq!(width("[niri.layout]\ndefault_column_width = 0.7"), of(0.7));
    }

    #[test]
    fn retired_keys_load_without_a_word() {
        let loaded = layers(&[
            "[session]\nlock_command = \"swaylock\"\n[idle]\nlock_after = 300\n\
             display_off_after = 600\nsuspend_after = 900\nlock_before_sleep = false\n\
             locked_display_off_after = 30\n[idle.battery]\nlock_after = 3",
        ]);
        assert!(loaded.errors.is_empty(), "{:?}", loaded.errors);
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        assert_eq!(loaded.config.idle.battery.lock_after, 3);
        // What is not retired is still told.
        let loaded = layers(&["[idle]\nnonsense = 1"]);
        assert_eq!(loaded.warnings.len(), 1);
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
            (
                "[bar.clock]\ntimezone = \"../shadow\"",
                "bar.clock.timezone",
            ),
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

    #[test]
    fn the_default_binds_survive_a_file_that_names_one() {
        let loaded = layers(&["[niri.binds.\"Mod+Alt+Y\"]\naction = \"spawn\"\nargs = [\"foot\"]"]);
        let binds = &loaded.config.niri.binds;
        assert_eq!(binds.len(), Config::default().niri.binds.len() + 1);
        assert_eq!(binds["Mod+Alt+Y"].args, [Arg::Text("foot".into())]);
    }

    #[test]
    fn disabling_keeps_the_rest_of_the_bind() {
        let loaded = layers(&["[niri.binds.\"Mod+T\"]\ndisabled = true"]);
        let bind = &loaded.config.niri.binds["Mod+T"];
        assert!(bind.disabled);
        assert_eq!(bind.action, "spawn");
    }

    #[test]
    fn naming_an_action_replaces_the_whole_bind() {
        let loaded = layers(&[
            "[niri.binds.\"Mod+T\"]\ndisabled = true",
            "[niri.binds.\"Mod+T\"]\naction = \"close-window\"",
            "[niri.binds.\"Mod+1\"]\naction = \"close-window\"",
        ]);
        for key in ["Mod+T", "Mod+1"] {
            let bind = &loaded.config.niri.binds[key];
            assert_eq!(
                bind,
                &Bind {
                    action: "close-window".into(),
                    ..Bind::default()
                }
            );
        }
    }

    #[test]
    fn keys_are_matched_however_they_are_spelled() {
        let loaded = layers(&[
            "[niri.binds.\"mod+t\"]\ndisabled = true",
            "[niri.binds.\"Shift+Mod+Alt+Down\"]\naction = \"quit\"",
        ]);
        let binds = &loaded.config.niri.binds;
        assert!(!binds.contains_key("Mod+T"));
        assert!(binds["mod+t"].disabled && binds["mod+t"].action == "spawn");
        assert!(!binds.contains_key("Mod+Shift+Alt+Down"));
        assert_eq!(binds["Shift+Mod+Alt+Down"].action, "quit");
        assert_eq!(binds.len(), Config::default().niri.binds.len());
    }

    #[test]
    fn outputs_merge_by_name_and_field() {
        let system = "[niri.outputs.\"Virtual-1\"]\nscale = 2\nposition = { x = 10, y = 0 }";
        let user = "[niri.outputs.\"Virtual-1\"]\nscale = 1.5\n[niri.outputs.DP-1]\noff = true\n\
                    [niri.input.keyboard]\noptions = \"caps:menu\"";
        let niri = layers(&[system, user]).config.niri;
        let output = &niri.outputs["Virtual-1"];
        assert_eq!(output.scale, Some(1.5));
        assert_eq!(output.position, Some(Point { x: 10, y: 0 }));
        assert!(niri.outputs["DP-1"].off);
        assert_eq!(niri.input.keyboard.options, "caps:menu");
        assert_eq!(niri.input.keyboard.layout, "");
    }

    #[test]
    fn widths_replace_across_kinds() {
        let loaded = layers(&[
            "[niri.layout]\ndefault_column_width = \"800px\"",
            "[niri.layout]\ndefault_column_width = \"auto\"\npreset_column_widths = [1, \"640px\"]",
        ]);
        assert!(loaded.errors.is_empty(), "{:?}", loaded.errors);
        // Pixels and "auto" are the usual half.
        assert_eq!(
            loaded.config.niri.layout.default_column_width,
            DefaultWidth::Width(PresetWidth::Proportion(0.5))
        );
        assert_eq!(
            loaded.config.niri.layout.preset_column_widths,
            [PresetWidth::Proportion(1.0), PresetWidth::Fixed(640)]
        );
    }

    #[test]
    fn bad_niri_values_name_key_and_line() {
        for (text, key) in [
            ("[niri.layout]\ngaps = \"wide\"", "niri.layout.gaps"),
            ("[niri.outputs.a]\nscale = 0", "niri.outputs.a.scale"),
            (
                "[niri.outputs.a]\ntransform = \"45\"",
                "niri.outputs.a.transform",
            ),
            (
                "[niri.outputs.a]\nvariable_refresh_rate = 1",
                "niri.outputs.a.variable_refresh_rate",
            ),
            (
                "[niri.binds.a]\naction = \"quit; }\"",
                "niri.binds.a.action",
            ),
            ("[niri.binds.a]\nargs = [1.5]", "niri.binds.a.args"),
            (
                "[niri.layout]\ndefault_column_width = 0",
                "niri.layout.default_column_width",
            ),
        ] {
            let error = rejected(text);
            assert_eq!(error.key.as_deref(), Some(key), "{error}");
            assert_eq!(error.line, Some(2), "{error}");
        }
        rejected("[niri.binds.\"Mod T\"]\naction = \"quit\"");
    }
}
