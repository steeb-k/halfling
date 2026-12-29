//! The Bluetooth adapter, from BlueZ over D-Bus.

use std::cell::{OnceCell, RefCell};
use std::rc::Rc;
use std::time::Instant;

use glib::Variant;
use glib::variant::ToVariant;
pub use halfling_ipc::state::Bluetooth as State;

use crate::objects::{Mirror, Objects, Properties};
use crate::pending::{PATIENCE, Pending};
use crate::store::Store;
use crate::{Error, Subscription, dbus};

const NAME: &str = "org.bluez";
const ADAPTER: &str = "org.bluez.Adapter1";
const DEVICE: &str = "org.bluez.Device1";
const NO_ADAPTER: &str = "no Bluetooth adapter";

struct Inner {
    store: Store<State>,
    mirror: OnceCell<Mirror>,
    powered: RefCell<Pending<bool>>,
}

#[derive(Clone)]
pub struct Bluetooth(Rc<Inner>);

impl Bluetooth {
    pub(crate) fn new() -> Self {
        let inner = Rc::new(Inner {
            store: Store::new(),
            mirror: OnceCell::new(),
            powered: RefCell::default(),
        });
        let weak = Rc::downgrade(&inner);
        inner
            .store
            .set_reader(move || weak.upgrade().map(|inner| read(&inner)).unwrap_or_default());
        // Not activated: on a machine without an adapter BlueZ will not start.
        let mirror = Mirror::new(NAME, "/", inner.store.notifier());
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
