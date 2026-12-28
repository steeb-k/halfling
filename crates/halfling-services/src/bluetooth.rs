//! The Bluetooth adapter, through `astal-bluetooth`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;

use astal_bluetooth::prelude::*;
use glib::Variant;
use glib::variant::ToVariant;
pub use halfling_ipc::state::Bluetooth as State;

use crate::pending::{PATIENCE, Pending};
use crate::presence::{self, Presence};
use crate::store::Store;
use crate::{Error, Subscription, dbus};

const NAME: &str = "org.bluez";
const ADAPTER: &str = "org.bluez.Adapter1";
const NO_ADAPTER: &str = "no Bluetooth adapter";

struct Inner {
    store: Store<State>,
    bluetooth: RefCell<Option<astal_bluetooth::Bluetooth>>,
    present: Cell<bool>,
    presence: RefCell<Option<Presence>>,
    powered: RefCell<Pending<bool>>,
}

#[derive(Clone)]
pub struct Bluetooth(Rc<Inner>);

impl Bluetooth {
    pub(crate) fn new() -> Self {
        let inner = Rc::new(Inner {
            store: Store::new(),
            bluetooth: RefCell::default(),
            present: Cell::default(),
            presence: RefCell::default(),
            powered: RefCell::default(),
        });
        let weak = Rc::downgrade(&inner);
        inner
            .store
            .set_reader(move || weak.upgrade().map(|inner| read(&inner)).unwrap_or_default());
        let weak = Rc::downgrade(&inner);
        // Not activated: on a machine without an adapter BlueZ will not start.
        let presence = presence::watch(NAME, false, move |present| {
            let Some(inner) = weak.upgrade() else { return };
            inner.present.set(present);
            if present && inner.bluetooth.borrow().is_none() {
                let bluetooth = connect(&inner.store);
                inner.bluetooth.replace(Some(bluetooth));
            }
            inner.store.invalidate();
        });
        inner.presence.replace(Some(presence));
        Self(inner)
    }

    pub fn state(&self) -> State {
        self.0.store.get()
    }

    pub fn subscribe(&self, callback: impl Fn(&State) + 'static) -> Subscription {
        self.0.store.subscribe(callback)
    }

    /// Powers every adapter on or off. Over D-Bus directly, as the library's
    /// setter waits for BlueZ's answer.
    pub fn set_powered(&self, powered: bool) -> Result<(), Error> {
        let mut state = self.state();
        if !state.available {
            return Err(Error::Unavailable(NO_ADAPTER));
        }
        self.0.powered.borrow_mut().set(powered, Instant::now());
        state.powered = powered;
        self.0.store.publish(state);

        let store = self.0.store.clone();
        let weak = Rc::downgrade(&self.0);
        let failed: Rc<dyn Fn(glib::Error)> = Rc::new(move |error| {
            // Blocked by rfkill, for one.
            log::warn!("cannot switch Bluetooth: {error}");
            if let Some(inner) = weak.upgrade() {
                inner.powered.borrow_mut().clear();
            }
            store.refresh();
        });
        dbus::call_system(
            NAME,
            "/",
            "org.freedesktop.DBus.ObjectManager",
            "GetManagedObjects",
            ().to_variant(),
            move |objects| match objects {
                Ok(objects) => {
                    for path in adapters(&objects) {
                        let failed = failed.clone();
                        dbus::call_system(
                            NAME,
                            &path,
                            "org.freedesktop.DBus.Properties",
                            "Set",
                            set_parameters(powered),
                            move |result| {
                                if let Err(error) = result {
                                    failed(error);
                                }
                            },
                        );
                    }
                }
                Err(error) => failed(error),
            },
        );
        self.0.store.refresh_after(PATIENCE);
        Ok(())
    }
}

/// The arguments of `org.freedesktop.DBus.Properties.Set`.
fn set_parameters(powered: bool) -> Variant {
    (ADAPTER, "Powered", powered.to_variant()).to_variant()
}

/// The object paths of the adapters in the answer to `GetManagedObjects`, a
/// `(a{oa{sa{sv}}})`.
fn adapters(objects: &Variant) -> Vec<String> {
    if objects.type_().as_str() != "(a{oa{sa{sv}}})" {
        return Vec::new();
    }
    objects
        .child_value(0)
        .iter()
        .filter(|object| {
            object
                .child_value(1)
                .iter()
                .any(|interface| interface.child_value(0).str() == Some(ADAPTER))
        })
        .filter_map(|object| object.child_value(0).str().map(str::to_owned))
        .collect()
}

fn connect(store: &Store<State>) -> astal_bluetooth::Bluetooth {
    // This binding does not export `get_default`; one instance of our own does.
    let bluetooth = astal_bluetooth::Bluetooth::new();
    let changed = store.notifier();
    // The library's own flags do not change when a second device connects, so
    // each adapter and device is watched.
    let watch = {
        let changed = changed.clone();
        move |object: &glib::Object| {
            let notified = changed.clone();
            object.connect_notify_local(None, move |_, _| notified());
            changed();
        }
    };
    for adapter in bluetooth.adapters() {
        watch(adapter.upcast_ref());
    }
    for device in bluetooth.devices() {
        watch(device.upcast_ref());
    }
    {
        let watch = watch.clone();
        bluetooth.connect_adapter_added(move |_, adapter| watch(adapter.upcast_ref()));
    }
    bluetooth.connect_device_added(move |_, device| watch(device.upcast_ref()));
    {
        let changed = changed.clone();
        bluetooth.connect_adapter_removed(move |_, _| changed());
    }
    bluetooth.connect_device_removed(move |_, _| changed());
    bluetooth
}

fn read(inner: &Inner) -> State {
    let bluetooth = inner.bluetooth.borrow();
    let (true, Some(bluetooth)) = (inner.present.get(), bluetooth.as_ref()) else {
        return State::default();
    };
    let adapters = bluetooth.adapters();
    if adapters.is_empty() {
        return State::default();
    }
    let connected = bluetooth
        .devices()
        .iter()
        .filter(|device| device.is_connected())
        .count();
    let powered = adapters.iter().any(|adapter| adapter.is_powered());
    State {
        available: true,
        powered: inner
            .powered
            .borrow_mut()
            .resolve(powered, Instant::now(), |a, b| a == b),
        connected_devices: u32::try_from(connected).unwrap_or(u32::MAX),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adapters_are_picked_from_the_managed_objects() {
        let objects = Variant::parse(
            None,
            "({objectpath '/org/bluez': {'org.bluez.AgentManager1': @a{sv} {}}, \
               '/org/bluez/hci0': {'org.freedesktop.DBus.Properties': {}, \
                                   'org.bluez.Adapter1': {'Powered': <false>}}, \
               '/org/bluez/hci0/dev_1': {'org.bluez.Device1': {}}},)",
        )
        .unwrap();
        assert_eq!(adapters(&objects), ["/org/bluez/hci0"]);
        assert!(adapters(&().to_variant()).is_empty());
        assert_eq!(set_parameters(true).type_().as_str(), "(ssv)");
    }
}
