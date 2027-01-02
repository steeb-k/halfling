//! The `[niri]` section: the part of niri's config that halfling writes.
//!
//! Only what halfling needs is modeled; everything else belongs in the user's
//! `user.kdl`. Values that only niri can judge (colors, key names, modes,
//! action names that look plausible) are passed through and checked by
//! `niri validate` when the files are generated.

use std::collections::BTreeMap;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::rules::WindowRule;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Niri {
    /// `false`: halfling writes no niri files.
    pub manage: bool,
    pub input: Input,
    pub layout: Layout,
    pub window: Window,
    pub cursor: Cursor,
    pub misc: Misc,
    pub animations: Animations,
    pub overview: Overview,
    /// By connector name (`eDP-1`) or `"Make Model Serial"`.
    #[serde(deserialize_with = "outputs")]
    pub outputs: BTreeMap<String, Output>,
    /// By key combination, such as `Mod+T`.
    #[serde(deserialize_with = "binds")]
    pub binds: BTreeMap<String, Bind>,
    /// In order: a later rule wins over an earlier one.
    pub window_rules: Vec<WindowRule>,
    /// Blur behind the dropdown terminal, at this strength. Set from
    /// `[terminal]`, never read.
    #[serde(skip)]
    pub terminal_blur: Option<u32>,
    /// Typing in the overview searches applications. Set from `[launcher]`,
    /// never read.
    #[serde(skip)]
    pub overview_search: bool,
    /// The niri that reads the files takes what `window.maximize_keeps_border`
    /// asks for. Set by the generator, never read.
    #[serde(skip)]
    pub maximize_request: bool,
    /// And what `window.remember_size` asks for.
    #[serde(skip)]
    pub window_memory: bool,
}

impl Default for Niri {
    fn default() -> Self {
        Self {
            manage: true,
            input: Input::default(),
            layout: Layout::default(),
            window: Window::default(),
            cursor: Cursor::default(),
            misc: Misc::default(),
            animations: Animations::default(),
            overview: Overview::default(),
            outputs: BTreeMap::new(),
            binds: default_binds(),
            window_rules: Vec::new(),
            terminal_blur: None,
            overview_search: false,
            maximize_request: false,
            window_memory: false,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Input {
    pub keyboard: Keyboard,
    pub touchpad: Touchpad,
    pub mouse: Mouse,
    /// The window under the pointer takes the focus.
    pub focus_follows_mouse: bool,
    /// The pointer goes to the window that takes the focus.
    pub warp_mouse_to_focus: bool,
    /// Going to the workspace already shown goes back to the one before.
    pub workspace_auto_back_and_forth: bool,
    /// niri leaves the power button alone. Set from `[power]`, never read.
    #[serde(skip)]
    pub disable_power_key_handling: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Keyboard {
    /// XKB layout. Empty uses the computer's own layout (localectl), which is
    /// the default: it is used until the user adds layouts of their own.
    #[serde(deserialize_with = "text")]
    pub layout: String,
    #[serde(deserialize_with = "text")]
    pub variant: String,
    #[serde(deserialize_with = "text")]
    pub options: String,
    /// Num Lock is on when the session starts. Off: most laptops have no
    /// number pad.
    pub numlock: bool,
    /// XKB keyboard model. Empty is the computer's.
    #[serde(deserialize_with = "text")]
    pub model: String,
    /// Milliseconds a key is held before it repeats.
    #[serde(deserialize_with = "delay")]
    pub repeat_delay: u32,
    /// Repeats a second; 0 is none.
    #[serde(deserialize_with = "rate")]
    pub repeat_rate: u32,
}

/// How long a key is held before it repeats, unless the user says otherwise.
pub const REPEAT_DELAY: u32 = 600;
/// How many times a second a held key repeats, unless the user says otherwise.
pub const REPEAT_RATE: u32 = 25;

impl Default for Keyboard {
    fn default() -> Self {
        Self {
            layout: String::new(),
            variant: String::new(),
            options: String::new(),
            numlock: false,
            model: String::new(),
            repeat_delay: REPEAT_DELAY,
            repeat_rate: REPEAT_RATE,
        }
    }
}

/// niri's `input.touchpad`. Every setting has a value halfling chose, and
/// halfling writes all of them. A `"default"` in an old config file reads as
/// that value. A `touchpad` section in `user.kdl` replaces all of this.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Touchpad {
    /// Tap to click. On.
    #[serde(deserialize_with = "on_by_default")]
    pub tap: bool,
    /// On.
    #[serde(deserialize_with = "on_by_default")]
    pub natural_scroll: bool,
    /// Two fingers for a right click.
    pub click_method: ClickMethod,
    /// Disable while typing. On.
    #[serde(deserialize_with = "on_by_default")]
    pub dwt: bool,
    /// Disable while using the pointing stick. On.
    #[serde(deserialize_with = "on_by_default")]
    pub dwtp: bool,
    /// Tap and drag. On.
    #[serde(deserialize_with = "on_by_default")]
    pub drag: bool,
    /// Off.
    #[serde(deserialize_with = "off_by_default")]
    pub drag_lock: bool,
    /// -1 (slowest) to 1. 0.
    #[serde(deserialize_with = "speed")]
    pub accel_speed: f64,
    pub accel_profile: AccelProfile,
    pub scroll_method: ScrollMethod,
    /// Multiplies the distance scrolled. 1.
    #[serde(deserialize_with = "factor")]
    pub scroll_factor: f64,
    pub tap_button_map: TapButtonMap,
    /// Off.
    #[serde(deserialize_with = "off_by_default")]
    pub left_handed: bool,
    /// Off.
    #[serde(deserialize_with = "off_by_default")]
    pub disabled_on_external_mouse: bool,
    /// Both buttons at once are the middle one. Off.
    #[serde(deserialize_with = "off_by_default")]
    pub middle_emulation: bool,
}

impl Default for Touchpad {
    fn default() -> Self {
        Self {
            tap: true,
            natural_scroll: true,
            click_method: ClickMethod::Clickfinger,
            dwt: true,
            dwtp: true,
            drag: true,
            drag_lock: false,
            accel_speed: 0.0,
            accel_profile: AccelProfile::Adaptive,
            scroll_method: ScrollMethod::TwoFinger,
            scroll_factor: 1.0,
            tap_button_map: TapButtonMap::LeftRightMiddle,
            left_handed: false,
            disabled_on_external_mouse: false,
            middle_emulation: false,
        }
    }
}

/// A switch whose old `"default"` reads as on.
fn on_by_default<'de, D: Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    switch(deserializer, true)
}

/// A switch whose old `"default"` reads as off.
fn off_by_default<'de, D: Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    switch(deserializer, false)
}

fn switch<'de, D: Deserializer<'de>>(deserializer: D, default: bool) -> Result<bool, D::Error> {
    match toml::Value::deserialize(deserializer)? {
        toml::Value::Boolean(on) => Ok(on),
        toml::Value::String(s) if s == "default" => Ok(default),
        other => Err(D::Error::custom(format!(
            "invalid value {other}: use true or false"
        ))),
    }
}

/// On or off. `Default` is only for what has no value of ours yet (window
/// shadows); it reads as off.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Toggle {
    #[default]
    Default,
    On,
    Off,
}

