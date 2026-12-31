//! A Wi-Fi access point of this computer's own, as NetworkManager makes one:
//! which radio it can be on, its connection, and what a phone needs to join.
//! The password is NetworkManager's to keep; halfling passes it on and no more.

use std::fmt::Write as _;
use std::io::Read as _;

use glib::variant::ToVariant;

use super::profile::{Profile, SECURITY, WIFI};
use crate::Secret;

// NetworkManager's `Device.Wireless` capabilities.
pub(super) const CAP_AP: u32 = 0x40;
pub(super) const CAP_FREQ_VALID: u32 = 0x100;
pub(super) const CAP_2GHZ: u32 = 0x200;
pub(super) const CAP_5GHZ: u32 = 0x400;

/// One Wi-Fi device, as far as a hotspot is concerned.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Radio {
    pub device: String,
    /// The kernel's name for it, such as `wlan0`.
    pub interface: String,
    /// It is an access point now.
    pub hosting: bool,
    /// It can be an access point.
    pub access_point: bool,
    /// Which bands it says it has; both where it does not say.
    pub two: bool,
    pub five: bool,
    /// The connection it is a client of.
    pub client: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Band {
    #[default]
    Automatic,
    TwoGhz,
    FiveGhz,
}

impl Band {
    fn text(self) -> Option<&'static str> {
        match self {
            Self::Automatic => None,
            Self::TwoGhz => Some("bg"),
            Self::FiveGhz => Some("a"),
        }
    }

    fn from_text(text: &str) -> Self {
        match text {
            "bg" => Self::TwoGhz,
            "a" => Self::FiveGhz,
            _ => Self::Automatic,
        }
    }
}

/// The saved hotspot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    pub connection: String,
    pub name: String,
    pub band: Band,
    /// The active connection while it runs or starts.
    pub active: Option<String>,
}

/// What to make or change the hotspot to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub name: String,
    /// `None` keeps the one saved.
    pub password: Option<Secret>,
    pub band: Band,
}

/// How a hotspot could be started now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    /// Why it cannot.
    Impossible(&'static str),
    Start {
        device: String,
        /// The network that starting it would leave, which has to be asked
        /// about first.
        disconnects: Option<String>,
    },
}

/// The radio to use: one that can and is not in use, else one that can.
pub fn plan(radios: &[Radio]) -> Plan {
    if radios.is_empty() {
        return Plan::Impossible("No Wi-Fi hardware was found");
    }
    let capable = || radios.iter().filter(|radio| radio.access_point);
    let chosen = capable()
        .find(|radio| radio.client.is_none())
        .or_else(|| capable().next());
    match chosen {
        Some(radio) => Plan::Start {
            device: radio.device.clone(),
            disconnects: radio.client.clone(),
        },
        None => Plan::Impossible("This Wi-Fi hardware cannot be an access point"),
    }
}

/// Written by halfling's NixOS module: the interfaces on which the firewall
/// lets in what whoever joins a hotspot asks for first, DHCP and DNS.
const OPEN: &str = "/etc/halfling/hotspot-interfaces";

/// The interface a hotspot is on, or would be, where the system's firewall is
/// known to keep those who join from getting an address.
pub fn firewalled(radios: &[Radio]) -> Option<String> {
    let open = std::fs::read_to_string(OPEN).ok()?;
    let radio = radios.iter().find(|radio| radio.hosting).or_else(|| {
        let Plan::Start { device, .. } = plan(radios) else {
            return None;
        };
        radios.iter().find(|radio| radio.device == device)
    })?;
    (!lets_in(&open, &radio.interface)).then(|| radio.interface.clone())
}

/// One name a line; one that ends in `+` or `*` stands for all that start so.
fn lets_in(open: &str, interface: &str) -> bool {
    open.lines()
        .map(str::trim)
        .any(|name| match name.strip_suffix(['+', '*']) {
            Some(start) => interface.starts_with(start),
            None => name == interface,
        })
}

