//! Screenshots: what can be asked for.

use serde::{Deserialize, Serialize};

/// The longest delay before a capture, in seconds.
pub const MOST_DELAY: u32 = 60;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CaptureMode {
    /// Chosen in niri's own picker.
    #[default]
    Region,
    /// The window in front.
    Window,
    /// The focused output.
    Screen,
}

/// One capture to take. It always goes to the clipboard: niri has no way not to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Take {
    pub mode: CaptureMode,
    /// Seconds, at most [`MOST_DELAY`].
    pub delay: u32,
    pub pointer: bool,
    /// Keep the file.
    pub save: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CaptureAction {
    /// Open the toolbar, or close it.
    Toolbar,
    /// Answered when the picture is there, or is not going to be.
    Take(Take),
}
