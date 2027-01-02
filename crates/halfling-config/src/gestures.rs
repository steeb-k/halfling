//! `[gestures]`: the touchpad swipes of a niri with the gesture patches
//! (`nix/niri`), and what a sideways swipe does in each application.
//!
//! The set is fixed: one finger count moves through columns and workspaces, the
//! other opens the overview (up and down) and belongs to the focused
//! application (left and right).

use std::fmt;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::niri::{Niri, canonical_key};
use crate::rules::{TextKind, TextMatch};

/// Travel accepted for a trigger, in the touchpad's unaccelerated units.
pub const DISTANCE_RANGE: std::ops::RangeInclusive<u32> = 20..=1000;
const DISTANCE: u32 = 100;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Gestures {
    /// Always on: the gesture settings are halfling's, not the user's. Not read
    /// from the file (`gestures.enabled` is a retired key), and kept for the
    /// code that still asks.
    #[serde(skip)]
    pub enabled: bool,
    pub layout: GestureLayout,
    pub swap_directions: bool,
    /// Travel before the first trigger, for entries without their own.
    #[serde(deserialize_with = "distance")]
    pub distance: u32,
    /// Marks at the bottom of the screen show how far an app's swipe has come.
    pub indicator: bool,
    /// Three fingers up or down change the volume on the lock screen. Every
    /// other swipe does nothing there, with or without this.
    pub lock_volume: bool,
    /// Travel between one volume step and the next there.
    #[serde(deserialize_with = "distance")]
    pub lock_repeat_distance: u32,
    /// In order: the first that matches the focused window decides.
    pub apps: Vec<GestureApp>,
}

impl Default for Gestures {
    fn default() -> Self {
        Self {
            enabled: true,
            layout: GestureLayout::ThreeWindow,
            swap_directions: false,
            distance: DISTANCE,
            indicator: true,
            lock_volume: true,
            lock_repeat_distance: DISTANCE,
            apps: presets(),
        }
    }
}

/// Which finger count does what.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GestureLayout {
    /// Three fingers move through columns and workspaces; four are for the
    /// overview and the application.
    #[default]
    ThreeWindow,
    /// The other way round.
    FourWindow,
}

impl GestureLayout {
    /// Fingers that move through columns and workspaces.
    pub fn window_fingers(self) -> u8 {
        match self {
            Self::ThreeWindow => 3,
            Self::FourWindow => 4,
        }
    }

    /// Fingers for the overview and the application.
    pub fn app_fingers(self) -> u8 {
        7 - self.window_fingers()
    }

    /// The value in the file.
    pub fn key(self) -> &'static str {
        match self {
            Self::ThreeWindow => "three-window",
            Self::FourWindow => "four-window",
        }
    }
}

/// How often a swipe triggers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Trigger {
    #[default]
    Once,
    /// Again for every [`GestureApp::repeat_distance`] of travel.
    Repeat,
}

/// What a swipe to one side does.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum SwipeAction {
    /// The application gets the swipe itself.
    #[default]
    Forward,
    Nothing,
    /// A key chord typed into the window, as [`parse_chord`] writes it.
    Keys(String),
}

impl SwipeAction {
    /// The text in the config file, which niri reads the same way.
    pub fn text(&self) -> &str {
        match self {
            Self::Forward => "forward",
            Self::Nothing => "none",
            Self::Keys(chord) => chord,
        }
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        match text {
            "forward" => Ok(Self::Forward),
            "none" => Ok(Self::Nothing),
            chord => parse_chord(chord).map(Self::Keys),
        }
    }

    pub fn describe(&self) -> &str {
        match self {
            Self::Forward => "the app's own",
            Self::Nothing => "nothing",
            Self::Keys(chord) => chord,
        }
    }
}

impl Serialize for SwipeAction {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.text())
    }
}

impl<'de> Deserialize<'de> for SwipeAction {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::parse(&String::deserialize(deserializer)?).map_err(D::Error::custom)
    }
}