pub fn check(settings: &Settings, saved: bool) -> Result<(), String> {
    if !(1..=32).contains(&settings.name.len()) {
        return Err("A network's name has 1 to 32 bytes".into());
    }
    match &settings.password {
        Some(password) => {
            let text = password.expose();
            if (8..=63).contains(&text.len()) && text.bytes().all(|b| (32..127).contains(&b)) {
                Ok(())
            } else {
                Err("The password has 8 to 63 plain characters".into())
            }
        }
        None if saved => Ok(()),
        None => Err("Enter a password".into()),
    }
}

/// Whether a saved hotspot already is what the settings say.
pub(super) fn is_so(profile: &Profile, settings: &Settings) -> bool {
    settings.password.is_none()
        && settings.band == band_of(profile)
        && settings.name == name_of(profile)
}

/// Its network's name, as it is shown.
pub(super) fn name_of(profile: &Profile) -> String {
    crate::plain(&String::from_utf8_lossy(
        &profile.ssid().unwrap_or_default(),
    ))
}

/// Writes the settings into a connection, new or saved.
pub(super) fn apply(profile: &mut Profile, settings: &Settings) {
    profile.set("connection", "type", WIFI);
    profile.set(WIFI, "ssid", settings.name.as_bytes().to_vec());
    profile.set(WIFI, "mode", "ap");
    match settings.band.text() {
        Some(band) => profile.set(WIFI, "band", band),
        None => profile.remove(WIFI, "band"),
    }
    // A channel of the other band would be refused.
    profile.remove(WIFI, "channel");
    profile.set(SECURITY, "key-mgmt", "wpa-psk");
    profile.set(SECURITY, "proto", vec!["rsn".to_owned()]);
    profile.set(SECURITY, "pairwise", vec!["ccmp".to_owned()]);
    profile.set(SECURITY, "group", vec!["ccmp".to_owned()]);
    if let Some(password) = &settings.password {
        profile.set_variant(SECURITY, "psk", password.expose().to_variant());
    }
}

/// A connection for a hotspot that is not saved yet.
pub(super) fn profile(settings: &Settings) -> Profile {
    let mut profile = Profile::default();
    profile.set("connection", "id", "Hotspot");
    profile.set("connection", "autoconnect", false);
    apply(&mut profile, settings);
    // Addresses for whoever joins, and their way out.
    profile.set("ipv4", "method", "shared");
    profile.set("ipv6", "method", "ignore");
    profile
}

/// Whether a saved connection is an access point of this computer's.
pub(super) fn is_hotspot(profile: &Profile) -> bool {
    profile.kind() == WIFI && profile.get::<String>(WIFI, "mode").as_deref() == Some("ap")
}

pub(super) fn band_of(profile: &Profile) -> Band {
    Band::from_text(&profile.get::<String>(WIFI, "band").unwrap_or_default())
}

/// Letters and digits that are not taken for one another.
const ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
const LENGTH: usize = 12;

fn password_from(bytes: &mut impl Iterator<Item = u8>) -> Option<Secret> {
    // Bytes past the last whole round of the alphabet would favor its start.
    let limit = (256 / ALPHABET.len() * ALPHABET.len()) as u16;
    let text: String = bytes
        .filter(|&b| u16::from(b) < limit)
        .map(|b| char::from(ALPHABET[usize::from(b) % ALPHABET.len()]))
        .take(LENGTH)
        .collect();
    (text.len() == LENGTH).then(|| Secret::new(text))
}

/// A password to offer for a new hotspot, from the system's random numbers.
pub fn generate_password() -> Option<Secret> {
    let mut random = [0; 64];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut random))
        .ok()?;
    password_from(&mut random.into_iter())
}

