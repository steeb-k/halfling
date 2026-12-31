//! What the lists under the switches hold, and what picking a row means.

use std::time::{Duration, Instant};

use halfling_services::network::{Attempt, Phase, Security, WifiNetwork};
use halfling_services::{bluetooth, network, power_profile};

use super::lists::List;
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
    /// What is no longer there keeps its row, with nothing to press.
    pub keep_gone: bool,
}

/// Brings the rows up to date with `choices`: those already shown stay in
/// their order, new ones come last.
pub fn settle(shown: &mut Vec<Item>, choices: Choices) {
    let mut items = choices.items;
    let before = std::mem::take(shown);
    for old in before {
        if let Some(at) = items.iter().position(|item| item.key == old.key) {
            // Keeps the order of the rest, which are the new ones.
            shown.push(items.remove(at));
        } else if choices.keep_gone {
            shown.push(Item {
                icon: "network-wireless-signal-none-symbolic",
                subtitle: "Out of range".into(),
                current: false,
                enabled: false,
                ..old
            });
        }
    }
    shown.append(&mut items);
}

/// Tells networks apart as the service does: an open one that goes by a
/// protected one's name is another network.
fn key(network: &WifiNetwork) -> String {
    format!("{} {:?}", network.security == Security::Open, network.ssid)
}

/// What to call a network: some have a name nobody can see.
pub fn title(network: &WifiNetwork) -> &str {
    if network.name.trim().is_empty() {
        "Network with a blank name"
    } else {
        &network.name
    }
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
            ..Choices::default()
        };
    }
    // One that only goes by the name of a saved network.
    let impostor = |network: &WifiNetwork| {
        let named = |other: &&WifiNetwork| other.name.trim() == network.name.trim();
        network.saved.is_none()
            && details
                .networks
                .iter()
                .filter(named)
                .any(|other| other.saved.is_some())
    };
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
            let warning = if impostor(network) {
                "Not your saved network · "
            } else {
                ""
            };
            Item {
                key: key(network),
                icon,
                title: title(network).into(),
                subtitle: if network.phase == Some(Phase::Connecting) {
                    state.into()
                } else {
                    format!("{warning}{state} · {strength}")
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
        // Weak ones come and go with every scan, and would have the others
        // jump about under a finger.
        keep_gone: true,
    }
}

/// What to do at each tick of the timer that looks for networks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rescan {
    /// Nobody is looking at the list any more.
    Stop,
    /// There is nothing to be found, or it would be in the way.
    Wait,
    Scan,
}

pub fn rescan(open: Option<List>, snapshot: &network::Snapshot) -> Rescan {
    if open != Some(List::Networks) {
        Rescan::Stop
    } else if !snapshot.details.wifi_enabled
        || !snapshot.details.wifi_allowed
        || matches!(snapshot.attempt, Attempt::Connecting(_))
    {
        Rescan::Wait
    } else {
        Rescan::Scan
    }
}