/// A key chord such as `ctrl+shift+Tab`, with the modifiers spelled one way and
/// in one order. Whether the key's name is a real one only niri can say.
pub fn parse_chord(text: &str) -> Result<String, String> {
    let mut parts: Vec<&str> = text.split('+').map(str::trim).collect();
    let key = parts.pop().unwrap_or_default();
    if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(format!(
            "\"{text}\" is not a key chord, such as Ctrl+Page_Down (a plus sign is \"plus\")"
        ));
    }
    let is_modifier = ["ctrl", "control", "shift", "alt", "super", "win", "mod"]
        .iter()
        .any(|name| key.eq_ignore_ascii_case(name));
    if is_modifier {
        return Err(format!("\"{text}\" needs a key after the modifiers"));
    }
    let mut held = [false; 4];
    for part in parts {
        let at = match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => 0,
            "shift" => 1,
            "alt" => 2,
            "super" | "win" => 3,
            "mod" => return Err("Mod is niri's own key and cannot be sent to an app".into()),
            _ => return Err(format!("\"{part}\" is not Ctrl, Shift, Alt or Super")),
        };
        held[at] = true;
    }
    let mut chord = String::new();
    for (name, on) in ["Ctrl", "Shift", "Alt", "Super"].into_iter().zip(held) {
        if on {
            chord.push_str(name);
            chord.push('+');
        }
    }
    chord.push_str(key);
    Ok(chord)
}

/// The global bind of halfling's that a chord is, if it is one: the chord would
/// reach the app without running it, which is surely not what was meant.
pub fn bound_chord(niri: &Niri, chord: &str) -> Option<String> {
    // In a session, Mod is Super.
    let normal = |key: &str| {
        let key = canonical_key(key);
        let mut parts: Vec<&str> = key.split('+').collect();
        let name = parts.pop().unwrap_or_default();
        let mut parts: Vec<&str> = parts
            .into_iter()
            .map(|part| if part == "mod" { "super" } else { part })
            .collect();
        parts.sort_unstable();
        parts.dedup();
        parts.push(name);
        parts.join("+")
    };
    let wanted = normal(chord);
    niri.binds
        .iter()
        .find(|(key, bind)| !bind.disabled && normal(key) == wanted)
        .map(|(key, bind)| match &bind.title {
            Some(title) => format!("{key} is halfling's \"{title}\""),
            None => format!("{key} is halfling's ({})", bind.action),
        })
}

/// One `[[gestures.apps]]` entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GestureApp {
    pub name: String,
    pub enabled: bool,
    /// Without it, the entry is for every window.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_id: Option<TextMatch>,
    pub left: SwipeAction,
    pub right: SwipeAction,
    pub trigger: Trigger,
    /// Travel before the first trigger, if not the general one.
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "optional")]
    pub distance: Option<u32>,
    #[serde(deserialize_with = "distance")]
    pub repeat_distance: u32,
}

impl Default for GestureApp {
    fn default() -> Self {
        Self {
            name: String::new(),
            enabled: true,
            app_id: None,
            left: SwipeAction::Forward,
            right: SwipeAction::Forward,
            trigger: Trigger::Once,
            distance: None,
            repeat_distance: DISTANCE,
        }
    }
}

impl GestureApp {
    pub fn title(&self) -> String {
        match (&self.app_id, self.name.is_empty()) {
            (_, false) => self.name.clone(),
            (Some(app_id), true) => app_id.text.clone(),
            (None, true) => "Every App".into(),
        }
    }

    /// What it does, then what it matches, which can be long.
    pub fn describe(&self) -> String {
        let matches = match &self.app_id {
            Some(app_id) => format!("app id {} \"{}\"", app_id.kind.label(), app_id.text),
            None => "every window".into(),
        };
        let trigger = match self.trigger {
            Trigger::Once => "",
            Trigger::Repeat => ", repeating",
        };
        format!(
            "left: {}, right: {}{trigger}\n{matches}",
            self.left.describe(),
            self.right.describe()
        )
    }

    /// Why the expression is no good, if it is not.
    pub fn expression_error(&self) -> Option<String> {
        self.app_id.as_ref()?.regex().err()
    }
}

/// The entries halfling comes with. The app ids are those of nixpkgs' desktop
/// files and Firefox's `--name`; the keys move to the next and previous tab in
/// all of these. Fingers moving left (with natural scrolling) go to the next
/// tab, as they go to the next column.
pub fn presets() -> Vec<GestureApp> {
    let entry = |name: &str, pattern: &str| GestureApp {
        name: name.into(),
        app_id: Some(TextMatch::new(TextKind::Regex, pattern)),
        left: SwipeAction::Keys("Ctrl+Page_Down".into()),
        right: SwipeAction::Keys("Ctrl+Page_Up".into()),
        trigger: Trigger::Repeat,
        ..GestureApp::default()
    };
    vec![
        entry("Web Browsers", BROWSERS),
        entry("Files", "^org\\.gnome\\.Nautilus$"),
    ]
}

