//! The notification popups and the list. They show what the service says and
//! send what was asked for to the shell.

mod card;
mod center;
pub mod picture;
mod popups;

pub use center::NotificationCenter;
pub use popups::Popups;

use crate::app::Msg;

/// What the popups and the list ask of the shell.
#[derive(Debug, Clone)]
pub enum NotificationMsg {
    /// The notification itself was clicked.
    Activate(u32),
    Invoke(u32, String),
    Dismiss(u32),
    /// A link in a body was clicked.
    OpenLink(String),
    /// The pointer came onto a popup, or left it.
    Hover(u32, bool),
    Clear,
    /// Show all of an application's, or only the newest again.
    Fold(String),
    /// On a narrow screen: the list, or the calendar.
    Turned,
    DoNotDisturb(bool),
    /// Close the list.
    Close,
    /// The keyboard focus left the list.
    FocusLost,
}

/// Fails only during shutdown.
fn send(shell: &relm4::Sender<Msg>, message: NotificationMsg) {
    let _ = shell.send(Msg::Notification(message));
}