impl<'de> Deserialize<'de> for Toggle {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match toml::Value::deserialize(deserializer)? {
            toml::Value::Boolean(true) => Ok(Self::On),
            toml::Value::Boolean(false) => Ok(Self::Off),
            toml::Value::String(s) if s == "default" => Ok(Self::Default),
            other => Err(D::Error::custom(format!(
                "invalid value {other}: use true, false or \"default\""
            ))),
        }
    }
}

impl Serialize for Toggle {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Default => serializer.serialize_str("default"),
            Self::On => serializer.serialize_bool(true),
            Self::Off => serializer.serialize_bool(false),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AccelProfile {
    #[default]
    #[serde(alias = "default")]
    Adaptive,
    Flat,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ScrollMethod {
    #[default]
    #[serde(alias = "default")]
    TwoFinger,
    Edge,
    NoScroll,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TapButtonMap {
    /// Two fingers right, three middle.
    #[default]
    #[serde(alias = "default")]
    LeftRightMiddle,
    LeftMiddleRight,
}

pub(crate) fn number_in<'de, D: Deserializer<'de>>(
    deserializer: D,
    what: &str,
    range: std::ops::RangeInclusive<f64>,
) -> Result<Option<f64>, D::Error> {
    let value = match toml::Value::deserialize(deserializer)? {
        toml::Value::Float(value) => value,
        toml::Value::Integer(value) => value as f64,
        other => {
            return Err(D::Error::custom(format!(
                "{what} must be a number, not {other}"
            )));
        }
    };
    if range.contains(&value) {
        Ok(Some(value))
    } else {
        Err(D::Error::custom(format!(
            "{what} {value} is out of range ({} to {})",
            range.start(),
            range.end()
        )))
    }
}

fn zoom<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<f64>, D::Error> {
    number_in(deserializer, "zoom", 0.05..=0.75)
}

fn slowdown<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<f64>, D::Error> {
    number_in(deserializer, "slowdown", 0.05..=20.0)
}

fn softness<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<f64>, D::Error> {
    number_in(deserializer, "softness", 0.0..=1024.0)
}

fn spread<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<f64>, D::Error> {
    number_in(deserializer, "spread", -1024.0..=1024.0)
}

fn offset<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<f64>, D::Error> {
    number_in(deserializer, "offset", -1024.0..=1024.0)
}

fn strut<'de, D: Deserializer<'de>>(deserializer: D) -> Result<i32, D::Error> {
    let value = i32::deserialize(deserializer)?;
    if !(-65535..=65535).contains(&value) {
        return Err(D::Error::custom(format!(
            "strut {value} is out of range (-65535 to 65535)"
        )));
    }
    Ok(value)
}

fn delay<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    in_range(deserializer, "repeat_delay", 100..=5000)
}

fn rate<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    in_range(deserializer, "repeat_rate", 0..=200)
}

fn hide_after<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    in_range(deserializer, "hide_after_inactive_ms", 0..=3_600_000)
}

fn speed<'de, D: Deserializer<'de>>(deserializer: D) -> Result<f64, D::Error> {
    number_in(deserializer, "accel_speed", -1.0..=1.0).map(|value| value.unwrap_or(0.0))
}