const BROWSERS: &str = "^(firefox|firefox-beta|firefox-devedition|firefox-esr|firefox-nightly\
|org\\.mozilla\\.firefox|librewolf|mullvad-browser|Mullvad Browser|tor-browser|Tor Browser\
|chromium|chromium-browser|org\\.chromium\\.Chromium|google-chrome(-beta|-unstable)?\
|com\\.google\\.Chrome|brave-browser|brave-origin|com\\.brave\\.Browser|vivaldi-stable\
|microsoft-edge|com\\.microsoft\\.Edge|org\\.gnome\\.Epiphany\
|io\\.github\\.steeb_k\\.Ephemera)$";

/// A name no entry in `apps` has.
pub fn unique_name(apps: &[GestureApp], base: &str) -> String {
    std::iter::once(base.to_owned())
        .chain((2..).map(|n| format!("{base} {n}")))
        .find(|name| apps.iter().all(|app| app.name != *name))
        .unwrap_or_else(|| base.to_owned())
}

fn checked<E: serde::de::Error>(value: u32) -> Result<u32, E> {
    if DISTANCE_RANGE.contains(&value) {
        Ok(value)
    } else {
        Err(E::custom(Out(value)))
    }
}

struct Out(u32);

impl fmt::Display for Out {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "distance {} is out of range ({} to {})",
            self.0,
            DISTANCE_RANGE.start(),
            DISTANCE_RANGE.end()
        )
    }
}

fn distance<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    checked(u32::deserialize(deserializer)?)
}

