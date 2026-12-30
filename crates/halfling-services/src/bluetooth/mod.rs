//! The Bluetooth adapter and its devices, from BlueZ over D-Bus.

mod agent;
mod control;

use std::cell::{OnceCell, RefCell};
use std::rc::Rc;
use std::time::Instant;

pub use agent::{Answer, Ask, PairingRequest};
use control::Control;
use glib::Variant;
use glib::variant::ToVariant;
pub use halfling_ipc::state::Bluetooth as State;

use crate::export::Export;
use crate::objects::{Mirror, Objects, Properties};
use crate::pending::{PATIENCE, Pending};
use crate::store::Store;
use crate::{Error, Subscription, bus, dbus};

const NAME: &str = "org.bluez";
const ADAPTER: &str = "org.bluez.Adapter1";
const DEVICE: &str = "org.bluez.Device1";
const BATTERY: &str = "org.bluez.Battery1";
const NO_ADAPTER: &str = "no Bluetooth adapter";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Adapter {
    pub path: String,
    pub name: String,
    pub powered: bool,
    pub discoverable: bool,
    /// Seconds; 0 is for ever.
    pub discoverable_timeout: u32,
    pub discovering: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Device {
    pub path: String,
    pub adapter: String,
    /// The alias, which is the name or failing that the address.
    pub alias: String,
    /// It has said what it is called.
    pub named: bool,
    pub address: String,
    /// An icon name of the freedesktop kind, empty if unknown.
    pub icon: String,
    pub paired: bool,
    pub connected: bool,
    pub trusted: bool,
    pub battery: Option<u8>,
}

/// Everything the Bluetooth page shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    /// The service is running.
    pub running: bool,
    pub adapters: Vec<Adapter>,
    /// Paired ones first, then the named, then the rest, each by name.
    pub devices: Vec<Device>,
    pub pairing: Option<String>,
    pub busy: Vec<String>,
    pub error: Option<String>,
}

struct Inner {
    store: Store<State>,
    mirror: OnceCell<Mirror>,
    powered: RefCell<Pending<bool>>,
    details: Store<Snapshot>,
    control: OnceCell<Rc<Control>>,
    requests: Store<Vec<PairingRequest>>,
    agent: OnceCell<(Rc<agent::Agent>, Rc<Export>)>,
}

#[derive(Clone)]
pub struct Bluetooth(Rc<Inner>);

impl Default for Bluetooth {
    fn default() -> Self {
        Self::new()
    }
}

