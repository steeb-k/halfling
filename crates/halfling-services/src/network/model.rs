//! What the Network page shows, made of NetworkManager's objects and the
//! settings of its saved connections.

use std::collections::BTreeMap;

use glib::Variant;
use glib::variant::ObjectPath;

use super::hotspot;
use super::profile::{Profile, Security, WIFI, WIRED, WIREGUARD};
use super::{ACCESS_POINT, ACTIVE, DEVICE, DEVICE_ETHERNET, DEVICE_WIFI, NAME, PATH, WIRELESS};
use super::{device, linked};
use crate::objects::Objects;
use crate::plain;

pub(crate) const CONNECTION: &str = "org.freedesktop.NetworkManager.Settings.Connection";
const IP4: &str = "org.freedesktop.NetworkManager.IP4Config";
const IP6: &str = "org.freedesktop.NetworkManager.IP6Config";
const WIRED_DEVICE: &str = "org.freedesktop.NetworkManager.Device.Wired";

/// Whether a connection is being made or is there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Connecting,
    Connected,
}

/// A Wi-Fi network in range or saved, once however many access points it has.
#[derive(Debug, Clone, PartialEq)]
pub struct WifiNetwork {
    pub ssid: Vec<u8>,
    pub name: String,
    /// Of the strongest access point; `None` out of range.
    pub strength: Option<u8>,
    pub security: Security,
    /// The saved connection for it.
    pub saved: Option<String>,
    pub phase: Option<Phase>,
    /// The strongest access point's object.
    pub access_point: Option<String>,
}

/// The addresses a device has now.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Addresses {
    pub addresses: Vec<String>,
    pub gateway: String,
    pub dns: Vec<String>,
}

