//! What can be asked about the desktop background.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WallpaperAction {
    /// Open the browser, or close it.
    Browse,
    Get,
    Set {
        /// Absolute.
        path: String,
        output: Option<String>,
        /// `fill`, `fit`, `stretch`, `center` or `tile`.
        fit: Option<String>,
        /// Only the picture for the dark style.
        dark: bool,
    },
    /// No picture, only this `#rrggbb`.
    Color(String),
    /// Another picture from the folder of the one shown.
    Step {
        step: WallpaperStep,
        output: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WallpaperStep {
    Next,
    Previous,
    Random,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WallpaperStatus {
    pub enabled: bool,
    /// Whether the dark style's pictures are the ones shown.
    pub dark: bool,
    pub outputs: Vec<WallpaperShown>,
}

/// What one output shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WallpaperShown {
    pub output: String,
    /// `None` for the color alone.
    pub path: Option<String>,
    pub fit: String,
    /// `#rrggbb`.
    pub color: String,
    /// Why the picture is not on screen.
    pub problem: Option<String>,
}
