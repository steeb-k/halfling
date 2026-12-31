//! What the lists under the switches hold, and what picking a row means.

use halfling_services::network::{Attempt, Phase, Security, WifiNetwork};
use halfling_services::{bluetooth, network, power_profile};

use super::model::profile;

/// A row: something to switch to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub key: String,
    pub icon: &'static str,
    pub title: String,
    pub subtitle: String,
    /// In use now.
    pub current: bool,
    /// Pressing it does something.
    pub enabled: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Choices {
    pub error: Option<String>,
    /// Said where there are no rows.
    pub note: Option<String>,
    pub items: Vec<Item>,
}

/// Puts `items` in the order they have been shown in, new ones last, and
/// remembers it.
pub fn settle(order: &mut Vec<String>, mut items: Vec<Item>) -> Vec<Item> {
    let place = |key: &String| order.iter().position(|known| known == key);
    // Stable: the new ones keep the order they came in.
    items.sort_by_key(|item| place(&item.key).unwrap_or(usize::MAX));
    *order = items.iter().map(|item| item.key.clone()).collect();
    items
}

/// Tells networks apart as the service does: an open one that goes by a
/// protected one's name is another network.
fn key(network: &WifiNetwork) -> String {
    format!("{} {:?}", network.security == Security::Open, network.ssid)
}

fn signal(strength: u8) -> (&'static str, &'static str) {
    match strength {
        70.. => ("network-wireless-signal-excellent-symbolic", "Strong"),
        45.. => ("network-wireless-signal-good-symbolic", "Good"),
        20.. => ("network-wireless-signal-ok-symbolic", "Fair"),
        _ => ("network-wireless-signal-weak-symbolic", "Weak"),
    }
}

/// The networks in range.
pub fn networks(snapshot: &network::Snapshot) -> Choices {
    let details = &snapshot.details;
    let error = match &snapshot.attempt {
        Attempt::Failed(name, why) => Some(format!("Could not connect to {name}. {why}")),
        _ => snapshot.error.clone(),
    };
    if !details.wifi_enabled || !details.wifi_allowed {
        let note = if details.wifi_allowed {
            "Wi-Fi is off"
        } else {
            "A hardware switch or key holds Wi-Fi off"
        };
        return Choices {
            error,
            note: Some(note.into()),
            items: Vec::new(),
        };
    }
    let items: Vec<_> = details
        .networks
        .iter()
        .filter(|network| network.strength.is_some() || network.phase.is_some())
        .map(|network| {
            let (icon, strength) = signal(network.strength.unwrap_or_default());
            let supported = network.security != Security::Unsupported || network.saved.is_some();
            let state = match network.phase {
                Some(Phase::Connected) => "Connected",
                Some(Phase::Connecting) => "Connecting · press to cancel",
                None if !supported => "Not supported here yet",
                None if network.saved.is_some() => "Saved",
                None => network.security.describe(),
            };
            Item {
                key: key(network),
                icon,
                title: if network.name.trim().is_empty() {
                    "Network with a blank name".into()
                } else {
                    network.name.clone()
                },
                subtitle: if network.phase == Some(Phase::Connecting) {
                    state.into()
                } else {
                    format!("{state} · {strength}")
                },
                current: network.phase == Some(Phase::Connected),
                enabled: supported && network.phase != Some(Phase::Connected),
            }
        })
        .collect();
    Choices {
        error,
        note: items.is_empty().then(|| "No networks found yet".into()),
        items,
    }
}

/// What pressing a network's row does.
#[derive(Debug, Clone, PartialEq)]
pub enum NetworkPick {
    Nothing,
    /// With nothing to type, or what it needs is saved.
    Connect(WifiNetwork),
    AskPassword(WifiNetwork),
    /// More is needed than a password: the Network page asks for it.
    Settings,
    /// Give up on the attempt being made.
    Cancel,
    /// The same, for one that was not begun here.
    Deactivate(String),
}

pub fn pick_network(snapshot: &network::Snapshot, picked: &str) -> NetworkPick {
    let networks = &snapshot.details.networks;
    let Some(network) = networks.iter().find(|n| key(n) == picked) else {
        return NetworkPick::Nothing;
    };
    match (network.phase, network.security) {
        (Some(Phase::Connected), _) => NetworkPick::Nothing,
        (Some(Phase::Connecting), _) if matches!(snapshot.attempt, Attempt::Connecting(_)) => {
            NetworkPick::Cancel
        }
        (Some(Phase::Connecting), _) => snapshot
            .details
            .saved
            .iter()
            .find(|saved| Some(&saved.path) == network.saved.as_ref())
            .and_then(|saved| saved.active.as_ref())
            .map_or(NetworkPick::Nothing, |(active, _)| {
                NetworkPick::Deactivate(active.clone())
            }),
        _ if network.saved.is_some() => NetworkPick::Connect(network.clone()),
        (_, Security::Enterprise) => NetworkPick::Settings,
        (_, Security::Unsupported) => NetworkPick::Nothing,
        (_, security) if security.needs_password() => NetworkPick::AskPassword(network.clone()),
        _ => NetworkPick::Connect(network.clone()),
    }
}