fn factor<'de, D: Deserializer<'de>>(deserializer: D) -> Result<f64, D::Error> {
    number_in(deserializer, "scroll_factor", 0.05..=10.0).map(|value| value.unwrap_or(1.0))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ClickMethod {
    ButtonAreas,
    /// Two fingers anywhere.
    #[serde(alias = "default")]
    Clickfinger,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Mouse {
    /// Off.
    pub natural_scroll: bool,
    /// -1 (slowest) to 1. 0.
    #[serde(deserialize_with = "speed")]
    pub accel_speed: f64,
    /// Adaptive.
    pub accel_profile: AccelProfile,
    pub left_handed: bool,
    /// Both buttons at once are the middle one.
    pub middle_emulation: bool,
    /// Multiplies the distance scrolled. 1.
    #[serde(deserialize_with = "factor")]
    pub scroll_factor: f64,
}

impl Default for Mouse {
    fn default() -> Self {
        Self {
            natural_scroll: false,
            accel_speed: 0.0,
            accel_profile: AccelProfile::Adaptive,
            left_handed: false,
            middle_emulation: false,
            scroll_factor: 1.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    #[serde(deserialize_with = "gaps")]
    pub gaps: u32,
    pub center_focused_column: CenterFocusedColumn,
    pub default_column_width: DefaultWidth,
    pub preset_column_widths: Vec<PresetWidth>,
    #[serde(deserialize_with = "text")]
    pub background_color: String,
    pub focus_ring: Ring,
    pub border: Border,
    pub shadow: Shadow,
    /// Empty is niri's own list.
    pub preset_window_heights: Vec<PresetWidth>,
    pub always_center_single_column: bool,
    pub empty_workspace_above_first: bool,
    pub default_column_display: ColumnDisplay,
    pub struts: Struts,
    /// The ring's and border's focused color is the accent. Unset: as long as
    /// neither has a color of its own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub follow_accent: Option<bool>,
}

/// How a new column shows its windows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ColumnDisplay {
    /// Windows one above the other.
    #[default]
    #[serde(alias = "default")]
    Normal,
    Tabbed,
}

/// Space kept free at the screen's edges, in logical pixels. Negative takes
/// gaps away there.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Struts {
    #[serde(deserialize_with = "strut")]
    pub left: i32,
    #[serde(deserialize_with = "strut")]
    pub right: i32,
    #[serde(deserialize_with = "strut")]
    pub top: i32,
    #[serde(deserialize_with = "strut")]
    pub bottom: i32,
}

/// niri's window shadows. What is not said is niri's.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shadow {
    pub enabled: Toggle,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "softness")]
    pub softness: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "spread")]
    pub spread: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "offset")]
    pub offset_x: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "offset")]
    pub offset_y: Option<f64>,
    /// Empty is niri's.
    #[serde(deserialize_with = "text")]
    pub color: String,
    pub draw_behind_window: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Animations {
    /// `false` turns every animation off.
    pub enabled: bool,
    /// Above 1 is slower, below faster.
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "slowdown")]
    pub slowdown: Option<f64>,
}

impl Default for Animations {
    fn default() -> Self {
        Self {
            enabled: true,
            slowdown: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Overview {
    /// How large workspaces are in the overview.
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "zoom")]
    pub zoom: Option<f64>,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            gaps: 4,
            center_focused_column: CenterFocusedColumn::Never,
            default_column_width: DefaultWidth::Width(PresetWidth::Proportion(0.5)),
            preset_column_widths: [0.33333, 0.5, 0.66667]
                .map(PresetWidth::Proportion)
                .to_vec(),
            background_color: "#1b1a22".into(),
            focus_ring: Ring {
                enabled: true,
                width: 3,
                active_color: ACTIVE_COLOR.into(),
                inactive_color: INACTIVE_COLOR.into(),
                urgent_color: URGENT_COLOR.into(),
            },
            border: Border::default(),
            shadow: Shadow::default(),
            preset_window_heights: Vec::new(),
            always_center_single_column: false,
            empty_workspace_above_first: false,
            default_column_display: ColumnDisplay::Normal,
            struts: Struts::default(),
            follow_accent: None,
        }
    }
}

/// halfling's amber, and Adwaita's gray and red.
const ACTIVE_COLOR: &str = "#f5a524";
const INACTIVE_COLOR: &str = "#77767b";
const URGENT_COLOR: &str = "#e01b24";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CenterFocusedColumn {
    Never,
    Always,
    OnOverflow,
}

/// A column width: a proportion of the screen, written as a number (`0.5`), or
/// logical pixels, written as `"800px"`. Both are plain values, so a higher
/// layer replaces a lower one whatever their kinds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PresetWidth {
    Proportion(f64),
    Fixed(u32),
}

/// [`PresetWidth`], or `"auto"` to let each window choose its width.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DefaultWidth {
    Auto,
    Width(PresetWidth),
}

const WIDTH_HELP: &str = "a proportion such as 0.5, or pixels such as \"800px\"";

