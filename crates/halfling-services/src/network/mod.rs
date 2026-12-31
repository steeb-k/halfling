//! What NetworkManager is connected to, over D-Bus, and what the Network page
//! does with it.

mod agent;
mod control;
pub mod hotspot;
mod model;
mod profile;
pub mod wireguard;

use std::cell::{OnceCell, RefCell};
use std::rc::Rc;
use std::time::Instant;

pub use agent::{SecretKind, SecretRequest};
pub use control::Attempt;
use control::Control;
use glib::Variant;
use glib::variant::{ObjectPath, ToVariant};
pub use halfling_ipc::state::{Network as State, NetworkKind as Kind};
pub use model::{
    Addresses, Details, Link, Phase, Saved, SavedKind, WifiNetwork, Wired, WiredState, channel,
};
pub use profile::{
    Addressing, Credentials, EapMethod, Family, Ip, Mac, Metered, Profile, Security,
    check_credentials,
};

use crate::export::Export;
use crate::objects::{Mirror, Objects};
use crate::pending::{PATIENCE, Pending};
use crate::store::Store;
use crate::{Error, Secret, Subscription, bus, dbus};

/// What to call a network: some have a name nobody can see.
pub fn visible_name(name: &str) -> &str {
    if name.trim().is_empty() {
        "Network with a blank name"
    } else {
        name
    }
}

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
    /// Filled in once a page wants them.
    details: Store<Snapshot>,
    control: OnceCell<Rc<Control>>,
    secrets: Store<Vec<SecretRequest>>,
    agent: OnceCell<(Rc<agent::Agent>, Rc<Export>)>,
    signals: RefCell<Vec<gio::SignalSubscription>>,
}

/// Everything the Network page shows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    pub details: Details,
    pub attempt: Attempt,
    /// What the last change complained of.
    pub error: Option<String>,
}

#[derive(Clone)]
pub struct Network(Rc<Inner>);

impl Default for Network {
    fn default() -> Self {
        Self::new()
    }
}

