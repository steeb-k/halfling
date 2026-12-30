//! Screenshots and screen recordings: what can be asked for.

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

/// One capture to take.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Take {
    pub mode: CaptureMode,
    /// Seconds, at most [`MOST_DELAY`].
    pub delay: u32,
    pub pointer: bool,
    /// Keep the file.
    pub save: bool,
    /// Put it on the clipboard; unset is the config's `copy_to_clipboard`.
    /// Only a niri with halfling's patches can leave it off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CaptureAction {
    /// Open the toolbar, or close it.
    Toolbar,
    /// Answered when the picture is there, or is not going to be.
    Take(Take),
    Record(RecordAction),
}

/// The sound recorded with the picture.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Sound {
    #[default]
    None,
    /// What the machine plays.
    Output,
    Mic,
    Both,
}

/// What is recorded. There is no window recording.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RecordMode {
    /// The focused output.
    #[default]
    Screen,
    /// Chosen in halfling's own selector.
    Region,
}

/// One recording to make.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub mode: RecordMode,
    pub audio: Sound,
    /// Seconds, at most [`MOST_DELAY`].
    pub delay: u32,
    pub pointer: bool,
    /// 30 or 60; the config's if not said.
    pub fps: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RecordAction {
    /// Answered when the recorder is running, or is not going to be.
    Start(Record),
    /// Answered when the file is finished.
    Stop,
    /// Starts a screen recording with the default options, whatever was last
    /// chosen in the toolbar, or stops the one running.
    Toggle,
    Status,
}

/// What the recorder is doing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recording {
    /// `idle`, `waiting` (selector or delay), `starting`, `recording`,
    /// `stopping`, or `saved` in answer to a stop.
    pub state: String,
    /// What is recorded, as `screen DP-1`.
    pub what: Option<String>,
    pub seconds: u64,
    /// The file it will be.
    pub path: Option<String>,
}

/// The file, in the state directory, in which the shell says what it found to
/// record with, for the settings application.
pub const RECORDER_REPORT: &str = "recorder.json";

/// An encoder, by ffmpeg's name for it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Encoder {
    pub codec: String,
    pub hardware: bool,
}

/// What recording is done with on this machine.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecorderReport {
    /// What the rest depends on; a change means looking again.
    pub key: String,
    /// The recorder is installed.
    pub found: bool,
    /// It has halfling's patch: it can leave the pointer out and does well on a
    /// still screen.
    pub patched: bool,
    pub mp4: Encoder,
    pub webm: Encoder,
}