fn parse_width(value: &toml::Value) -> Option<PresetWidth> {
    let proportion =
        |p: f64| (p > 0.0 && p <= 10.0 && p.is_finite()).then_some(PresetWidth::Proportion(p));
    match value {
        toml::Value::Float(p) => proportion(*p),
        toml::Value::Integer(p) => proportion(*p as f64),
        toml::Value::String(s) => s
            .strip_suffix("px")?
            .parse()
            .ok()
            .filter(|px| (1..=65535).contains(px))
            .map(PresetWidth::Fixed),
        _ => None,
    }
}

impl<'de> Deserialize<'de> for PresetWidth {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = toml::Value::deserialize(deserializer)?;
        parse_width(&value).ok_or_else(|| {
            D::Error::custom(format!("invalid column width {value}: use {WIDTH_HELP}"))
        })
    }
}

impl<'de> Deserialize<'de> for DefaultWidth {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = toml::Value::deserialize(deserializer)?;
        if value.as_str() == Some("auto") {
            return Ok(Self::Auto);
        }
        parse_width(&value).map(Self::Width).ok_or_else(|| {
            D::Error::custom(format!(
                "invalid column width {value}: use {WIDTH_HELP}, or \"auto\""
            ))
        })
    }
}

impl Serialize for PresetWidth {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Proportion(p) => serializer.serialize_f64(*p),
            Self::Fixed(px) => serializer.serialize_str(&format!("{px}px")),
        }
    }
}

impl Serialize for DefaultWidth {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Auto => serializer.serialize_str("auto"),
            Self::Width(width) => width.serialize(serializer),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ring {
    pub enabled: bool,
    #[serde(deserialize_with = "line_width")]
    pub width: u32,
    #[serde(deserialize_with = "text")]
    pub active_color: String,
    #[serde(deserialize_with = "text")]
    pub inactive_color: String,
    #[serde(deserialize_with = "text")]
    pub urgent_color: String,
}

/// The focus ring's defaults; used when a file gives only some of its fields.
impl Default for Ring {
    fn default() -> Self {
        Layout::default().focus_ring
    }
}

/// Like [`Ring`], but off unless enabled.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Border {
    pub enabled: bool,
    #[serde(deserialize_with = "line_width")]
    pub width: u32,
    #[serde(deserialize_with = "text")]
    pub active_color: String,
    #[serde(deserialize_with = "text")]
    pub inactive_color: String,
    #[serde(deserialize_with = "text")]
    pub urgent_color: String,
}

impl Default for Border {
    fn default() -> Self {
        Self {
            enabled: false,
            width: 3,
            active_color: ACTIVE_COLOR.into(),
            inactive_color: INACTIVE_COLOR.into(),
            urgent_color: URGENT_COLOR.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Window {
    /// Logical pixels; 0 leaves corners alone.
    #[serde(deserialize_with = "line_width")]
    pub corner_radius: u32,
    pub prefer_no_csd: bool,
    /// A window that asks to be maximized (a double click on its title bar,
    /// its maximize button) fills its column as `maximize-column` does, keeping
    /// gaps and border. Off, it fills the screen edge to edge.
    pub maximize_keeps_border: bool,
    /// An application's window opens at the size, and floating at the position,
    /// that it was last given by hand. A window rule goes before it.
    pub remember_size: bool,
}

impl Default for Window {
    fn default() -> Self {
        Self {
            corner_radius: 12,
            prefer_no_csd: true,
            maximize_keeps_border: true,
            remember_size: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Cursor {
    #[serde(deserialize_with = "text")]
    pub theme: String,
    #[serde(deserialize_with = "cursor_size")]
    pub size: u32,
    pub hide_when_typing: bool,
    /// The pointer hides after this long without moving; 0 never hides it.
    #[serde(deserialize_with = "hide_after")]
    pub hide_after_inactive_ms: u32,
}

impl Default for Cursor {
    fn default() -> Self {
        Self {
            theme: "Adwaita".into(),
            size: 24,
            hide_when_typing: false,
            hide_after_inactive_ms: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Misc {
    pub hotkey_overlay_at_startup: bool,
    /// The top left corner opens niri's overview.
    pub hot_corners: bool,
}

impl Default for Misc {
    fn default() -> Self {
        Self {
            hotkey_overlay_at_startup: false,
            hot_corners: true,
        }
    }
}

/// One monitor. What is absent is left to niri.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Output {
    pub off: bool,
    #[serde(deserialize_with = "scale", skip_serializing_if = "Option::is_none")]
    pub scale: Option<f64>,
    /// `"1920x1200"` or `"1920x1200@60.000"`.
    #[serde(
        deserialize_with = "optional_text",
        skip_serializing_if = "Option::is_none"
    )]
    pub mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position: Option<Point>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transform: Option<Transform>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variable_refresh_rate: Option<Vrr>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Transform {
    #[serde(rename = "normal")]
    Normal,
    #[serde(rename = "90")]
    Rotate90,
    #[serde(rename = "180")]
    Rotate180,
    #[serde(rename = "270")]
    Rotate270,
    #[serde(rename = "flipped")]
    Flipped,
    #[serde(rename = "flipped-90")]
    Flipped90,
    #[serde(rename = "flipped-180")]
    Flipped180,
    #[serde(rename = "flipped-270")]
    Flipped270,
}

impl Transform {
    /// niri's spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Rotate90 => "90",
            Self::Rotate180 => "180",
            Self::Rotate270 => "270",
            Self::Flipped => "flipped",
            Self::Flipped90 => "flipped-90",
            Self::Flipped180 => "flipped-180",
            Self::Flipped270 => "flipped-270",
        }
    }
}

/// `true`, `false` or `"on-demand"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Vrr {
    Off,
    On,
    OnDemand,
}

impl<'de> Deserialize<'de> for Vrr {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match toml::Value::deserialize(deserializer)? {
            toml::Value::Boolean(false) => Ok(Self::Off),
            toml::Value::Boolean(true) => Ok(Self::On),
            toml::Value::String(s) if s == "on-demand" => Ok(Self::OnDemand),
            other => Err(D::Error::custom(format!(
                "invalid variable_refresh_rate {other}: use true, false or \"on-demand\""
            ))),
        }
    }
}

impl Serialize for Vrr {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Off => serializer.serialize_bool(false),
            Self::On => serializer.serialize_bool(true),
            Self::OnDemand => serializer.serialize_str("on-demand"),
        }
    }
}

/// One key binding. Actions are not modeled: `action` and `args` become the
/// node inside the bind.
///
/// A layer that names an `action` replaces a lower layer's bind for that key;
/// one that does not (say only `disabled = true`) changes the fields it gives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Bind {
    #[serde(deserialize_with = "action", skip_serializing_if = "String::is_empty")]
    pub action: String,
    #[serde(deserialize_with = "args", skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<Arg>,
    /// Shown in niri's hotkey overlay.
    #[serde(
        deserialize_with = "optional_text",
        skip_serializing_if = "Option::is_none"
    )]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "is_true")]
    pub repeat: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cooldown_ms: Option<u32>,
    #[serde(skip_serializing_if = "is_false")]
    pub allow_when_locked: bool,
    #[serde(skip_serializing_if = "is_true")]
    pub allow_inhibiting: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub disabled: bool,
}