impl Network {
    pub fn new() -> Self {
        let inner = Rc::new(Inner {
            store: Store::new(),
            mirror: OnceCell::new(),
            wifi_enabled: RefCell::default(),
            details: Store::new(),
            control: OnceCell::new(),
            secrets: Store::new(),
            agent: OnceCell::new(),
            signals: RefCell::default(),
        });
        let weak = Rc::downgrade(&inner);
        inner
            .store
            .set_reader(move || weak.upgrade().map(|inner| read(&inner)).unwrap_or_default());
        let weak = Rc::downgrade(&inner);
        inner.details.set_reader(move || {
            weak.upgrade()
                .map(|inner| snapshot(&inner))
                .unwrap_or_default()
        });
        let weak = Rc::downgrade(&inner);
        inner.secrets.set_reader(move || {
            weak.upgrade()
                .and_then(|inner| inner.agent.get().map(|(agent, _)| agent.requests()))
                .unwrap_or_default()
        });
        let (status, details) = (inner.store.notifier(), inner.details.notifier());
        let mirror = Mirror::new(NAME, ROOT, move || {
            status();
            details();
        });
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

    /// Reads saved connections and follows connection attempts, for the
    /// Network page.
    pub fn watch_details(&self) {
        if self.0.control.get().is_some() {
            return;
        }
        let details = self.0.details.notifier();
        let control = Control::new(Rc::new(bus::System(NAME)), details.clone());
        if self.0.control.set(control).is_err() {
            return;
        }
        let weak = Rc::downgrade(&self.0);
        gio::bus_get(gio::BusType::System, gio::Cancellable::NONE, move |bus| {
            let (Ok(bus), Some(inner)) = (bus, weak.upgrade()) else {
                return;
            };
            let subscribe = |interface: &str, member: &str, weak: std::rc::Weak<Inner>| {
                bus.subscribe_to_signal(
                    Some(NAME),
                    Some(interface),
                    Some(member),
                    None,
                    None,
                    gio::DBusSignalFlags::NONE,
                    move |signal| {
                        let Some(inner) = weak.upgrade() else { return };
                        let Some(control) = inner.control.get() else {
                            return;
                        };
                        if signal.signal_name == "Updated" {
                            control.load(signal.object_path);
                        } else if let Some((new, _, why)) =
                            signal.parameters.get::<(u32, u32, u32)>()
                        {
                            control.device_state(signal.object_path, new, why);
                        } else if let Some((new, why)) = signal.parameters.get::<(u32, u32)>() {
                            control.active_state(signal.object_path, new, why);
                        }
                    },
                )
            };
            let signals = vec![
                subscribe(model::CONNECTION, "Updated", Rc::downgrade(&inner)),
                subscribe(DEVICE, "StateChanged", Rc::downgrade(&inner)),
                subscribe(ACTIVE, "StateChanged", Rc::downgrade(&inner)),
            ];
            inner.signals.replace(signals);
        });
        self.0.details.invalidate();
    }

    pub fn details(&self) -> Snapshot {
        snapshot(&self.0)
    }

    pub fn subscribe_details(&self, callback: impl Fn(&Snapshot) + 'static) -> Subscription {
        self.0.details.subscribe(callback)
    }

    /// Answers NetworkManager when it needs a password, for as long as the
    /// process lives. `can_ask` says whether a person can be asked now.
    pub fn serve_secrets(&self, identifier: &'static str, can_ask: impl Fn() -> bool + 'static) {
        if self.0.agent.get().is_some() {
            return;
        }
        let secrets = self.0.secrets.notifier();
        let agent = agent::Agent::new(can_ask, secrets);
        let handled = agent.clone();
        let export = Export::new(
            NAME,
            agent::PATH,
            agent::INTERFACE,
            agent::INTERFACE_NAME,
            Rc::new(
                move |method, arguments, invocation: gio::DBusMethodInvocation| {
                    handled.call(
                        method,
                        &arguments,
                        Box::new(move |result| match result {
                            Ok(value) => invocation.return_value(Some(&value)),
                            Err(name) => invocation.return_dbus_error(name, "no secrets given"),
                        }),
                    );
                },
            ),
            Rc::new({
                let agent = agent.clone();
                move |bus: &gio::DBusConnection| {
                    // Whatever an earlier daemon asked is moot.
                    agent.forget();
                    bus.call(
                        Some(NAME),
                        "/org/freedesktop/NetworkManager/AgentManager",
                        "org.freedesktop.NetworkManager.AgentManager",
                        "Register",
                        Some(&agent::registration(identifier)),
                        None,
                        gio::DBusCallFlags::NONE,
                        -1,
                        gio::Cancellable::NONE,
                        |result| {
                            if let Err(error) = result {
                                log::warn!("cannot be NetworkManager's secret agent: {error}");
                            }
                        },
                    );
                }
            }),
        );
        let _ = self.0.agent.set((agent, export));
    }

    pub fn secret_requests(&self) -> Vec<SecretRequest> {
        self.0.secrets.get()
    }

    pub fn subscribe_secrets(
        &self,
        callback: impl Fn(&Vec<SecretRequest>) + 'static,
    ) -> Subscription {
        self.0.secrets.subscribe(callback)
    }

    /// What was typed for a request, or `None` to decline it.
    pub fn answer_secret(&self, id: u64, typed: Option<Secret>) {
        if let Some((agent, _)) = self.0.agent.get() {
            agent.answer(id, typed);
        }
    }

    /// The page's actions need [`Self::watch_details`] first.
    fn control(&self) -> Result<&Rc<Control>, Error> {
        self.0
            .control
            .get()
            .filter(|_| {
                self.0
                    .mirror
                    .get()
                    .is_some_and(|m| m.read(|_| ()).is_some())
            })
            .ok_or(Error::Unavailable("NetworkManager is not running"))
    }

    fn wifi_device(&self) -> Result<String, Error> {
        self.details()
            .details
            .wifi_device
            .ok_or(Error::Unavailable(NO_WIFI))
    }

    /// Looks for networks again.
    pub fn scan(&self) {
        if let (Ok(control), Ok(device)) = (self.control(), self.wifi_device()) {
            control.scan(&device);
        }
    }

    /// Connects to a network in the list, with what was typed if it is new.
    pub fn connect(&self, network: &WifiNetwork, credentials: &Credentials) -> Result<(), Error> {
        let control = self.control()?;
        let device = self.wifi_device()?;
        let access_point = network.access_point.as_deref().unwrap_or("/");
        match &network.saved {
            Some(connection) => {
                control.activate(connection, &device, access_point);
                Ok(())
            }
            None => control
                .connect_new(
                    &network.name,
                    &device,
                    access_point,
                    network.security,
                    credentials,
                    Some(&network.ssid),
                )
                .map_err(Error::Invalid),
        }
    }

    pub fn connect_hidden(
        &self,
        name: &str,
        security: Security,
        credentials: &Credentials,
    ) -> Result<(), Error> {
        let control = self.control()?;
        let device = self.wifi_device()?;
        control
            .connect_new(name, &device, "/", security, credentials, None)
            .map_err(Error::Invalid)
    }

    /// Brings a saved connection up: a VPN, or a wired one.
    pub fn activate(&self, connection: &str) -> Result<(), Error> {
        self.control()?.activate(connection, "/", "/");
        Ok(())
    }

    pub fn deactivate(&self, active: &str) -> Result<(), Error> {
        self.control()?.deactivate(active);
        Ok(())
    }

    /// Gives up on the connection being made.
    pub fn cancel_connect(&self) {
        if let Some(control) = self.0.control.get() {
            control.cancel();
        }
    }

    pub fn dismiss_error(&self) {
        if let Some(control) = self.0.control.get() {
            control.dismiss();
        }
    }

    pub fn forget(&self, connection: &str) -> Result<(), Error> {
        self.control()?.delete(connection);
        Ok(())
    }

    /// Changes a saved connection; `reconnect` if it is in use and the change
    /// only takes hold on connecting.
    pub fn edit(
        &self,
        connection: &str,
        reconnect: bool,
        change: impl FnOnce(&mut Profile) -> Result<(), String>,
    ) -> Result<(), Error> {
        self.control()?
            .edit(connection, reconnect, change)
            .map_err(Error::Invalid)
    }

    /// Saves a connection read from a WireGuard file.
    pub fn import(&self, import: &wireguard::Import) -> Result<(), Error> {
        self.control()?.add(&import.profile);
        Ok(())
    }

    /// Starts the hotspot on `device`, making or changing it as `settings`
    /// say. Whether this leaves a network is for the caller to have asked:
    /// see [`hotspot::plan`].
    pub fn start_hotspot(&self, device: &str, settings: &hotspot::Settings) -> Result<(), Error> {
        let details = self.details().details;
        let radio = details.radios.iter().find(|radio| radio.device == device);
        let interface = radio.map_or("", |radio| radio.interface.as_str());
        let control = self.control()?;
        match details.hotspot {
            Some(saved) => control.saved_hotspot(&saved.connection, device, interface, settings),
            None => control.new_hotspot(device, settings),
        }
        .map_err(Error::Invalid)
    }

    /// The saved password of a Wi-Fi connection, when the person asks to see
    /// it.
    pub fn password(
        &self,
        connection: &str,
        done: impl FnOnce(Result<Secret, String>) + 'static,
    ) -> Result<(), Error> {
        self.control()?.password(connection, done);
        Ok(())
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
        self.0.details.invalidate();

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

fn snapshot(inner: &Rc<Inner>) -> Snapshot {
    let Some(control) = inner.control.get() else {
        return Snapshot::default();
    };
    let Some(mirror) = inner.mirror.get() else {
        return Snapshot::default();
    };
    let connections = mirror
        .read(|objects| {
            objects
                .with(model::CONNECTION)
                .map(|(path, _)| path.to_owned())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    control.follow(&connections);
    let mut details = mirror
        .read(|objects| model::details(objects, &control.profiles()))
        .unwrap_or_default();
    if details.wifi_present {
        details.wifi_enabled = inner.wifi_enabled.borrow_mut().resolve(
            details.wifi_enabled,
            Instant::now(),
            |a, b| a == b,
        );
    }
    Snapshot {
        details,
        attempt: control.attempt(),
        error: control.error(),
    }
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
            state.wifi_name = Some(crate::plain(&String::from_utf8_lossy(&name)));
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