impl Bluetooth {
    pub fn new() -> Self {
        let inner = Rc::new(Inner {
            store: Store::new(),
            mirror: OnceCell::new(),
            powered: RefCell::default(),
            details: Store::new(),
            control: OnceCell::new(),
            requests: Store::new(),
            agent: OnceCell::new(),
        });
        let weak = Rc::downgrade(&inner);
        inner
            .store
            .set_reader(move || weak.upgrade().map(|inner| read(&inner)).unwrap_or_default());
        // Not activated: on a machine without an adapter BlueZ will not start.
        let weak = Rc::downgrade(&inner);
        inner.details.set_reader(move || {
            weak.upgrade()
                .map(|inner| snapshot(&inner))
                .unwrap_or_default()
        });
        let weak = Rc::downgrade(&inner);
        inner.requests.set_reader(move || {
            weak.upgrade()
                .and_then(|inner| inner.agent.get().map(|(agent, _)| agent.requests()))
                .unwrap_or_default()
        });
        let (status, details) = (inner.store.notifier(), inner.details.notifier());
        let shown = Rc::downgrade(&inner);
        let mirror = Mirror::new(NAME, "/", move || {
            status();
            details();
            if let Some(inner) = shown.upgrade() {
                settle_shown(&inner);
            }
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

    /// For the Bluetooth page: what [`Self::details`] and its actions need.
    pub fn watch_details(&self) {
        let details = self.0.details.notifier();
        let control = Control::new(Rc::new(bus::System(NAME)), details);
        let _ = self.0.control.set(control);
        self.0.details.invalidate();
    }

    pub fn details(&self) -> Snapshot {
        snapshot(&self.0)
    }

    pub fn subscribe_details(&self, callback: impl Fn(&Snapshot) + 'static) -> Subscription {
        self.0.details.subscribe(callback)
    }

    /// Answers BlueZ when a pairing needs a person, for as long as the process
    /// lives. With `default`, also for pairings nobody here began.
    pub fn serve_pairing(&self, default: bool, can_ask: impl Fn() -> bool + 'static) {
        if self.0.agent.get().is_some() {
            return;
        }
        let agent = agent::Agent::new(can_ask, self.0.requests.notifier());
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
                            // A tuple of nothing is an empty reply.
                            Ok(value) => invocation.return_value(Some(&value)),
                            Err(name) => invocation.return_dbus_error(name, "not allowed"),
                        }),
                    );
                },
            ),
            Rc::new({
                let agent = agent.clone();
                move |bus: &gio::DBusConnection| {
                    agent.clear(None);
                    register(bus, default);
                }
            }),
        );
        let _ = self.0.agent.set((agent, export));
    }

    pub fn pairing_requests(&self) -> Vec<PairingRequest> {
        self.0.requests.get()
    }

    pub fn subscribe_pairing(
        &self,
        callback: impl Fn(&Vec<PairingRequest>) + 'static,
    ) -> Subscription {
        self.0.requests.subscribe(callback)
    }

    pub fn answer_pairing(&self, id: u64, answer: Answer) -> Result<(), Error> {
        match self.0.agent.get() {
            Some((agent, _)) => agent.answer(id, answer).map_err(Error::Invalid),
            None => Err(Error::Unavailable("no pairing agent")),
        }
    }

    /// The name a device goes by, for a message about it.
    pub fn device_name(&self, path: &str) -> String {
        self.0
            .mirror
            .get()
            .and_then(|m| m.read(|o| o.property::<String>(path, DEVICE, "Alias")))
            .flatten()
            .map_or_else(|| "A device".into(), |name| crate::plain(&name))
    }

    fn control(&self) -> Option<&Rc<Control>> {
        self.0.control.get()
    }

    fn set_adapter(&self, adapter: &str, name: &str, value: Variant) {
        if let Some(control) = self.control() {
            control.set(adapter, ADAPTER, name, value);
        }
    }

    pub fn set_adapter_powered(&self, adapter: &str, on: bool) {
        self.set_adapter(adapter, "Powered", on.to_variant());
    }

    pub fn set_discoverable(&self, adapter: &str, on: bool) {
        self.set_adapter(adapter, "Discoverable", on.to_variant());
    }

    pub fn set_discoverable_timeout(&self, adapter: &str, seconds: u32) {
        self.set_adapter(adapter, "DiscoverableTimeout", seconds.to_variant());
    }

    pub fn set_adapter_name(&self, adapter: &str, name: &str) {
        self.set_adapter(adapter, "Alias", name.to_variant());
    }

    pub fn discover(&self, adapter: &str, on: bool) {
        if let Some(control) = self.control() {
            control.discover(adapter, on);
        }
    }

    pub fn pair(&self, device: &str) {
        if let Some(control) = self.control() {
            control.pair(device);
        }
    }

    pub fn cancel_pairing(&self) {
        let ours = self.control().is_some_and(|c| c.pairing().is_some());
        if let Some(control) = self.control() {
            control.cancel_pairing();
        }
        let Some((agent, _)) = self.0.agent.get() else {
            return;
        };
        // A pairing the other side began has nothing to cancel but the link:
        // only taking the number off the screen would let it go on.
        for request in agent.requests() {
            if !ours && request.ask.is_display() {
                dbus::call_system(
                    NAME,
                    &request.device,
                    DEVICE,
                    "Disconnect",
                    Variant::tuple_from_iter(std::iter::empty::<Variant>()),
                    |result| {
                        if let Err(error) = result {
                            log::warn!("cannot call a pairing off: {error}");
                        }
                    },
                );
            }
        }
        agent.clear(None);
    }

    pub fn connect_device(&self, device: &str, on: bool) {
        if let Some(control) = self.control() {
            control.connect(device, on);
        }
    }

    pub fn set_trusted(&self, device: &str, on: bool) {
        if let Some(control) = self.control() {
            control.set(device, DEVICE, "Trusted", on.to_variant());
        }
    }

    pub fn rename(&self, device: &str, name: &str) {
        if let Some(control) = self.control() {
            control.set(device, DEVICE, "Alias", name.to_variant());
        }
    }

    pub fn forget(&self, adapter: &str, device: &str) {
        if let Some(control) = self.control() {
            control.remove(adapter, device);
        }
    }

    pub fn dismiss_error(&self) {
        if let Some(control) = self.control() {
            control.dismiss();
        }
    }

    /// Powers every adapter on or off.
    pub fn set_powered(&self, powered: bool) -> Result<(), Error> {
        let mut state = self.state();
        let paths = self
            .0
            .mirror
            .get()
            .and_then(|mirror| mirror.read(adapters))
            .unwrap_or_default();
        if !state.available || paths.is_empty() {
            return Err(Error::Unavailable(NO_ADAPTER));
        }
        self.0.powered.borrow_mut().set(powered, Instant::now());
        state.powered = powered;
        self.0.store.publish(state);

        for path in paths {
            let store = self.0.store.clone();
            let weak = Rc::downgrade(&self.0);
            dbus::call_system(
                NAME,
                &path,
                "org.freedesktop.DBus.Properties",
                "Set",
                set_parameters(powered),
                move |result| {
                    if let Err(error) = result {
                        // Blocked by rfkill, for one.
                        log::warn!("cannot switch Bluetooth: {error}");
                        if let Some(inner) = weak.upgrade() {
                            inner.powered.borrow_mut().clear();
                        }
                        store.refresh();
                    }
                },
            );
        }
        self.0.store.refresh_after(PATIENCE);
        Ok(())
    }
}