impl Default for Bind {
    fn default() -> Self {
        Self {
            action: String::new(),
            args: Vec::new(),
            title: None,
            repeat: true,
            cooldown_ms: None,
            allow_when_locked: false,
            allow_inhibiting: true,
            disabled: false,
        }
    }
}

/// An argument of a niri action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum Arg {
    Bool(bool),
    Int(i64),
    Text(String),
}

/// A spelling-independent form of a key combination, so that `mod+t` in one
/// layer overrides `Mod+T` in another instead of clashing with it in niri.
pub(crate) fn canonical_key(key: &str) -> String {
    let lower = key.to_ascii_lowercase();
    let mut parts: Vec<&str> = lower.split('+').collect();
    let name = parts.pop().unwrap_or_default();
    let mut modifiers: Vec<&str> = parts
        .into_iter()
        .map(|part| match part {
            "control" => "ctrl",
            "win" => "super",
            other => other,
        })
        .collect();
    modifiers.sort_unstable();
    modifiers.push(name);
    modifiers.join("+")
}

fn is_true(value: &bool) -> bool {
    *value
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn check_text<E: serde::de::Error>(text: &str) -> Result<(), E> {
    if text.contains('\0') {
        return Err(E::custom("text must not contain a NUL character"));
    }
    Ok(())
}

fn text<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let value = String::deserialize(deserializer)?;
    check_text(&value)?;
    Ok(value)
}

fn optional_text<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    text(deserializer).map(Some)
}

fn in_range<'de, D: Deserializer<'de>>(
    deserializer: D,
    what: &str,
    range: std::ops::RangeInclusive<u32>,
) -> Result<u32, D::Error> {
    let value = u32::deserialize(deserializer)?;
    if !range.contains(&value) {
        return Err(D::Error::custom(format!(
            "{what} {value} is out of range ({} to {})",
            range.start(),
            range.end()
        )));
    }
    Ok(value)
}

fn gaps<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    in_range(deserializer, "gaps", 0..=65535)
}

fn line_width<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    in_range(deserializer, "width", 0..=1000)
}

fn cursor_size<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    in_range(deserializer, "cursor size", 1..=255)
}

fn scale<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<f64>, D::Error> {
    let scale = f64::deserialize(deserializer)?;
    if !(0.1..=10.0).contains(&scale) {
        return Err(D::Error::custom(format!(
            "scale {scale} is out of range (0.1 to 10)"
        )));
    }
    Ok(Some(scale))
}

fn action<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let action = String::deserialize(deserializer)?;
    // It is written bare into the file; niri decides whether it exists.
    if action.is_empty()
        || !action
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        || !action.starts_with(|c: char| c.is_ascii_lowercase())
    {
        return Err(D::Error::custom(format!("invalid action name {action:?}")));
    }
    Ok(action)
}

fn args<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<Arg>, D::Error> {
    Vec::<toml::Value>::deserialize(deserializer)?
        .into_iter()
        .map(|value| match value {
            toml::Value::Boolean(b) => Ok(Arg::Bool(b)),
            toml::Value::Integer(i) => Ok(Arg::Int(i)),
            toml::Value::String(s) => {
                check_text(&s)?;
                Ok(Arg::Text(s))
            }
            other => Err(D::Error::custom(format!(
                "invalid argument {other}: use a string, whole number or boolean"
            ))),
        })
        .collect()
}

