//! The config schema. `Default` on each struct is the compiled-in layer.
//!
//! Every struct defaults every field, so that any single file (which is usually
//! partial) can be deserialized and checked on its own. That is also why value
//! checks live in `deserialize_with` functions: their errors then carry the
//! line and key of the offending value.

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};

use crate::niri::Niri;
use crate::strftime;

/// Smallest and largest bar thickness accepted, in logical pixels.
const BAR_SIZES: std::ops::RangeInclusive<u32> = 16..=256;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub appearance: Appearance,
    pub bar: Bar,
    pub niri: Niri,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    pub color_scheme: ColorScheme,
    #[serde(deserialize_with = "font_family")]
    pub font: String,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            color_scheme: ColorScheme::System,
            font: "IBM Plex Sans".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ColorScheme {
    /// Follow the desktop's preference.
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Bar {
    pub enabled: bool,
    pub position: Position,
    /// Thickness in logical pixels.
    #[serde(deserialize_with = "bar_size")]
    pub size: u32,
    pub start: Vec<Module>,
    pub center: Vec<Module>,
    pub end: Vec<Module>,
    pub clock: Clock,
}

impl Default for Bar {
    fn default() -> Self {
        Self {
            enabled: true,
            position: Position::Top,
            size: 32,
            start: vec![Module::Workspaces, Module::WindowTitle],
            center: vec![Module::Clock],
            end: Vec::new(),
            clock: Clock::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Position {
    Top,
    Bottom,
    Left,
    Right,
}

impl Position {
    /// Whether the bar runs down a side of the screen.
    pub fn is_vertical(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }
}

/// Something that can be placed on the bar. A new module is a variant here, a
/// file in the shell's `bar/` directory and a match arm there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Module {
    Workspaces,
    WindowTitle,
    Clock,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Clock {
    /// strftime format on a horizontal bar.
    #[serde(deserialize_with = "time_format")]
    pub format: String,
    /// strftime format when the bar is on a side.
    #[serde(deserialize_with = "time_format")]
    pub format_vertical: String,
}

impl Default for Clock {
    fn default() -> Self {
        Self {
            format: "%b %-d  %H:%M".into(),
            format_vertical: "%H%n%M".into(),
        }
    }
}

fn bar_size<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    let size = u32::deserialize(deserializer)?;
    if !BAR_SIZES.contains(&size) {
        return Err(D::Error::custom(format!(
            "bar size {size} is out of range ({} to {})",
            BAR_SIZES.start(),
            BAR_SIZES.end()
        )));
    }
    Ok(size)
}

fn time_format<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let format = String::deserialize(deserializer)?;
    if !strftime::is_valid(&format) {
        return Err(D::Error::custom(format!(
            "invalid strftime format {format:?}"
        )));
    }
    Ok(format)
}

/// The font name ends up inside a quoted CSS string.
fn font_family<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let font = String::deserialize(deserializer)?;
    if font.trim().is_empty()
        || font
            .chars()
            .any(|c| c == '"' || c == '\\' || c.is_control())
    {
        return Err(D::Error::custom(format!("invalid font family {font:?}")));
    }
    Ok(font)
}
