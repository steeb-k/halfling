//! What NetworkManager is connected to, over D-Bus.

use std::cell::{OnceCell, RefCell};
use std::rc::Rc;
use std::time::Instant;

use glib::Variant;
use glib::variant::{ObjectPath, ToVariant};
pub use halfling_ipc::state::{Network as State, NetworkKind as Kind};

use crate::objects::{Mirror, Objects};
use crate::pending::{PATIENCE, Pending};
use crate::store::Store;
use crate::{Error, Subscription, dbus};

const NAME: &str = "org.freedesktop.NetworkManager";
const PATH: &str = "/org/freedesktop/NetworkManager";
/// Where its object manager is.
const ROOT: &str = "/org/freedesktop";
const DEVICE: &str = "org.freedesktop.NetworkManager.Device";
const WIRELESS: &str = "org.freedesktop.NetworkManager.Device.Wireless";
const ACCESS_POINT: &str = "org.freedesktop.NetworkManager.AccessPoint";
const ACTIVE: &str = "org.freedesktop.NetworkManager.Connection.Active";
const NO_WIFI: &str = "no Wi-Fi device";

// NetworkManager's numbers, from its D-Bus interface.
const STATE_CONNECTING: u32 = 40;
/// Local, site-wide and global connectivity.
const STATES_CONNECTED: [u32; 3] = [50, 60, 70];
const DEVICE_ETHERNET: u32 = 1;
const DEVICE_WIFI: u32 = 2;
const ACTIVE_ACTIVATED: u32 = 2;

struct Inner {
    store: Store<State>,
    mirror: OnceCell<Mirror>,
    wifi_enabled: RefCell<Pending<bool>>,
}

#[derive(Clone)]
pub struct Network(Rc<Inner>);

impl Network {
    pub(crate) fn new() -> Self {
        let inner = Rc::new(Inner {
            store: Store::new(),
            mirror: OnceCell::new(),
            wifi_enabled: RefCell::default(),
        });
        let weak = Rc::downgrade(&inner);
        inner
            .store
            .set_reader(move || weak.upgrade().map(|inner| read(&inner)).unwrap_or_default());
        let mirror = Mirror::new(NAME, ROOT, inner.store.notifier());
        // The cell is still empty.
        let _ = inner.mirror.set(mirror);
        Self(inner)
    }

    pub fn state(&self) -> State {
        self.0.store.get()
    }

    pub fn subscribe(&self, callback: impl Fn(&State) + 'static) -> Subscription {
        self.0.store.subscribe(callback)
    }

    /// Turns the Wi-Fi radio on or off.
    pub fn set_wifi_enabled(&self, enabled: bool) -> Result<(), Error> {
        let mut state = self.state();
        if !state.wifi_present {
            return Err(Error::Unavailable(NO_WIFI));
        }
        self.0
            .wifi_enabled
            .borrow_mut()
            .set(enabled, Instant::now());
        state.wifi_enabled = enabled;
        self.0.store.publish(state);

        let store = self.0.store.clone();
        let weak = Rc::downgrade(&self.0);
        dbus::call_system(
            NAME,
            PATH,
            "org.freedesktop.DBus.Properties",
            "Set",
            set_parameters(enabled),
            move |result| {
                if let Err(error) = result {
                    log::warn!("cannot switch Wi-Fi: {error}");
                    if let Some(inner) = weak.upgrade() {
                        inner.wifi_enabled.borrow_mut().clear();
                    }
                    store.refresh();
                }
            },
        );
        self.0.store.refresh_after(PATIENCE);
        Ok(())
    }
}

/// The arguments of `org.freedesktop.DBus.Properties.Set`.
fn set_parameters(enabled: bool) -> Variant {
    (NAME, "WirelessEnabled", enabled.to_variant()).to_variant()
}

fn read(inner: &Inner) -> State {
    let Some(mut state) = inner.mirror.get().and_then(|mirror| mirror.read(parse)) else {
        return State::default();
    };
    if state.wifi_present {
        state.wifi_enabled =
            inner
                .wifi_enabled
                .borrow_mut()
                .resolve(state.wifi_enabled, Instant::now(), |a, b| a == b);
    }
    state
}