fn outputs<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<String, Output>, D::Error> {
    let outputs = BTreeMap::<String, Output>::deserialize(deserializer)?;
    for name in outputs.keys() {
        if name.is_empty() || name.chars().any(char::is_control) {
            return Err(D::Error::custom(format!("invalid output name {name:?}")));
        }
    }
    Ok(outputs)
}

fn binds<'de, D: Deserializer<'de>>(deserializer: D) -> Result<BTreeMap<String, Bind>, D::Error> {
    let binds = BTreeMap::<String, Bind>::deserialize(deserializer)?;
    for key in binds.keys() {
        if key.is_empty() || key.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Err(D::Error::custom(format!("invalid key combination {key:?}")));
        }
    }
    Ok(binds)
}

/// The built-in bind set.
fn default_binds() -> BTreeMap<String, Bind> {
    let mut binds = BTreeMap::new();
    let mut add = |key: &str, action: &str, args: &[Arg], change: fn(&mut Bind)| {
        let mut bind = Bind {
            action: action.into(),
            args: args.to_vec(),
            ..Bind::default()
        };
        change(&mut bind);
        binds.insert(key.to_owned(), bind);
    };
    let plain: fn(&mut Bind) = |_| {};
    let cooldown: fn(&mut Bind) = |bind| bind.cooldown_ms = Some(150);
    let once: fn(&mut Bind) = |bind| bind.repeat = false;
    let locked: fn(&mut Bind) = |bind| bind.allow_when_locked = true;
    let strings = |words: &[&str]| -> Vec<Arg> {
        words.iter().map(|word| Arg::Text((*word).into())).collect()
    };

    let spawn = |line: &str| strings(&line.split(' ').collect::<Vec<_>>());
    add(
        "Mod+Space",
        "spawn",
        &spawn("halflingctl launcher toggle"),
        |bind| {
            bind.title = Some("Application Launcher".into());
            // Held down, it would open and close by turns.
            bind.repeat = false;
        },
    );
    add("Mod+Ctrl+L", "spawn", &spawn("halflingctl lock"), |bind| {
        bind.title = Some("Lock Screen".into());
    });
    add(
        "Mod+S",
        "spawn",
        &spawn("halflingctl quick-settings toggle"),
        |bind| {
            bind.title = Some("Quick Settings".into());
        },
    );
    add(
        "Mod+X",
        "spawn",
        &spawn("halflingctl quick-settings show --page power"),
        |bind| {
            bind.title = Some("Power Menu".into());
        },
    );
    add(
        "Mod+N",
        "spawn",
        &spawn("halflingctl notifications toggle"),
        |bind| {
            bind.title = Some("Notifications".into());
        },
    );
    add(
        "Mod+V",
        "spawn",
        &spawn("halflingctl clipboard toggle"),
        |bind| {
            bind.title = Some("Clipboard History".into());
            bind.repeat = false;
        },
    );
    add("Mod+E", "spawn", &spawn("nautilus"), |bind| {
        bind.title = Some("Files".into());
    });
    add("Mod+T", "spawn", &spawn("kitty"), |bind| {
        bind.title = Some("Open Terminal".into());
    });
    // Without Ctrl, they are niri's own for the windows of one app.
    add(
        "Mod+Ctrl+grave",
        "spawn",
        &spawn("halflingctl terminal toggle"),
        |bind| {
            bind.title = Some("Dropdown Terminal".into());
            // Held down, it would open and close by turns.
            bind.repeat = false;
        },
    );
    add(
        "Mod+Ctrl+Shift+grave",
        "spawn",
        &spawn("halflingctl terminal new-tab"),
        |bind| {
            bind.title = Some("New Dropdown Terminal Tab".into());
            bind.repeat = false;
        },
    );
    add("Mod+B", "spawn", &spawn("halflingctl bar toggle"), |bind| {
        bind.title = Some("Toggle Bar".into());
    });

    for (key, command) in [
        ("XF86AudioRaiseVolume", "halflingctl volume up"),
        ("XF86AudioLowerVolume", "halflingctl volume down"),
        ("XF86AudioMute", "halflingctl volume mute"),
        ("XF86AudioMicMute", "halflingctl mic mute"),
        ("XF86MonBrightnessUp", "halflingctl brightness up"),
        ("XF86MonBrightnessDown", "halflingctl brightness down"),
    ] {
        add(key, "spawn", &spawn(command), locked);
    }

    // Screenshots, in place of niri's own binds, so that each ends in
    // halfling's notification. `XF86Launch1` is some laptops' screenshot key.
    for key in ["Print", "XF86Launch1"] {
        for (modifier, command) in [
            ("", "halflingctl capture"),
            ("Ctrl+", "halflingctl capture screen"),
            ("Alt+", "halflingctl capture window"),
            ("Shift+", "halflingctl capture region"),
        ] {
            add(&format!("{modifier}{key}"), "spawn", &spawn(command), once);
        }
    }

    add(
        "Mod+Shift+R",
        "spawn",
        &spawn("halflingctl capture record toggle"),
        |bind| {
            bind.title = Some("Start or Stop Screen Recording".into());
            bind.repeat = false;
        },
    );

    add(
        "Mod+Shift+W",
        "spawn",
        &spawn("halflingctl rules new"),
        |bind| {
            bind.title = Some("New Window Rule".into());
            bind.repeat = false;
        },
    );

    add(
        "Mod+Y",
        "spawn",
        &spawn("halflingctl wallpaper browse"),
        |bind| {
            bind.title = Some("Wallpapers".into());
            bind.repeat = false;
        },
    );
    // Raises the window if there is one already.
    add(
        "Mod+Comma",
        "spawn",
        &spawn("halflingctl settings"),
        |bind| {
            bind.title = Some("Settings".into());
            bind.repeat = false;
        },
    );
    // As well as Print, which not every keyboard has.
    add(
        "Mod+Shift+X",
        "spawn",
        &spawn("halflingctl capture"),
        |bind| {
            bind.title = Some("Screen Capture".into());
            bind.repeat = false;
        },
    );

    for n in 1..=9 {
        add(
            &format!("Mod+{n}"),
            "focus-workspace",
            &[Arg::Int(n)],
            plain,
        );
        add(
            &format!("Mod+Shift+{n}"),
            "move-column-to-workspace",
            &[Arg::Int(n)],
            plain,
        );
    }

    for (key, action) in [
        ("Mod+Ctrl+Down", "move-column-to-workspace-down"),
        ("Mod+Ctrl+I", "move-column-to-workspace-up"),
        ("Mod+Ctrl+U", "move-column-to-workspace-down"),
        ("Mod+Ctrl+Up", "move-column-to-workspace-up"),
        ("Mod+I", "focus-workspace-up"),
        ("Mod+Page_Down", "focus-workspace-down"),
        ("Mod+Page_Up", "focus-workspace-up"),
        ("Mod+Shift+I", "move-workspace-up"),
        ("Mod+Shift+Page_Down", "move-workspace-down"),
        ("Mod+Shift+Page_Up", "move-workspace-up"),
        ("Mod+Shift+U", "move-workspace-down"),
        ("Mod+U", "focus-workspace-down"),
        ("Mod+BracketLeft", "consume-or-expel-window-left"),
        ("Mod+BracketRight", "consume-or-expel-window-right"),
        ("Mod+C", "center-column"),
        ("Mod+Ctrl+C", "center-visible-columns"),
        ("Mod+Ctrl+End", "move-column-to-last"),
        ("Mod+Ctrl+F", "expand-column-to-available-width"),
        ("Mod+Ctrl+Home", "move-column-to-first"),
        ("Mod+Ctrl+R", "reset-window-height"),
        ("Mod+Ctrl+Shift+WheelScrollDown", "move-column-right"),
        ("Mod+Ctrl+Shift+WheelScrollUp", "move-column-left"),
        ("Mod+Ctrl+WheelScrollLeft", "move-column-left"),
        ("Mod+Ctrl+WheelScrollRight", "move-column-right"),
        ("Mod+Down", "focus-window-down"),
        ("Mod+End", "focus-column-last"),
        ("Mod+F", "maximize-column"),
        ("Mod+H", "focus-column-left"),
        ("Mod+Home", "focus-column-first"),
        ("Mod+J", "focus-window-down"),
        ("Mod+K", "focus-window-up"),
        ("Mod+L", "focus-column-right"),
        ("Mod+Left", "focus-column-left"),
        ("Mod+Period", "expel-window-from-column"),
        ("Mod+R", "switch-preset-column-width"),
        ("Mod+Right", "focus-column-right"),
        ("Mod+Shift+Alt+Down", "move-column-to-monitor-down"),
        ("Mod+Shift+Alt+H", "move-column-to-monitor-left"),
        ("Mod+Shift+Alt+J", "move-column-to-monitor-down"),
        ("Mod+Shift+Alt+K", "move-column-to-monitor-up"),
        ("Mod+Shift+Alt+L", "move-column-to-monitor-right"),
        ("Mod+Shift+Alt+Left", "move-column-to-monitor-left"),
        ("Mod+Shift+Alt+Right", "move-column-to-monitor-right"),
        ("Mod+Shift+Alt+Up", "move-column-to-monitor-up"),
        ("Mod+Shift+Down", "move-window-down"),
        ("Mod+Shift+F", "fullscreen-window"),
        ("Mod+Shift+H", "move-column-left"),
        ("Mod+Shift+J", "move-window-down"),
        ("Mod+Shift+K", "move-window-up"),
        ("Mod+Shift+L", "move-column-right"),
        ("Mod+Shift+Left", "move-column-left"),
        ("Mod+Alt+H", "focus-monitor-left"),
        ("Mod+Alt+J", "focus-monitor-down"),
        ("Mod+Alt+K", "focus-monitor-up"),
        ("Mod+Alt+L", "focus-monitor-right"),
        ("Mod+Alt+Left", "focus-monitor-left"),
        ("Mod+Alt+Right", "focus-monitor-right"),
        ("Mod+Alt+R", "switch-preset-window-height"),
        ("Mod+Shift+Right", "move-column-right"),
        ("Mod+Shift+T", "toggle-window-floating"),
        ("Mod+Shift+Up", "move-window-up"),
        ("Mod+Shift+V", "switch-focus-between-floating-and-tiling"),
        ("Mod+Shift+WheelScrollDown", "focus-column-right"),
        ("Mod+Shift+WheelScrollUp", "focus-column-left"),
        ("Mod+Up", "focus-window-up"),
        ("Mod+W", "toggle-column-tabbed-display"),
        ("Mod+WheelScrollLeft", "focus-column-left"),
        ("Mod+WheelScrollRight", "focus-column-right"),
        ("Mod+Shift+P", "power-off-monitors"),
        ("Mod+Shift+E", "quit"),
        ("Mod+Shift+Slash", "show-hotkey-overlay"),
    ] {
        add(key, action, &[], plain);
    }

    for (key, action) in [
        ("Mod+Ctrl+WheelScrollDown", "move-column-to-workspace-down"),
        ("Mod+Ctrl+WheelScrollUp", "move-column-to-workspace-up"),
        ("Mod+WheelScrollDown", "focus-workspace-down"),
        ("Mod+WheelScrollUp", "focus-workspace-up"),
    ] {
        add(key, action, &[], cooldown);
    }

    for (key, action, amount) in [
        ("Mod+Equal", "set-column-width", "+10%"),
        ("Mod+Minus", "set-column-width", "-10%"),
        ("Mod+Shift+Equal", "set-window-height", "+10%"),
        ("Mod+Shift+Minus", "set-window-height", "-10%"),
    ] {
        add(key, action, &strings(&[amount]), plain);
    }

    for (key, action) in [
        ("Mod+Q", "close-window"),
        ("Mod+D", "toggle-overview"),
        ("Mod+Tab", "toggle-overview"),
    ] {
        add(key, action, &[], once);
    }
    add(
        "Mod+Escape",
        "toggle-keyboard-shortcuts-inhibit",
        &[],
        |b| {
            b.allow_inhibiting = false;
        },
    );

    binds
}

