//! The system services halfling shows and controls. Each topic has a plain
//! state (from `halfling_ipc::state`) and a handle with `state`, `subscribe`
//! and its actions. No NetworkManager, BlueZ or GObject type is exposed, so a
//! backend can be replaced without touching the shell. No GTK.
//!
//! Handles are cheap to clone and belong to the thread that runs the GLib main
//! loop: create them on it, and only use them there.

pub mod apps;
pub mod audio;
pub mod battery;
pub mod bluetooth;
pub mod brightness;
mod bus;
pub mod clipboard;
mod dbus;
mod export;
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

use std::fmt;
use std::path::Path;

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
    pub audio: audio::Audio,
    pub network: network::Network,
    pub bluetooth: bluetooth::Bluetooth,
    pub battery: battery::Battery,
    pub power_profile: power_profile::PowerProfiles,
    pub brightness: brightness::Brightness,
    pub notifications: notifications::Notifications,
    pub clipboard: clipboard::Clipboard,
}

impl Services {
    /// Starts watching everything. Nothing here waits for a daemon: topics
    /// begin unavailable and fill in as the main loop runs. What has to outlive
    /// the process is kept in `state_dir`.
    pub fn new(state_dir: Option<&Path>) -> Self {
        Self {
            audio: audio::Audio::new(),
            network: network::Network::new(),
            bluetooth: bluetooth::Bluetooth::new(),
            battery: battery::Battery::new(),
            power_profile: power_profile::PowerProfiles::new(),
            brightness: brightness::Brightness::new(),
            notifications: notifications::Notifications::new(state_dir),
            clipboard: clipboard::Clipboard::new(state_dir),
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
