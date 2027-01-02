//! What programs ask to hold back: the session ending, the machine sleeping,
//! the screen going idle. [`model`] is what comes of the requests; [`portal`]
//! takes them from sandboxed programs through xdg-desktop-portal.

mod model;
mod portal;

pub use model::{Entry, IDLE, LOGOUT, SUSPEND, Summary, USER_SWITCH, describe};
pub use portal::{NAME, Portal, TakeBlock};