fn optional<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<u32>, D::Error> {
    distance(deserializer).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::change_gesture_apps;
    use crate::{Loaded, Paths, load_layers};

    fn layers(texts: &[&str]) -> Loaded {
        load_layers(texts.iter().enumerate().map(|(at, text)| {
            let path = std::path::PathBuf::from(format!("/{at}.toml"));
            (path, Ok((*text).to_owned()))
        }))
    }

    #[test]
    fn chords_are_spelled_one_way() {
        for (text, chord) in [
            ("ctrl+Tab", "Ctrl+Tab"),
            ("SHIFT + control + Tab", "Ctrl+Shift+Tab"),
            ("win+alt+plus", "Alt+Super+plus"),
            ("F5", "F5"),
        ] {
            assert_eq!(parse_chord(text).as_deref(), Ok(chord), "{text}");
        }
        for bad in [
            "",
            "Ctrl+",
            "Mod+T",
            "Ctrl",
            "Ctrl+Shift",
            "Hyper+T",
            "Ctrl+a b",
            "Ctrl+\"",
            "+",
        ] {
            assert!(parse_chord(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_chord_that_is_a_global_bind_is_known() {
        let niri = Niri::default();
        assert!(
            bound_chord(&niri, "Super+T")
                .unwrap()
                .starts_with("Mod+T is")
        );
        assert!(bound_chord(&niri, "Ctrl+Print").is_some());
        assert_eq!(bound_chord(&niri, "Ctrl+Page_Down"), None);
        assert_eq!(bound_chord(&niri, "Ctrl+T"), None);
    }

    #[test]
    fn the_presets_match_their_apps_and_no_others() {
        let apps = presets();
        let matched = |id: &str| {
            apps.iter()
                .find(|app| app.app_id.as_ref().unwrap().regex().unwrap().is_match(id))
                .map(|app| app.name.as_str())
        };
        for id in [
            "firefox",
            "firefox-esr",
            "librewolf",
            "chromium-browser",
            "google-chrome",
            "brave-browser",
            "vivaldi-stable",
            "org.gnome.Epiphany",
            "io.github.steeb_k.Ephemera",
        ] {
            assert_eq!(matched(id), Some("Web Browsers"), "{id}");
        }
        assert_eq!(matched("org.gnome.Nautilus"), Some("Files"));
        for id in ["foot", "firefoxpwa", "org.gnome.NautilusX", "xfirefox"] {
            assert_eq!(matched(id), None, "{id}");
        }
        for app in &apps {
            assert_eq!(app.left, SwipeAction::Keys("Ctrl+Page_Down".into()));
            assert_eq!(app.right, SwipeAction::Keys("Ctrl+Page_Up".into()));
            assert_eq!(app.trigger, Trigger::Repeat);
        }
    }

    #[test]
    fn the_section_is_read_and_a_list_replaces_the_presets() {
        let system = "[gestures]\nlayout = \"four-window\"\nswap_directions = true\n";
        let user = "[[gestures.apps]]\nname = \"foot\"\napp_id = { is = \"foot\" }\n\
                    left = \"ctrl+tab\"\nright = \"none\"\ndistance = 40\n";
        let loaded = layers(&[system, user]);
        assert!(loaded.errors.is_empty(), "{:?}", loaded.errors);
        let gestures = loaded.config.gestures;
        assert_eq!(gestures.layout, GestureLayout::FourWindow);
        assert_eq!(gestures.layout.window_fingers(), 4);
        assert_eq!(gestures.layout.app_fingers(), 3);
        assert!(gestures.swap_directions && gestures.enabled);
        assert_eq!(
            (gestures.lock_volume, gestures.lock_repeat_distance),
            (true, 100)
        );
        assert_eq!(gestures.apps.len(), 1);
        assert_eq!(gestures.apps[0].left, SwipeAction::Keys("Ctrl+tab".into()));
        assert_eq!(gestures.apps[0].right, SwipeAction::Nothing);
        assert_eq!(gestures.apps[0].distance, Some(40));

        for bad in [
            "[gestures]\ndistance = 5",
            "[[gestures.apps]]\nleft = \"Mod+T\"",
            "[[gestures.apps]]\nrepeat_distance = 5000",
        ] {
            assert!(!layers(&[bad]).errors.is_empty(), "{bad}");
        }
    }

    #[test]
    fn the_list_is_written_whole_and_can_be_emptied() {
        let dir = std::env::temp_dir().join(format!("halfling-gestures-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let paths = Paths {
            system: dir.join("system.toml"),
            user: Some(dir.join("config.toml")),
            style: None,
            niri: None,
            state: None,
        };
        std::fs::write(
            dir.join("config.toml"),
            "# mine\n[gestures]\ndistance = 90\n",
        )
        .unwrap();

        let old = presets();
        let mut new = old.clone();
        new[0].enabled = false;
        new.push(GestureApp {
            name: "a \"b\"\n".into(),
            app_id: Some(TextMatch::new(TextKind::Contains, "x\\y\"")),
            left: SwipeAction::Keys("Alt+Left".into()),
            ..GestureApp::default()
        });
        change_gesture_apps(&paths, &old, &new).unwrap();
        let loaded = crate::load(&paths);
        assert!(loaded.errors.is_empty(), "{:?}", loaded.errors);
        assert_eq!(loaded.config.gestures.apps, new);
        assert_eq!(loaded.config.gestures.distance, 90);
        let text = std::fs::read_to_string(dir.join("config.toml")).unwrap();
        assert!(text.starts_with("# mine\n"), "{text}");

        // Made from a list that is no longer the file's.
        assert!(change_gesture_apps(&paths, &old, &[]).is_err());
        change_gesture_apps(&paths, &new, &[]).unwrap();
        assert!(crate::load(&paths).config.gestures.apps.is_empty());
        change_gesture_apps(&paths, &[], &old).unwrap();
        assert_eq!(crate::load(&paths).config.gestures.apps, old);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn touchpad_settings_have_values_of_ours() {
        use crate::niri::ScrollMethod;
        let text = "[niri.input.touchpad]\ntap = false\ndrag = \"default\"\nleft_handed = true\n\
                    accel_speed = -0.5\nscroll_method = \"edge\"\n";
        let loaded = layers(&[text]);
        assert!(loaded.errors.is_empty(), "{:?}", loaded.errors);
        let touchpad = loaded.config.niri.input.touchpad;
        assert!(!touchpad.tap);
        assert!(touchpad.natural_scroll);
        // An old "default" is ours.
        assert!(touchpad.drag);
        assert!(touchpad.left_handed);
        assert_eq!(touchpad.accel_speed, -0.5);
        assert_eq!(touchpad.scroll_method, ScrollMethod::Edge);
        for bad in ["tap = \"yes\"", "accel_speed = 2", "scroll_factor = 0"] {
            let text = format!("[niri.input.touchpad]\n{bad}");
            assert!(!layers(&[&text]).errors.is_empty(), "{bad}");
        }
    }
}
