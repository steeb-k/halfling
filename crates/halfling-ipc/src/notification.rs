//! Notifications as plain data, and what can be asked about them.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Urgency {
    Low,
    #[default]
    Normal,
    Critical,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Action {
    /// What the sender is told. `default` is the card itself.
    pub key: String,
    pub label: String,
}

/// One entry of the list, as `halflingctl notifications list` shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub id: u32,
    pub app_name: String,
    pub summary: String,
    /// Without markup.
    pub body: String,
    pub urgency: Urgency,
    /// Seconds since 1970.
    pub time: i64,
    pub actions: Vec<Action>,
    /// Arrived since the list was last open.
    pub unread: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NotificationAction {
    Toggle,
    Show,
    Hide,
    List,
    Clear,
    Dismiss(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DndAction {
    On,
    Off,
    Toggle,
    Status,
}
