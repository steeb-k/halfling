//! Window rules: what only the shell can do about them. The rules themselves
//! are in the config, which `halflingctl` and the settings application edit.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RulesAction {
    /// Have the user choose a window, answered with [`crate::Response::Picked`]
    /// when they have.
    Pick {
        /// Choose from the list rather than by pointing.
        list: bool,
        /// Open the settings application at a new rule for the window.
        open: bool,
    },
    /// Open the settings application at a new rule for the focused window.
    New,
}