/// The arguments of `org.freedesktop.DBus.Properties.Set`.
fn set_parameters(powered: bool) -> Variant {
    (ADAPTER, "Powered", powered.to_variant()).to_variant()
}

/// The object paths of the adapters.
fn adapters(objects: &Objects) -> Vec<String> {
    objects
        .with(ADAPTER)
        .map(|(path, _)| path.to_owned())
        .collect()
}

fn read(inner: &Inner) -> State {
    let Some(mut state) = inner.mirror.get().and_then(|mirror| mirror.read(parse)) else {
        return State::default();
    };
    if state.available {
        state.powered =
            inner
                .powered
                .borrow_mut()
                .resolve(state.powered, Instant::now(), |a, b| a == b);
    }
    state
}

fn register(bus: &gio::DBusConnection, default: bool) {
    let Some(arguments) = agent::registration() else {
        return;
    };
    let second = bus.clone();
    let path = Variant::tuple_from_iter([arguments.child_value(0)]);
    bus.call(
        Some(NAME),
        "/org/bluez",
        "org.bluez.AgentManager1",
        "RegisterAgent",
        Some(&arguments),
        None,
        gio::DBusCallFlags::NONE,
        -1,
        gio::Cancellable::NONE,
        move |result| {
            if let Err(error) = result {
                log::warn!("cannot be a pairing agent: {error}");
                return;
            }
            if !default {
                return;
            }
            second.call(
                Some(NAME),
                "/org/bluez",
                "org.bluez.AgentManager1",
                "RequestDefaultAgent",
                Some(&path),
                None,
                gio::DBusCallFlags::NONE,
                -1,
                gio::Cancellable::NONE,
                |result| {
                    if let Err(error) = result {
                        log::warn!("cannot be the default pairing agent: {error}");
                    }
                },
            );
        },
    );
}

/// What was only shown is over once the device is paired.
fn settle_shown(inner: &Inner) {
    let Some((agent, _)) = inner.agent.get() else {
        return;
    };
    for request in agent.requests().iter().filter(|r| r.ask.is_display()) {
        let paired = inner
            .mirror
            .get()
            .and_then(|m| m.read(|o| o.property::<bool>(&request.device, DEVICE, "Paired")))
            .flatten();
        if paired != Some(false) {
            agent.clear(Some(&request.device));
        }
    }
}

fn snapshot(inner: &Inner) -> Snapshot {
    let control = inner.control.get();
    let mut snapshot = inner
        .mirror
        .get()
        .and_then(|mirror| mirror.read(details))
        .unwrap_or_default();
    if let Some(control) = control {
        snapshot.pairing = control.pairing();
        snapshot.busy = control.busy();
        snapshot.error = control.error();
    }
    snapshot
}

fn details(objects: &Objects) -> Snapshot {
    let flag = |p: &Properties, name| p.get(name).and_then(Variant::get::<bool>) == Some(true);
    let text = |p: &Properties, name| {
        p.get(name)
            .and_then(Variant::str)
            .unwrap_or_default()
            .to_owned()
    };
    let adapters: Vec<Adapter> = objects
        .with(ADAPTER)
        .map(|(path, p)| Adapter {
            path: path.to_owned(),
            name: text(p, "Alias"),
            powered: flag(p, "Powered"),
            discoverable: flag(p, "Discoverable"),
            discoverable_timeout: p
                .get("DiscoverableTimeout")
                .and_then(Variant::get::<u32>)
                .unwrap_or_default(),
            discovering: flag(p, "Discovering"),
        })
        .collect();
    let mut devices: Vec<Device> = objects
        .with(DEVICE)
        .map(|(path, p)| Device {
            path: path.to_owned(),
            adapter: p
                .get("Adapter")
                .and_then(Variant::str)
                .unwrap_or_default()
                .to_owned(),
            alias: crate::plain(&text(p, "Alias")),
            named: !text(p, "Name").is_empty(),
            address: text(p, "Address"),
            icon: text(p, "Icon"),
            paired: flag(p, "Paired"),
            connected: flag(p, "Connected"),
            trusted: flag(p, "Trusted"),
            battery: objects.property(path, BATTERY, "Percentage"),
        })
        // What is left of an adapter that was pulled out.
        .filter(|d| adapters.iter().any(|a| a.path == d.adapter))
        .collect();
    devices.sort_by_cached_key(|d| (!d.paired, !d.named, d.alias.to_lowercase(), d.path.clone()));
    Snapshot {
        running: true,
        adapters,
        devices,
        ..Snapshot::default()
    }
}

