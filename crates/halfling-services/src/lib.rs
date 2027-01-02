//! The system services halfling shows and controls. Each topic has a plain
//! state (from `halfling_ipc::state`) and a handle with `state`, `subscribe`
//! and its actions. No NetworkManager, BlueZ or GObject type is exposed, so a
//! backend can be replaced without touching the shell. No GTK.
//!
//! Handles are cheap to clone and belong to the thread that runs the GLib main
//! loop: create them on it, and only use them there.

pub mod airplane;
pub mod apps;
pub mod audio;
pub mod battery;
pub mod biometrics;
pub mod bluetooth;
pub mod brightness;
mod bus;
pub mod clipboard;
mod dbus;
mod export;
pub mod location;
pub mod inhibit;
pub mod media;
pub mod network;
pub mod notifications;
mod objects;
mod pending;
pub mod power;
pub mod power_profile;
mod secret;
pub mod step;
mod store;
pub mod wallpaper;
pub mod weather;
pub mod zone;

use std::fmt;
use std::path::Path;

/// A name that came from a device or network nearby, fit to be shown: nothing
/// in it can end the text, break the line, turn its direction around or be
/// there without being seen, for a name that looks like another.
pub(crate) fn plain(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            '\u{61c}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}'
            // Of no width, but for the joiners, which emoji need.
            | '\u{ad}'
            | '\u{180e}'
            | '\u{200b}'
            | '\u{2060}'..='\u{2064}'
            | '\u{3164}'
            | '\u{feff}' => char::REPLACEMENT_CHARACTER,
            c if c.is_control() => char::REPLACEMENT_CHARACTER,
            c => c,
        })
        .collect()
}

pub use bus::Failure;
pub use halfling_ipc::state::Status;
pub use secret::Secret;
pub use store::Subscription;

/// Why an action was not carried out. Failures that only show up later (a
/// D-Bus call being refused) are logged, and the state returns to what is so.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The daemon or device the action needs is missing.
    Unavailable(&'static str),
    /// The request itself makes no sense.
    Invalid(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(what) => f.write_str(what),
            Self::Invalid(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for Error {}

/// One handle on every topic.
#[derive(Clone)]
pub struct Services {
    pub airplane: airplane::Airplane,
    pub audio: audio::Audio,
    pub network: network::Network,
    pub bluetooth: bluetooth::Bluetooth,
    pub battery: battery::Battery,
    pub power_profile: power_profile::PowerProfiles,
    pub brightness: brightness::Brightness,
    pub notifications: notifications::Notifications,
    pub clipboard: clipboard::Clipboard,
    pub media: media::Media,
    pub weather: weather::Weather,
    pub location: location::Location,
}

impl Services {
    /// Starts watching everything. Nothing here waits for a daemon: topics
    /// begin unavailable and fill in as the main loop runs. What has to outlive
    /// the process is kept in `state_dir`.
    pub fn new(state_dir: Option<&Path>) -> Self {
        Self {
            airplane: airplane::Airplane::new(state_dir, true),
            audio: audio::Audio::with_devices(),
            network: network::Network::new(),
            bluetooth: bluetooth::Bluetooth::new(),
            battery: battery::Battery::new(),
            power_profile: power_profile::PowerProfiles::new(),
            brightness: brightness::Brightness::new(),
            notifications: notifications::Notifications::new(state_dir),
            clipboard: clipboard::Clipboard::new(state_dir),
            media: media::Media::new(),
            weather: weather::Weather::new(),
            location: location::Location::new(),
        }
    }

    pub fn status(&self) -> Status {
        Status {
            audio: self.audio.state(),
            network: self.network.state(),
            bluetooth: self.bluetooth.state(),
            battery: self.battery.state(),
            power_profile: self.power_profile.state(),
            brightness: self.brightness.state(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::plain;

    #[test]
    fn names_from_the_air_are_made_harmless() {
        assert_eq!(
            plain("Caf\u{e9} \u{1f600} <b>&"),
            "Caf\u{e9} \u{1f600} <b>&"
        );
        assert_eq!(plain("a\0b\n\x1b[31m"), "a\u{fffd}b\u{fffd}\u{fffd}[31m");
        assert_eq!(plain("x\u{202e}y\u{2066}"), "x\u{fffd}y\u{fffd}");
        // One that would pass for "Home"; the joiner in an emoji stays.
        assert_eq!(plain("Home\u{200b}\u{feff}"), "Home\u{fffd}\u{fffd}");
        let emoji = "\u{1f468}\u{200d}\u{1f4bb}";
        assert_eq!(plain(emoji), emoji);
    }
}
