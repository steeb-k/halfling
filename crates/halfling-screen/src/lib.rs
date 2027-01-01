//! What the lock screen and the login screen draw alike: the clock, the user,
//! the password entry, the fingerprint and face indicators, and their styles.
//!
//! The reading and placing of pictures is here too, as the shell and the
//! settings application draw the same wallpaper.

pub mod accent;
pub mod backdrop;
mod confirm;
pub mod contrast;
pub mod corner;
mod entry;
pub mod generated;
mod indicator;
pub mod logo;
pub mod picture;
pub mod power;
pub mod prompt;
mod stage;
pub mod streams;
mod widgets;

pub use confirm::Confirmation;
pub use entry::{password_entry, seal, take_secret};
pub use indicator::{IndicatorRow, speaks_up};
pub use stage::{Stage, arrangement};
pub use widgets::{
    Clock, avatar, caps_lock_warning, only_wakes, picture, shake, show_status, status_label, style,
    user_pictures, watch_keyboard,
};