/// The state, from what BlueZ publishes.
fn parse(objects: &Objects) -> State {
    let is = |properties: &Properties, name| {
        properties.get(name).and_then(Variant::get::<bool>) == Some(true)
    };
    if objects.with(ADAPTER).next().is_none() {
        return State::default();
    }
    let connected = objects
        .with(DEVICE)
        .filter(|(_, device)| is(device, "Connected"))
        .count();
    State {
        available: true,
        powered: objects
            .with(ADAPTER)
            .any(|(_, adapter)| is(adapter, "Powered")),
        connected_devices: u32::try_from(connected).unwrap_or(u32::MAX),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::objects::tests::{arguments, managed};

    const MACHINE: &str = "{\
        objectpath '/org/bluez': {'org.bluez.AgentManager1': @a{sv} {}}, \
        objectpath '/org/bluez/hci0': {'org.freedesktop.DBus.Properties': @a{sv} {}, \
                                       'org.bluez.Adapter1': {'Powered': <false>}}, \
        objectpath '/org/bluez/hci0/dev_1': \
            {'org.bluez.Device1': {'Connected': <true>, 'Alias': <'Mouse'>}, \
             'org.bluez.Battery1': {'Percentage': <byte 0x50>}}, \
        objectpath '/org/bluez/hci0/dev_2': \
            {'org.bluez.Device1': {'Connected': <false>}}}";

    #[test]
    fn details_of_adapters_and_devices() {
        let mut objects = managed(
            "{objectpath '/h': {'org.bluez.Adapter1': {'Alias': <'pc'>, 'Powered': <true>, \
                 'DiscoverableTimeout': <uint32 180>}}, \
              objectpath '/h/b': {'org.bluez.Device1': {'Adapter': <objectpath '/h'>, \
                 'Alias': <'AA-BB'>}}, \
              objectpath '/h/a': {'org.bluez.Device1': {'Adapter': <objectpath '/h'>, \
                 'Alias': <'Mouse'>, 'Name': <'Mouse'>, 'Paired': <true>}, \
                 'org.bluez.Battery1': {'Percentage': <byte 0x50>}}}",
        );
        let found = details(&objects);
        assert_eq!(found.adapters[0].discoverable_timeout, 180);
        let names: Vec<_> = found.devices.iter().map(|d| d.alias.as_str()).collect();
        assert_eq!(names, ["Mouse", "AA-BB"]);
        assert_eq!(found.devices[0].battery, Some(80));
        assert!(!found.devices[1].named);
        // The adapter is pulled out while its devices are still listed.
        objects.removed(&arguments("(objectpath '/h', ['org.bluez.Adapter1'])"));
        assert!(details(&objects).devices.is_empty());
    }

    #[test]
    fn adapters_and_connected_devices() {
        let mut objects = managed(MACHINE);
        assert_eq!(adapters(&objects), ["/org/bluez/hci0"]);
        assert_eq!(
            parse(&objects),
            State {
                available: true,
                powered: false,
                connected_devices: 1,
            }
        );

        // A second device connects and the adapter is switched on.
        objects.changed(
            "/org/bluez/hci0/dev_2",
            &arguments("('org.bluez.Device1', {'Connected': <true>}, @as [])"),
        );
        objects.changed(
            "/org/bluez/hci0",
            &arguments("('org.bluez.Adapter1', {'Powered': <true>}, @as [])"),
        );
        let state = parse(&objects);
        assert_eq!((state.powered, state.connected_devices), (true, 2));

        // Unplugged: the adapter goes, whatever is left of its devices.
        objects.removed(&arguments(
            "(objectpath '/org/bluez/hci0', ['org.bluez.Adapter1'])",
        ));
        assert_eq!(parse(&objects), State::default());
        assert!(adapters(&objects).is_empty());
        assert_eq!(set_parameters(true).type_().as_str(), "(ssv)");
    }
}