/// What a phone's camera reads to join, in the usual `WIFI:` form. It holds the
/// password.
pub fn qr_text(name: &str, password: &Secret) -> Secret {
    let escaped = |text: &str| {
        let mut out = String::new();
        for c in text.chars() {
            if matches!(c, '\\' | ';' | ',' | ':' | '"') {
                out.push('\\');
            }
            out.push(c);
        }
        out
    };
    let mut text = String::new();
    let _ = write!(
        text,
        "WIFI:T:WPA;S:{};P:{};;",
        escaped(name),
        escaped(password.expose())
    );
    Secret::new(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn radio(device: &str, access_point: bool, client: Option<&str>) -> Radio {
        Radio {
            device: device.into(),
            access_point,
            client: client.map(Into::into),
            ..Radio::default()
        }
    }

    fn start(device: &str, disconnects: Option<&str>) -> Plan {
        Plan::Start {
            device: device.into(),
            disconnects: disconnects.map(Into::into),
        }
    }

    #[test]
    fn a_free_radio_is_taken_and_leaving_a_network_is_said() {
        assert!(matches!(plan(&[]), Plan::Impossible(_)));
        assert!(matches!(
            plan(&[radio("a", false, None)]),
            Plan::Impossible(_)
        ));
        assert_eq!(plan(&[radio("a", true, None)]), start("a", None));
        assert_eq!(
            plan(&[radio("a", true, Some("home"))]),
            start("a", Some("home"))
        );
        assert_eq!(
            plan(&[radio("a", true, Some("home")), radio("b", true, None)]),
            start("b", None)
        );
        // A free one that cannot does not spare the one in use.
        assert_eq!(
            plan(&[radio("a", true, Some("home")), radio("b", false, None)]),
            start("a", Some("home"))
        );
    }

    fn settings(password: Option<&str>) -> Settings {
        Settings {
            name: "den".into(),
            password: password.map(Secret::new),
            band: Band::FiveGhz,
        }
    }

    #[test]
    fn the_connection_is_an_access_point_and_prints_no_password() {
        let made = profile(&settings(Some("correct horse")));
        assert!(is_hotspot(&made));
        assert_eq!(made.ssid(), Some(b"den".to_vec()));
        assert_eq!(band_of(&made), Band::FiveGhz);
        assert_eq!(
            made.get::<String>("ipv4", "method").as_deref(),
            Some("shared")
        );
        assert!(!made.autoconnect());
        assert_eq!(
            made.get::<String>(SECURITY, "psk").as_deref(),
            Some("correct horse")
        );
        let printed = format!("{made:?} {:?}", settings(Some("correct horse")));
        assert!(!printed.contains("correct horse"), "{printed}");

        // A change that leaves the password says nothing of it.
        let mut saved = made;
        saved.strip_secrets();
        let mut change = settings(None);
        change.band = Band::Automatic;
        apply(&mut saved, &change);
        assert_eq!(saved.get::<String>(SECURITY, "psk"), None);
        assert_eq!(saved.get::<String>(WIFI, "band"), None);
        assert!(is_hotspot(&saved));
    }

    #[test]
    fn the_firewall_is_open_by_name_or_by_how_names_start() {
        assert!(!lets_in("", "wlan0"));
        assert!(!lets_in("eth0\nwlan1\n", "wlan0"));
        assert!(lets_in("eth0\nwlan0\n", "wlan0"));
        assert!(lets_in("wl+\n", "wlp2s0"));
        assert!(!lets_in("wl+\n", "enp1s0"));
        assert!(lets_in("*\n", "wlan0"));
    }

    #[test]
    fn what_cannot_work_is_refused() {
        assert!(check(&settings(Some("12345678")), false).is_ok());
        assert!(check(&settings(None), true).is_ok());
        assert!(check(&settings(None), false).is_err());
        assert!(check(&settings(Some("short")), false).is_err());
        assert!(check(&settings(Some(&"a".repeat(64))), false).is_err());
        let mut long = settings(Some("12345678"));
        long.name = "x".repeat(33);
        assert!(check(&long, false).is_err());
    }

    #[test]
    fn a_made_password_is_long_and_plain() {
        let made = password_from(&mut (0..=255u8).cycle()).unwrap();
        assert_eq!(made.expose(), "abcdefghjkmn");
        // Bytes over the last whole round are dropped.
        assert!(password_from(&mut std::iter::repeat_n(255, 100)).is_none());
        let fresh = generate_password().unwrap();
        assert!(check(&settings(Some(fresh.expose())), false).is_ok());
    }

    #[test]
    fn the_text_to_scan_escapes_what_would_end_a_field() {
        let text = qr_text("a;b:c", &Secret::new("p\\w,\"d"));
        assert_eq!(text.expose(), "WIFI:T:WPA;S:a\\;b\\:c;P:p\\\\w\\,\\\"d;;");
        assert!(!format!("{text:?}").contains("WIFI"));
    }
}
