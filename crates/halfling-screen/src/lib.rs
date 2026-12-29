//! What the lock screen and the login screen draw alike: the clock, the user,
//! the password entry, the fingerprint and face indicators, and their styles.

mod confirm;
mod entry;
mod indicator;
pub mod power;
mod widgets;

pub use confirm::Confirmation;
pub use entry::{password_entry, seal, take_secret};
pub use indicator::{IndicatorRow, speaks_up};
pub use widgets::{
    Clock, avatar, caps_lock_warning, picture, shake, status_label, style, watch_keyboard,
};
