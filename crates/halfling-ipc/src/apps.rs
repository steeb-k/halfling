//! The launcher and the applications it lists, on the wire.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LauncherAction {
    Toggle,
    Show,
    Hide,
}

/// One application the launcher lists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppEntry {
    /// The desktop file id.
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    /// It is run in a terminal.
    pub terminal: bool,
    pub actions: Vec<ActionEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionEntry {
    pub id: String,
    pub name: String,
}