/// Whether a press on a network is the second half of a double click, which
/// would call off what the first one began.
pub fn double_press(last: Option<Instant>, now: Instant) -> bool {
    last.is_some_and(|last| now.duration_since(last) < Duration::from_millis(400))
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

/// The network `picked` a while ago, as it is now that its password has been
/// typed; or why that must not be sent. The object the access point had then
/// may stand for another one by now.
pub fn still_there(
    snapshot: &network::Snapshot,
    picked: &WifiNetwork,
) -> Result<WifiNetwork, &'static str> {
    let details = &snapshot.details;
    if !details.wifi_enabled || !details.wifi_allowed {
        return Err("Wi-Fi is off");
    }
    let found = details
        .networks
        .iter()
        .find(|network| key(network) == key(picked) && network.access_point.is_some())
        .ok_or("The network is out of range")?;
    // Also the weaker WPA2 where it was WPA3: a password meant for that is not
    // to be tried on it unasked.
    if found.security != picked.security {
        return Err("The network's security has changed. Cancel and pick it again");
    }
    Ok(found.clone())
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
            ..Choices::default()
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
        keep_gone: false,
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
        let choices = |keys: &[&str], keep_gone| Choices {
            items: keys.iter().map(|key| item(key)).collect(),
            keep_gone,
            ..Choices::default()
        };
        let rows = |shown: &[Item]| -> Vec<(String, bool)> {
            shown.iter().map(|i| (i.key.clone(), i.enabled)).collect()
        };
        let row = |key: &str, there| (key.to_owned(), there);

        let mut shown = Vec::new();
        settle(&mut shown, choices(&["a", "b", "c"], false));
        settle(&mut shown, choices(&["d", "c", "e", "a"], false));
        assert_eq!(
            rows(&shown),
            [
                row("a", true),
                row("c", true),
                row("d", true),
                row("e", true)
            ]
        );

        // A network that goes leaves its row, and comes back to it.
        settle(&mut shown, choices(&["f", "e", "a"], true));
        assert_eq!(
            rows(&shown),
            [
                row("a", true),
                row("c", false),
                row("d", false),
                row("e", true),
                row("f", true)
            ]
        );
        assert_eq!(shown[1].subtitle, "Out of range");
        settle(&mut shown, choices(&["c"], true));
        assert_eq!(rows(&shown)[1], row("c", true));
        // Wi-Fi is turned off.
        settle(&mut shown, choices(&[], false));
        assert!(shown.is_empty());
    }

    #[test]
    fn a_password_only_goes_to_the_network_it_was_typed_for() {
        let mut picked = wifi("home", Security::Wpa3, false);
        picked.access_point = Some("/ap/3".into());
        let with = |networks| still_there(&around(networks), &picked);

        // NetworkManager restarted and counts its access points anew.
        let mut other = wifi("other", Security::Wpa3, false);
        other.access_point = Some("/ap/3".into());
        let mut same = picked.clone();
        same.access_point = Some("/ap/1".into());
        let now = with(vec![other.clone(), same.clone()]).unwrap();
        assert_eq!(now.access_point.as_deref(), Some("/ap/1"));

        assert!(with(vec![other]).unwrap_err().contains("out of range"));
        // Gone, but saved meanwhile.
        let mut far = same.clone();
        far.access_point = None;
        assert!(with(vec![far]).is_err());
        for security in [Security::Open, Security::Wpa, Security::Enterprise] {
            let mut changed = same.clone();
            changed.security = security;
            assert!(with(vec![changed]).is_err(), "{security:?}");
        }
        let mut off = around(vec![same]);
        off.details.wifi_enabled = false;
        assert_eq!(still_there(&off, &picked), Err("Wi-Fi is off"));
    }

    #[test]
    fn hostile_names_are_other_rows_and_said_to_be() {
        let mut fake = wifi("home", Security::Wpa, false);
        fake.ssid = b"home ".to_vec();
        fake.name = "home ".into();
        let mut blank = wifi("   ", Security::Wpa, false);
        blank.ssid = b"   ".to_vec();
        let snapshot = around(vec![
            wifi("home", Security::Wpa, true),
            wifi("home", Security::Open, false),
            fake,
            blank,
            wifi("<b>x</b>", Security::Open, false),
        ]);
        let items = networks(&snapshot).items;
        let said: Vec<_> = items.iter().map(|i| i.subtitle.as_str()).collect();
        assert_eq!(
            said,
            [
                "Saved · Strong",
                "Not your saved network · Open · Strong",
                "Not your saved network · WPA2 · Strong",
                "WPA2 · Strong",
                "Open · Strong",
            ]
        );
        assert_eq!(items[3].title, "Network with a blank name");
        // Shown as it is: labels take no markup.
        assert_eq!(items[4].title, "<b>x</b>");
        let mut keys: Vec<_> = items.iter().map(|i| &i.key).collect();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), 5);
    }

    #[test]
    fn networks_are_looked_for_only_while_somebody_looks() {
        let mut snapshot = around(vec![]);
        // Ten seconds a step: the list, Wi-Fi, an attempt.
        let open = Some(List::Networks);
        let connecting = || Attempt::Connecting("home".into());
        let steps = [
            (open, true, Attempt::None, Rescan::Scan),
            (open, true, connecting(), Rescan::Wait),
            (open, false, Attempt::None, Rescan::Wait),
            (open, true, Attempt::None, Rescan::Scan),
            (Some(List::Devices), true, Attempt::None, Rescan::Stop),
            (None, true, Attempt::None, Rescan::Stop),
        ];
        for (list, enabled, attempt, expected) in steps {
            snapshot.details.wifi_enabled = enabled;
            snapshot.attempt = attempt;
            assert_eq!(rescan(list, &snapshot), expected);
        }
    }

    #[test]
    fn a_double_click_connects_and_does_not_cancel() {
        let start = Instant::now();
        let later = |ms| start + Duration::from_millis(ms);
        assert!(!double_press(None, start));
        assert!(double_press(Some(start), later(150)));
        assert!(!double_press(Some(start), later(1000)));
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