/// A device's connection to its network.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Link {
    pub interface: String,
    pub hardware: String,
    pub ip4: Addresses,
    pub ip6: Addresses,
    /// In megabits a second.
    pub speed: Option<u32>,
    /// In MHz.
    pub frequency: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WiredState {
    NoCable,
    Disconnected,
    Connecting,
    Connected,
    Unmanaged,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Wired {
    pub device: String,
    pub state: WiredState,
    pub link: Link,
    /// The saved connection in use.
    pub connection: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SavedKind {
    Wifi,
    /// An access point of this computer's own.
    Hotspot,
    Wired,
    /// With the plugin's name.
    Vpn(String),
    WireGuard,
    Other,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Saved {
    pub path: String,
    pub id: String,
    pub kind: SavedKind,
    pub profile: Profile,
    /// The active connection's object, and how far it is.
    pub active: Option<(String, Phase)>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Details {
    pub available: bool,
    pub wifi_present: bool,
    pub wifi_enabled: bool,
    /// False with a hardware switch or the firmware holding the radio off.
    pub wifi_allowed: bool,
    pub wifi_device: Option<String>,
    pub networks: Vec<WifiNetwork>,
    pub wifi_link: Option<Link>,
    pub wired: Vec<Wired>,
    pub saved: Vec<Saved>,
    /// Every Wi-Fi device, for the hotspot.
    pub radios: Vec<hotspot::Radio>,
    pub hotspot: Option<hotspot::Saved>,
}

/// Channel number from a frequency, and the band's name.
pub fn channel(frequency: u32) -> Option<(u32, &'static str)> {
    match frequency {
        2412..=2472 => Some(((frequency - 2407) / 5, "2.4 GHz")),
        2484 => Some((14, "2.4 GHz")),
        5160..=5885 => Some(((frequency - 5000) / 5, "5 GHz")),
        5955..=7115 => Some(((frequency - 5950) / 5, "6 GHz")),
        _ => None,
    }
}

// NetworkManager's access point flags.
const PRIVACY: u32 = 1;
const KEY_PSK: u32 = 0x100;
const KEY_EAP: u32 = 0x200;
const KEY_SAE: u32 = 0x400;
const KEY_OWE: u32 = 0x800;
const KEY_OWE_TM: u32 = 0x1000;
const KEY_EAP_192: u32 = 0x2000;

pub(crate) fn security(flags: u32, wpa: u32, rsn: u32) -> Security {
    let keys = wpa | rsn;
    if keys & (KEY_EAP | KEY_EAP_192) != 0 {
        Security::Enterprise
    } else if keys & KEY_PSK != 0 {
        Security::Wpa
    } else if keys & KEY_SAE != 0 {
        Security::Wpa3
    } else if keys & (KEY_OWE | KEY_OWE_TM) != 0 {
        Security::Enhanced
    } else if flags & PRIVACY != 0 {
        Security::Unsupported
    } else {
        Security::Open
    }
}

fn addresses(objects: &Objects, path: Option<&str>, interface: &str) -> Addresses {
    let Some(values) = path.and_then(|path| objects.interface(path, interface)) else {
        return Addresses::default();
    };
    let dictionaries = |name: &str| -> Vec<glib::VariantDict> {
        values
            .get(name)
            .map(|list| {
                list.iter()
                    .map(|one| glib::VariantDict::new(Some(&one)))
                    .collect()
            })
            .unwrap_or_default()
    };
    let text = |dictionary: &glib::VariantDict, key| {
        dictionary
            .lookup_value(key, None)
            .and_then(|value| value.str().map(str::to_owned))
    };
    let dns = if interface == IP4 {
        dictionaries("NameserverData")
            .iter()
            .filter_map(|one| text(one, "address"))
            .collect()
    } else {
        values
            .get("Nameservers")
            .and_then(Variant::get::<Vec<Vec<u8>>>)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|bytes| <[u8; 16]>::try_from(bytes).ok())
            .map(|bytes| std::net::Ipv6Addr::from(bytes).to_string())
            .collect()
    };
    Addresses {
        addresses: dictionaries("AddressData")
            .iter()
            .filter_map(|one| {
                let prefix = one.lookup_value("prefix", None)?.get::<u32>()?;
                Some(format!("{}/{prefix}", text(one, "address")?))
            })
            .collect(),
        gateway: values
            .get("Gateway")
            .and_then(Variant::str)
            .unwrap_or_default()
            .to_owned(),
        dns,
    }
}

fn link(objects: &Objects, path: &str) -> Link {
    let text = |name| objects.property::<String>(path, DEVICE, name);
    let ip4 = linked(objects, path, DEVICE, "Ip4Config");
    let ip6 = linked(objects, path, DEVICE, "Ip6Config");
    Link {
        interface: text("Interface").unwrap_or_default(),
        hardware: text("HwAddress").unwrap_or_default(),
        ip4: addresses(objects, ip4.as_deref(), IP4),
        ip6: addresses(objects, ip6.as_deref(), IP6),
        ..Link::default()
    }
}

fn active_phase(objects: &Objects, active: &str) -> Option<Phase> {
    match objects.property::<u32>(active, ACTIVE, "State")? {
        1 => Some(Phase::Connecting),
        2 => Some(Phase::Connected),
        _ => None,
    }
}

/// Every device of a type, as NetworkManager lists them.
fn devices(objects: &Objects, kind: u32) -> Vec<String> {
    objects
        .interface(PATH, NAME)
        .and_then(|manager| manager.get("Devices"))
        .and_then(Variant::get::<Vec<ObjectPath>>)
        .unwrap_or_default()
        .into_iter()
        .map(|path| path.as_str().to_owned())
        .filter(|path| objects.property::<u32>(path, DEVICE, "DeviceType") == Some(kind))
        .collect()
}

fn saved(objects: &Objects, profiles: &BTreeMap<String, Profile>) -> Vec<Saved> {
    // Which connection each active one is of.
    let active: Vec<(String, String)> = objects
        .with(ACTIVE)
        .filter_map(|(path, _)| {
            Some((
                linked(objects, path, ACTIVE, "Connection")?,
                path.to_owned(),
            ))
        })
        .collect();
    let mut saved: Vec<Saved> = objects
        .with(CONNECTION)
        .filter_map(|(path, _)| {
            let profile = profiles.get(path)?.clone();
            let kind = match profile.kind().as_str() {
                WIFI if hotspot::is_hotspot(&profile) => SavedKind::Hotspot,
                WIFI => SavedKind::Wifi,
                WIRED => SavedKind::Wired,
                WIREGUARD => SavedKind::WireGuard,
                "vpn" => SavedKind::Vpn(
                    profile
                        .get::<String>("vpn", "service-type")
                        .and_then(|name| name.rsplit('.').next().map(str::to_owned))
                        .unwrap_or_default(),
                ),
                _ => SavedKind::Other,
            };
            Some(Saved {
                path: path.to_owned(),
                id: plain(&profile.id()),
                kind,
                active: active
                    .iter()
                    .filter(|(of, _)| of == path)
                    .find_map(|(_, active)| Some((active.clone(), active_phase(objects, active)?))),
                profile,
            })
        })
        .collect();
    saved.sort_by_cached_key(|one| (one.id.to_lowercase(), one.path.clone()));
    saved
}

fn networks(objects: &Objects, wifi: &str, saved: &[Saved]) -> Vec<WifiNetwork> {
    let current = linked(objects, wifi, WIRELESS, "ActiveAccessPoint");
    let device_phase = linked(objects, wifi, DEVICE, "ActiveConnection")
        .and_then(|active| active_phase(objects, &active));
    let mut networks: BTreeMap<(Vec<u8>, bool), WifiNetwork> = BTreeMap::new();
    let mut listed = objects
        .property::<Vec<ObjectPath>>(wifi, WIRELESS, "AccessPoints")
        .unwrap_or_default();
    // The device's own, while it is one, is the hotspot and no network to join.
    if is_access_point(objects, wifi) {
        listed.retain(|path| Some(path.as_str()) != current.as_deref());
    }
    for path in listed.iter().map(ObjectPath::as_str) {
        let number = |name| {
            objects
                .property::<u32>(path, ACCESS_POINT, name)
                .unwrap_or_default()
        };
        let Some(ssid) = objects
            .property::<Vec<u8>>(path, ACCESS_POINT, "Ssid")
            .filter(|ssid| !ssid.is_empty())
        else {
            continue;
        };
        let strength = objects
            .property::<u8>(path, ACCESS_POINT, "Strength")
            .unwrap_or_default();
        let security = security(number("Flags"), number("WpaFlags"), number("RsnFlags"));
        let protected = security != Security::Open;
        let entry = networks
            .entry((ssid.clone(), protected))
            .or_insert_with(|| WifiNetwork {
                name: plain(&String::from_utf8_lossy(&ssid)),
                ssid,
                strength: None,
                security,
                saved: None,
                phase: None,
                access_point: None,
            });
        if entry.strength.is_none_or(|known| strength > known) {
            entry.strength = Some(strength);
            entry.access_point = Some(path.to_owned());
            entry.security = security;
        }
        if current.as_deref() == Some(path) {
            entry.phase = device_phase;
        }
    }
    let mut networks: Vec<WifiNetwork> = networks.into_values().collect();
    for connection in saved.iter().filter(|c| c.kind == SavedKind::Wifi) {
        let Some(ssid) = connection.profile.ssid() else {
            continue;
        };
        let secured = connection.profile.security() != Security::Open;
        let mut found = false;
        for network in &mut networks {
            if network.ssid == ssid && (network.security != Security::Open) == secured {
                found = true;
                // The one in use, where several are saved.
                if network.saved.is_none() || connection.active.is_some() {
                    network.saved = Some(connection.path.clone());
                }
                if let Some((_, phase)) = connection.active {
                    network.phase = Some(phase);
                }
            }
        }
        if !found {
            networks.push(WifiNetwork {
                name: plain(&String::from_utf8_lossy(&ssid)),
                ssid,
                strength: None,
                security: connection.profile.security(),
                saved: Some(connection.path.clone()),
                phase: connection.active.as_ref().map(|(_, phase)| *phase),
                access_point: None,
            });
        }
    }
    // The one in use, then those in range by strength, then the rest by name.
    networks.sort_by_cached_key(|n| {
        (
            n.phase.is_none(),
            n.strength.is_none(),
            n.saved.is_none(),
            // In steps, so that the list does not shuffle with every reading.
            u8::MAX - n.strength.unwrap_or_default() / 25,
            n.name.to_lowercase(),
        )
    });
    networks
}

/// Whether the device is being an access point: NetworkManager's mode 3.
fn is_access_point(objects: &Objects, device: &str) -> bool {
    objects.property::<u32>(device, WIRELESS, "Mode") == Some(3)
}

/// The Wi-Fi devices NetworkManager manages, and what each is doing.
fn radios(objects: &Objects, saved: &[Saved]) -> Vec<hotspot::Radio> {
    devices(objects, DEVICE_WIFI)
        .into_iter()
        .filter(|path| {
            // Not one that is left to other programs.
            objects
                .property::<u32>(path, DEVICE, "State")
                .is_none_or(|state| state > 10)
        })
        .map(|path| {
            let can = objects
                .property::<u32>(&path, WIRELESS, "WirelessCapabilities")
                .unwrap_or_default();
            let says = can & hotspot::CAP_FREQ_VALID != 0;
            // A hotspot that is running, or just starting, is no network to
            // leave.
            let client = linked(objects, &path, DEVICE, "ActiveConnection")
                .filter(|_| !is_access_point(objects, &path))
                .and_then(|active| {
                    let of = linked(objects, &active, ACTIVE, "Connection");
                    match of.and_then(|of| saved.iter().find(|one| one.path == of)) {
                        Some(one) if one.kind == SavedKind::Hotspot => None,
                        Some(one) => Some(one.id.clone()),
                        None => Some("the current network".to_owned()),
                    }
                });
            hotspot::Radio {
                access_point: can & hotspot::CAP_AP != 0,
                two: !says || can & hotspot::CAP_2GHZ != 0,
                five: !says || can & hotspot::CAP_5GHZ != 0,
                client,
                interface: objects
                    .property::<String>(&path, DEVICE, "Interface")
                    .unwrap_or_default(),
                hosting: is_access_point(objects, &path),
                device: path,
            }
        })
        .collect()
}

pub(crate) fn details(objects: &Objects, profiles: &BTreeMap<String, Profile>) -> Details {
    if objects.interface(PATH, NAME).is_none() {
        return Details::default();
    }
    let flag = |name| {
        objects
            .property::<bool>(PATH, NAME, name)
            .unwrap_or_default()
    };
    let saved = saved(objects, profiles);
    let mut details = Details {
        available: true,
        ..Details::default()
    };
    if let Some(wifi) = device(objects, DEVICE_WIFI) {
        details.wifi_present = true;
        details.wifi_enabled = flag("WirelessEnabled");
        details.wifi_allowed = flag("WirelessHardwareEnabled");
        details.wifi_device = Some(wifi.to_owned());
        details.networks = networks(objects, wifi, &saved);
        let access_point = linked(objects, wifi, WIRELESS, "ActiveAccessPoint");
        if let Some(access_point) = access_point
            && !is_access_point(objects, wifi)
        {
            let mut found = link(objects, wifi);
            found.speed = objects
                .property::<u32>(wifi, WIRELESS, "Bitrate")
                .map(|kbit| kbit / 1000)
                .filter(|&n| n > 0);
            found.frequency = objects.property(&access_point, ACCESS_POINT, "Frequency");
            details.wifi_link = Some(found);
        }
    }
    details.wired = devices(objects, DEVICE_ETHERNET)
        .into_iter()
        .map(|path| {
            let state = objects
                .property::<u32>(&path, DEVICE, "State")
                .unwrap_or_default();
            let carrier = objects
                .property::<bool>(&path, WIRED_DEVICE, "Carrier")
                .unwrap_or_default();
            let state = match state {
                0..=10 => WiredState::Unmanaged,
                40..=90 => WiredState::Connecting,
                100 => WiredState::Connected,
                _ if !carrier => WiredState::NoCable,
                _ => WiredState::Disconnected,
            };
            let mut found = link(objects, &path);
            found.speed = objects
                .property::<u32>(&path, WIRED_DEVICE, "Speed")
                .filter(|&n| n > 0);
            let connection = linked(objects, &path, DEVICE, "ActiveConnection")
                .and_then(|active| linked(objects, &active, ACTIVE, "Connection"));
            Wired {
                device: path,
                state,
                link: found,
                connection,
            }
        })
        .collect();
    details.radios = radios(objects, &saved);
    // The running one, where several are saved.
    let mut hotspots: Vec<&Saved> = saved
        .iter()
        .filter(|one| one.kind == SavedKind::Hotspot)
        .collect();
    hotspots.sort_by_key(|one| (one.active.is_none(), one.id != "Hotspot"));
    details.hotspot = hotspots.first().map(|one| hotspot::Saved {
        connection: one.path.clone(),
        name: hotspot::name_of(&one.profile),
        band: hotspot::band_of(&one.profile),
        active: one.active.as_ref().map(|(active, _)| active.clone()),
    });
    details.saved = saved;
    details
}

#[cfg(test)]
mod tests {
    use super::super::profile::Credentials;
    use super::*;
    use crate::objects::tests::managed;

    fn ap(path: &str, ssid: &str, strength: u8, rsn: u32) -> String {
        let bytes: Vec<String> = ssid.bytes().map(|b| format!("byte {b:#04x}")).collect();
        format!(
            "objectpath '{path}': {{'org.freedesktop.NetworkManager.AccessPoint': \
             {{'Ssid': <[{}]>, 'Strength': <byte {strength:#04x}>, 'Flags': <uint32 1>, \
             'RsnFlags': <uint32 {rsn}>, 'Frequency': <uint32 5180>}}}}",
            bytes.join(", ")
        )
    }

    #[test]
    fn access_points_become_networks_with_their_saved_connections() {
        let objects = managed(&format!(
            "{{objectpath '/org/freedesktop/NetworkManager': \
                {{'org.freedesktop.NetworkManager': {{'Devices': <[objectpath '/d/w']>, \
                  'WirelessEnabled': <true>, 'WirelessHardwareEnabled': <true>}}}}, \
              objectpath '/d/w': {{'org.freedesktop.NetworkManager.Device': \
                  {{'DeviceType': <uint32 2>}}, \
                'org.freedesktop.NetworkManager.Device.Wireless': \
                  {{'AccessPoints': <[objectpath '/ap/1', '/ap/2', '/ap/3']>}}}}, \
              {}, {}, {}, \
              objectpath '/s/1': {{'org.freedesktop.NetworkManager.Settings.Connection': \
                  @a{{sv}} {{}}}}, \
              objectpath '/s/2': {{'org.freedesktop.NetworkManager.Settings.Connection': \
                  @a{{sv}} {{}}}}}}",
            ap("/ap/1", "home", 40, KEY_PSK),
            ap("/ap/2", "home", 90, KEY_PSK),
            ap("/ap/3", "work", 50, KEY_EAP),
        ));
        let saved = |name: &str| {
            let mut profile = Profile::hidden(name, Security::Wpa, &Credentials::None);
            profile.set("connection", "id", name);
            profile
        };
        let profiles = BTreeMap::from([
            ("/s/1".to_owned(), saved("home")),
            ("/s/2".to_owned(), saved("gone")),
        ]);
        let details = details(&objects, &profiles);
        assert!(details.wifi_present && details.wifi_allowed);
        let found: Vec<_> = details
            .networks
            .iter()
            .map(|n| (n.name.as_str(), n.strength, n.saved.as_deref(), n.security))
            .collect();
        assert_eq!(
            found,
            [
                ("home", Some(90), Some("/s/1"), Security::Wpa),
                ("work", Some(50), None, Security::Enterprise),
                ("gone", None, Some("/s/2"), Security::Wpa),
            ]
        );
        assert_eq!(details.saved.len(), 2);
    }

    #[test]
    fn a_hotspot_is_no_network_and_says_what_it_would_leave() {
        let objects = managed(&format!(
            "{{objectpath '/org/freedesktop/NetworkManager': \
                {{'org.freedesktop.NetworkManager': {{'Devices': <[objectpath '/d/w', '/d/x']>, \
                  'WirelessEnabled': <true>, 'WirelessHardwareEnabled': <true>}}}}, \
              objectpath '/d/w': {{'org.freedesktop.NetworkManager.Device': \
                  {{'DeviceType': <uint32 2>, 'ActiveConnection': <objectpath '/c/1'>}}, \
                'org.freedesktop.NetworkManager.Device.Wireless': \
                  {{'AccessPoints': <[objectpath '/ap/1']>, 'ActiveAccessPoint': <objectpath '/ap/1'>, \
                    'Mode': <uint32 3>, 'WirelessCapabilities': <uint32 0x340>}}}}, \
              objectpath '/d/x': {{'org.freedesktop.NetworkManager.Device': \
                  {{'DeviceType': <uint32 2>, 'ActiveConnection': <objectpath '/c/2'>}}, \
                'org.freedesktop.NetworkManager.Device.Wireless': \
                  {{'WirelessCapabilities': <uint32 0>}}}}, \
              {}, \
              objectpath '/c/1': {{'org.freedesktop.NetworkManager.Connection.Active': \
                  {{'Connection': <objectpath '/s/1'>, 'State': <uint32 2>}}}}, \
              objectpath '/s/1': {{'org.freedesktop.NetworkManager.Settings.Connection': \
                  @a{{sv}} {{}}}}}}",
            ap("/ap/1", "den", 90, KEY_PSK),
        ));
        let mut made = hotspot::profile(&hotspot::Settings {
            name: "den".into(),
            password: None,
            band: hotspot::Band::TwoGhz,
        });
        made.set("connection", "id", "Hotspot");
        let details = details(&objects, &BTreeMap::from([("/s/1".to_owned(), made)]));
        assert!(details.networks.is_empty());
        assert_eq!(details.wifi_link, None);
        let hotspot = details.hotspot.unwrap();
        assert_eq!(
            (hotspot.name.as_str(), hotspot.active.as_deref()),
            ("den", Some("/c/1"))
        );
        let [first, second] = &details.radios[..] else {
            panic!("{:?}", details.radios);
        };
        assert!(first.access_point && first.two && !first.five);
        assert_eq!(first.client, None);
        // It does not say its bands, and is on something not saved here.
        assert!(!second.access_point && second.two && second.five);
        assert_eq!(second.client.as_deref(), Some("the current network"));
    }

    #[test]
    fn security_and_channels() {
        assert_eq!(security(0, 0, 0), Security::Open);
        assert_eq!(security(1, 0, 0), Security::Unsupported);
        assert_eq!(security(1, 0, KEY_SAE), Security::Wpa3);
        assert_eq!(security(1, 0, KEY_SAE | KEY_PSK), Security::Wpa);
        assert_eq!(security(1, KEY_EAP, 0), Security::Enterprise);
        assert_eq!(security(1, 0, KEY_OWE), Security::Enhanced);
        assert_eq!(channel(2437), Some((6, "2.4 GHz")));
        assert_eq!(channel(5180), Some((36, "5 GHz")));
        assert_eq!(channel(5955), Some((1, "6 GHz")));
        assert_eq!(channel(0), None);
    }
}