/// The paired devices.
pub fn devices(snapshot: &bluetooth::Snapshot) -> Choices {
    let error = snapshot.error.clone();
    let powered = |path: &str| {
        let adapter = snapshot.adapters.iter().find(|a| a.path == path);
        adapter.is_some_and(|a| a.powered)
    };
    if !snapshot.adapters.iter().any(|a| a.powered) {
        return Choices {
            error,
            note: Some("Bluetooth is off".into()),
            items: Vec::new(),
        };
    }
    let items: Vec<_> = snapshot
        .devices
        .iter()
        .filter(|device| device.paired && powered(&device.adapter))
        .map(|device| {
            let busy = snapshot.busy.contains(&device.path);
            let state = match (device.connected, busy) {
                (false, false) => "Not connected",
                (false, true) => "Connecting",
                (true, false) => "Connected",
                (true, true) => "Disconnecting",
            };
            let battery = device.battery.filter(|_| device.connected);
            Item {
                key: device.path.clone(),
                icon: "bluetooth-active-symbolic",
                title: device.alias.clone(),
                subtitle: battery.map_or_else(
                    || state.to_owned(),
                    |level| format!("{state} · Battery {level}%"),
                ),
                current: device.connected,
                enabled: !busy,
            }
        })
        .collect();
    Choices {
        error,
        note: items
            .is_empty()
            .then(|| "No paired devices. Pair one in Settings.".into()),
        items,
    }
}

/// The most powerful first.
pub fn power_modes(state: &power_profile::State) -> Choices {
    let items = state.profiles.iter().rev().map(|name| {
        let (icon, title) = profile(name);
        Item {
            key: name.clone(),
            icon,
            title: title.into(),
            subtitle: String::new(),
            current: state.active.as_ref() == Some(name),
            enabled: true,
        }
    });
    Choices {
        items: items.collect(),
        ..Choices::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wifi(name: &str, security: Security, saved: bool) -> WifiNetwork {
        WifiNetwork {
            ssid: name.into(),
            name: name.into(),
            strength: Some(80),
            security,
            saved: saved.then(|| format!("/{name}")),
            phase: None,
            access_point: None,
        }
    }

    fn around(networks: Vec<WifiNetwork>) -> network::Snapshot {
        let mut snapshot = network::Snapshot::default();
        snapshot.details.wifi_enabled = true;
        snapshot.details.wifi_allowed = true;
        snapshot.details.networks = networks;
        snapshot
    }

    #[test]
    fn picking_a_network_asks_only_for_what_is_missing() {
        let mut snapshot = around(vec![
            wifi("home", Security::Wpa, true),
            wifi("cafe", Security::Open, false),
            wifi("new", Security::Wpa3, false),
            wifi("work", Security::Enterprise, false),
            wifi("old", Security::Unsupported, false),
        ]);
        let keys: Vec<_> = snapshot.details.networks.iter().map(key).collect();
        let named = |at: usize| snapshot.details.networks[at].clone();
        let expected = [
            NetworkPick::Connect(named(0)),
            NetworkPick::Connect(named(1)),
            NetworkPick::AskPassword(named(2)),
            NetworkPick::Settings,
            NetworkPick::Nothing,
        ];
        for (key, expected) in keys.iter().zip(expected) {
            assert_eq!(pick_network(&snapshot, key), expected);
        }
        assert_eq!(pick_network(&snapshot, "gone"), NetworkPick::Nothing);

        snapshot.details.networks[0].phase = Some(Phase::Connected);
        assert_eq!(pick_network(&snapshot, &keys[0]), NetworkPick::Nothing);
        snapshot.details.networks[0].phase = Some(Phase::Connecting);
        snapshot.attempt = Attempt::Connecting("home".into());
        assert_eq!(pick_network(&snapshot, &keys[0]), NetworkPick::Cancel);
    }

    #[test]
    fn an_open_network_with_a_known_name_is_another_row() {
        let snapshot = around(vec![
            wifi("home", Security::Wpa, true),
            wifi("home", Security::Open, false),
        ]);
        let items = networks(&snapshot).items;
        assert_ne!(items[0].key, items[1].key);
    }

    #[test]
    fn networks_out_of_range_are_left_to_settings() {
        let mut far = wifi("far", Security::Wpa, true);
        far.strength = None;
        let mut snapshot = around(vec![far]);
        let shown = networks(&snapshot);
        assert!(shown.items.is_empty() && shown.note.is_some());
        snapshot.details.wifi_enabled = false;
        assert_eq!(networks(&snapshot).note.as_deref(), Some("Wi-Fi is off"));
    }

    #[test]
    fn rows_keep_their_places_while_the_list_is_open() {
        let item = |key: &str| Item {
            key: key.into(),
            icon: "",
            title: String::new(),
            subtitle: String::new(),
            current: false,
            enabled: true,
        };
        let mut order = Vec::new();
        settle(&mut order, vec![item("a"), item("b"), item("c")]);
        settle(&mut order, vec![item("d"), item("c"), item("e"), item("a")]);
        assert_eq!(order, ["a", "c", "d", "e"]);
    }

    #[test]
    fn the_mode_in_use_is_marked() {
        let state = power_profile::State {
            available: true,
            active: Some("balanced".into()),
            profiles: vec!["power-saver".into(), "balanced".into()],
        };
        let items = power_modes(&state).items;
        let shown: Vec<_> = items
            .iter()
            .map(|item| (item.title.as_str(), item.current))
            .collect();
        assert_eq!(shown, [("Balanced", true), ("Power Saver", false)]);
    }
}