/// The state, from what NetworkManager publishes.
fn parse(objects: &Objects) -> State {
    // Without its main object there is nothing to say.
    if objects.interface(PATH, NAME).is_none() {
        return State::default();
    }
    let number = |name| objects.property::<u32>(PATH, NAME, name);
    let overall = number("State").unwrap_or_default();
    let mut state = State {
        available: true,
        connected: STATES_CONNECTED.contains(&overall),
        connecting: overall == STATE_CONNECTING,
        primary: primary(objects),
        ..State::default()
    };

    let mut wifi_connected = false;
    if let Some(wifi) = device(objects, DEVICE_WIFI) {
        state.wifi_present = true;
        state.wifi_enabled = objects
            .property(PATH, NAME, "WirelessEnabled")
            .unwrap_or_default();
        let access_point = linked(objects, wifi, WIRELESS, "ActiveAccessPoint");
        // One without a name yet, or a hidden one, counts as none.
        if let Some((path, name)) = access_point.and_then(|path| {
            let name = objects.property::<Vec<u8>>(&path, ACCESS_POINT, "Ssid")?;
            (!name.is_empty()).then_some((path, name))
        }) {
            state.wifi_name = Some(String::from_utf8_lossy(&name).into_owned());
            state.wifi_strength = objects.property(&path, ACCESS_POINT, "Strength");
        }
        wifi_connected = activated(objects, wifi);
    }
    let wired_connected =
        device(objects, DEVICE_ETHERNET).is_some_and(|wired| activated(objects, wired));
    // A VPN as the default route is neither; show what carries it.
    if state.connected && state.primary == Kind::None {
        if wired_connected {
            state.primary = Kind::Wired;
        } else if wifi_connected {
            state.primary = Kind::Wifi;
        }
    }
    state
}

/// The object another object's property points to. NetworkManager says `/`
/// for none.
fn linked(objects: &Objects, path: &str, interface: &str, name: &str) -> Option<String> {
    let target = objects.property::<ObjectPath>(path, interface, name)?;
    (target.as_str() != "/").then(|| target.as_str().to_owned())
}

/// What the default route goes over, or failing that the connection being
/// made.
fn primary(objects: &Objects) -> Kind {
    let kind = linked(objects, PATH, NAME, "PrimaryConnection")
        .or_else(|| linked(objects, PATH, NAME, "ActivatingConnection"))
        .and_then(|path| objects.property::<String>(&path, ACTIVE, "Type"));
    match kind.as_deref() {
        Some("802-3-ethernet") => Kind::Wired,
        Some("802-11-wireless") => Kind::Wifi,
        _ => Kind::None,
    }
}

/// The device of a type that stands for all of them: the first with a
/// connection, or else the first.
fn device(objects: &Objects, kind: u32) -> Option<&str> {
    let listed = objects
        .interface(PATH, NAME)?
        .get("Devices")?
        .get::<Vec<ObjectPath>>()?;
    let of_kind: Vec<&str> = listed
        .iter()
        .filter_map(|path| {
            objects
                .with(DEVICE)
                .find(|(known, _)| *known == path.as_str())
        })
        .filter(|(_, device)| device.get("DeviceType").and_then(Variant::get::<u32>) == Some(kind))
        .map(|(path, _)| path)
        .collect();
    of_kind
        .iter()
        .find(|path| linked(objects, path, DEVICE, "ActiveConnection").is_some())
        .or_else(|| of_kind.first())
        .copied()
}

