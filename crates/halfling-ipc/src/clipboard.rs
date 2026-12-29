//! The clipboard history as plain data, and what can be asked about it.

use std::fmt;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClipboardAction {
    /// Open the picker, or close it.
    Toggle,
    List,
    Show(u64),
    /// Put an entry on the clipboard.
    Copy(u64),
    Delete(u64),
    Pin(u64),
    Unpin(u64),
    /// Remove all that is not pinned.
    Clear,
}

/// One line of the list: never the whole content.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardEntry {
    pub id: u64,
    pub pinned: bool,
    /// `text`, `link`, `files` or `image`.
    pub kind: String,
    /// The first line, or the first file's name. Empty for an image.
    pub preview: String,
    pub bytes: u64,
    /// Of an image, in pixels.
    pub dimensions: Option<(u32, u32)>,
}

/// One entry as `show` asks for it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardContent {
    pub id: u64,
    pub kind: String,
    /// The formats stored.
    pub types: Vec<String>,
    /// The plain text, or the list of files.
    pub text: Option<String>,
    /// `text` was cut short.
    pub truncated: bool,
    pub bytes: u64,
    pub dimensions: Option<(u32, u32)>,
}

// Contents stay out of anything that might be logged.
impl fmt::Debug for ClipboardEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ClipboardEntry({}, {} bytes)", self.id, self.bytes)
    }
}

impl fmt::Debug for ClipboardContent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ClipboardContent({}, {} bytes)", self.id, self.bytes)
    }
}
