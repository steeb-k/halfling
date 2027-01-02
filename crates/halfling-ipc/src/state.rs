//! What the shell knows about the system, as plain data. The services produce
//! these, and they are also the wire format of `halflingctl status`.
//!
//! `available` is false whenever the daemon or device behind a topic is
//! missing; every other field then has its default.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Audio {
    /// There is a default output.
    pub available: bool,
    /// Of the default output, on the scale `wpctl` uses. 1.0 is 100%, and it
    /// can be higher.
    pub volume: f64,
    pub muted: bool,
    pub output_name: Option<String>,
    /// There is a default input, whether or not there is an output.
    pub input_present: bool,
    pub input_muted: bool,
    /// Of the default input, as `volume`.
    #[serde(default)]
    pub input_volume: f64,
    #[serde(default)]
    pub input_name: Option<String>,
}

/// What asking for this computer's location has come to. It says nothing of
/// where the computer is, apart from a name to show.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum AutoLocation {
    /// Not asked for: nothing is asked of GeoClue.
    #[default]
    Off,
    /// Asked for, and not answered yet.
    Finding,
    /// Known. `name` is what GeoClue calls the place, often nothing.
    Found { name: String },
    /// GeoClue is missing, not running, or refuses.
    Unavailable,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NetworkKind {
    Wired,
    Wifi,
    #[default]
    None,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Network {
    /// NetworkManager is running.
    pub available: bool,
    /// What the default route (or the connection being made) goes over.
    pub primary: NetworkKind,
    /// There is at least local connectivity.
    pub connected: bool,
    pub connecting: bool,
    pub wifi_present: bool,
    pub wifi_enabled: bool,
    pub wifi_name: Option<String>,
    /// Percent.
    pub wifi_strength: Option<u8>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bluetooth {
    /// BlueZ is running and there is an adapter.
    pub available: bool,
    pub powered: bool,
    pub connected_devices: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Battery {
    /// UPower is running and this machine has a battery.
    pub available: bool,
    /// 0 to 1.
    pub level: f64,
    /// Charging, or full and on external power.
    pub charging: bool,
    pub seconds_to_empty: Option<u64>,
    pub seconds_to_full: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PowerProfile {
    /// power-profiles-daemon, or something speaking for it, is running.
    pub available: bool,
    pub active: Option<String>,
    /// In the daemon's order, from least to most power.
    pub profiles: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Brightness {
    /// There is a backlight.
    pub available: bool,
    /// 0 to 1.
    pub level: f64,
    pub device: Option<String>,
}

/// Every topic at once.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Status {
    pub audio: Audio,
    pub network: Network,
    pub bluetooth: Bluetooth,
    pub battery: Battery,
    pub power_profile: PowerProfile,
    pub brightness: Brightness,
}
