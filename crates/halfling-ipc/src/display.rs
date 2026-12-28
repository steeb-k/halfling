//! Displays as niri reports them, and changes to them, as plain data.

use serde::{Deserialize, Serialize};

/// One connected output.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Display {
    /// The connector, such as `eDP-1`.
    pub name: String,
    pub make: String,
    pub model: String,
    pub serial: Option<String>,
    pub modes: Vec<DisplayMode>,
    /// Index into `modes`; `None` when the output is off.
    pub current_mode: Option<usize>,
    /// `false` when niri does not show anything on it.
    pub enabled: bool,
    /// These three are `None` when the output is off.
    pub scale: Option<f64>,
    pub position: Option<(i32, i32)>,
    /// niri's spelling: `normal`, `90`, `flipped-270` and so on.
    pub transform: Option<String>,
    /// Size in the compositor's coordinates, after scale and transform.
    pub logical_size: Option<(u32, u32)>,
    pub vrr_supported: bool,
    pub vrr_enabled: bool,
}

impl Display {
    pub fn mode(&self) -> Option<DisplayMode> {
        self.modes.get(self.current_mode?).copied()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayMode {
    pub width: u16,
    pub height: u16,
    /// Millihertz.
    pub refresh: u32,
    pub preferred: bool,
}

impl DisplayMode {
    /// As niri's config writes it: `1920x1200@59.950`.
    pub fn to_config(self) -> String {
        format!(
            "{}x{}@{}.{:03}",
            self.width,
            self.height,
            self.refresh / 1000,
            self.refresh % 1000
        )
    }
}

/// What to change about one output. What is `None` stays as it is.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OutputChange {
    /// The connector.
    pub output: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<DisplayMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transform: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variable_refresh_rate: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<(i32, i32)>,
}

impl OutputChange {
    pub fn new(output: impl Into<String>) -> Self {
        Self {
            output: output.into(),
            ..Self::default()
        }
    }

    /// Nothing is to change.
    pub fn is_empty(&self) -> bool {
        *self == Self::new(self.output.clone())
    }
}

/// How the last change ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ChangeEnd {
    Kept,
    /// Asked for.
    Reverted,
    TimedOut,
    /// Whoever asked for it went away.
    Disconnected,
    /// The file could not be put back.
    RevertFailed(String),
}