/// Whether the device's connection is up.
fn activated(objects: &Objects, device: &str) -> bool {
    linked(objects, device, DEVICE, "ActiveConnection")
        .and_then(|path| objects.property::<u32>(&path, ACTIVE, "State"))
        == Some(ACTIVE_ACTIVATED)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::objects::tests::{arguments, managed};

    /// A machine with a cable and a Wi-Fi card.
    fn machine(manager: &str, more: &str) -> Objects {
        let comma = if more.is_empty() { "" } else { "," };
        managed(&format!(
            "{{objectpath '/org/freedesktop/NetworkManager': \
                 {{'org.freedesktop.NetworkManager': {manager}}}{comma} \
               {more}}}"
        ))
    }

    const WIFI_AND_WIRED: &str = "\
        objectpath '/d/eth': {'org.freedesktop.NetworkManager.Device': \
            {'DeviceType': <uint32 1>, 'ActiveConnection': <objectpath '/'>}}, \
        objectpath '/d/wlan': {'org.freedesktop.NetworkManager.Device': \
            {'DeviceType': <uint32 2>, 'ActiveConnection': <objectpath '/c/1'>}, \
          'org.freedesktop.NetworkManager.Device.Wireless': \
            {'ActiveAccessPoint': <objectpath '/ap/1'>}}, \
        objectpath '/ap/1': {'org.freedesktop.NetworkManager.AccessPoint': \
            {'Ssid': <[byte 0x68, 0x6f, 0x6d, 0x65]>, 'Strength': <byte 0x3c>}}, \
        objectpath '/c/1': {'org.freedesktop.NetworkManager.Connection.Active': \
            {'Type': <'802-11-wireless'>, 'State': <uint32 2>}}";

    const DEVICES: &str = "'Devices': <[objectpath '/d/eth', '/d/wlan']>";

    #[test]
    fn a_wifi_connection() {
        let objects = machine(
            &format!(
                "{{'State': <uint32 70>, 'WirelessEnabled': <true>, {DEVICES}, \
                  'PrimaryConnection': <objectpath '/c/1'>}}"
            ),
            WIFI_AND_WIRED,
        );
        assert_eq!(
            parse(&objects),
            State {
                available: true,
                primary: Kind::Wifi,
                connected: true,
                connecting: false,
                wifi_present: true,
                wifi_enabled: true,
                wifi_name: Some("home".into()),
                wifi_strength: Some(60),
            }
        );
    }

    #[test]
    fn a_vpn_shows_what_carries_it_and_connecting_what_is_being_made() {
        let vpn = format!(
            "{WIFI_AND_WIRED}, objectpath '/c/vpn': \
             {{'org.freedesktop.NetworkManager.Connection.Active': {{'Type': <'vpn'>}}}}"
        );
        let objects = machine(
            &format!(
                "{{'State': <uint32 70>, {DEVICES}, 'PrimaryConnection': <objectpath '/c/vpn'>}}"
            ),
            &vpn,
        );
        assert_eq!(parse(&objects).primary, Kind::Wifi);

        let objects = machine(
            &format!(
                "{{'State': <uint32 40>, {DEVICES}, 'PrimaryConnection': <objectpath '/'>, \
                  'ActivatingConnection': <objectpath '/c/1'>}}"
            ),
            WIFI_AND_WIRED,
        );
        let state = parse(&objects);
        assert_eq!(
            (state.primary, state.connected, state.connecting),
            (Kind::Wifi, false, true)
        );
    }

    #[test]
    fn the_device_with_a_connection_stands_for_its_kind() {
        let objects = machine(
            "{'Devices': <[objectpath '/d/a', '/d/b']>}",
            "objectpath '/d/a': {'org.freedesktop.NetworkManager.Device': \
                 {'DeviceType': <uint32 1>, 'ActiveConnection': <objectpath '/'>}}, \
             objectpath '/d/b': {'org.freedesktop.NetworkManager.Device': \
                 {'DeviceType': <uint32 1>, 'ActiveConnection': <objectpath '/c'>}}",
        );
        assert_eq!(device(&objects, DEVICE_ETHERNET), Some("/d/b"));
        assert_eq!(device(&objects, DEVICE_WIFI), None);
    }

    #[test]
    fn no_wifi_device_and_no_access_point() {
        let objects = machine("{'State': <uint32 20>, 'WirelessEnabled': <true>}", "");
        assert_eq!(
            parse(&objects),
            State {
                available: true,
                ..State::default()
            }
        );
        assert_eq!(parse(&Objects::default()), State::default());

        // A radio that is off has no access point.
        let mut objects = machine(&format!("{{{DEVICES}}}"), WIFI_AND_WIRED);
        objects.changed(
            "/d/wlan",
            &arguments(
                "('org.freedesktop.NetworkManager.Device.Wireless', \
                  {'ActiveAccessPoint': <objectpath '/'>}, @as [])",
            ),
        );
        let state = parse(&objects);
        assert!(state.wifi_present && !state.wifi_enabled);
        assert_eq!((state.wifi_name, state.wifi_strength), (None, None));
    }

    #[test]
    fn wifi_is_switched_with_a_boolean_property() {
        let parameters = set_parameters(true);
        assert_eq!(parameters.type_().as_str(), "(ssv)");
    }
}