#[cfg(test)]
mod bind_tests {
    use super::*;

    #[test]
    fn halflings_own_keys_run_what_they_say() {
        let binds = Niri::default().binds;
        for (key, command, title) in [
            ("Mod+Shift+W", "halflingctl rules new", "New Window Rule"),
            ("Mod+Y", "halflingctl wallpaper browse", "Wallpapers"),
            ("Mod+Comma", "halflingctl settings", "Settings"),
            ("Mod+Shift+X", "halflingctl capture", "Screen Capture"),
        ] {
            let words: Vec<_> = command
                .split(' ')
                .map(|word| Arg::Text(word.into()))
                .collect();
            assert_eq!(binds[key].args, words, "{key}");
            assert_eq!(binds[key].title.as_deref(), Some(title), "{key}");
            assert!(!binds[key].repeat, "{key}");
        }
        assert!(!binds.contains_key("Mod+Ctrl+W"));
    }

    #[test]
    fn the_lock_and_monitor_keys_are_the_owners() {
        let binds = Niri::default().binds;
        assert_eq!(binds["Mod+Ctrl+L"].title.as_deref(), Some("Lock Screen"));
        for (key, action) in [
            ("Mod+Alt+H", "focus-monitor-left"),
            ("Mod+Alt+J", "focus-monitor-down"),
            ("Mod+Alt+K", "focus-monitor-up"),
            ("Mod+Alt+L", "focus-monitor-right"),
            ("Mod+Alt+Left", "focus-monitor-left"),
            ("Mod+Alt+Right", "focus-monitor-right"),
            ("Mod+Ctrl+Up", "move-column-to-workspace-up"),
            ("Mod+Ctrl+Down", "move-column-to-workspace-down"),
            ("Mod+Shift+Alt+L", "move-column-to-monitor-right"),
            ("Mod+Alt+R", "switch-preset-window-height"),
        ] {
            assert_eq!(binds[key].action, action, "{key}");
        }
        for free in [
            "Mod+Ctrl+H",
            "Mod+Ctrl+J",
            "Mod+Ctrl+K",
            "Mod+Ctrl+Left",
            "Mod+Ctrl+Right",
        ] {
            assert!(!binds.contains_key(free), "{free}");
        }
    }

    /// Alt is the modifier for everything about one monitor or another.
    #[test]
    fn monitor_binds_use_alt_and_never_ctrl() {
        let mut found = 0;
        for (key, bind) in Niri::default().binds {
            // All of them at once is no choice between monitors.
            if !bind.action.contains("monitor") || bind.action == "power-off-monitors" {
                continue;
            }
            let held: Vec<_> = key.split('+').collect();
            assert!(held.contains(&"Alt"), "{key}: {}", bind.action);
            assert!(!held.contains(&"Ctrl"), "{key}: {}", bind.action);
            found += 1;
        }
        // Six to focus and eight to move a column.
        assert_eq!(found, 14);
    }

    /// Keys without Mod belong to the programs (Ctrl+Shift+R reloads a page).
    #[test]
    fn only_special_keys_are_bound_without_mod() {
        for key in Niri::default().binds.keys() {
            let last = key.rsplit('+').next().unwrap_or(key);
            assert!(
                key.split('+').any(|part| part == "Mod")
                    || last == "Print"
                    || last.starts_with("XF86"),
                "{key}"
            );
        }
    }
}
