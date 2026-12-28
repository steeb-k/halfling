//! The Bluetooth adapter, through `astal-bluetooth`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use astal_bluetooth::prelude::*;
pub use halfling_ipc::state::Bluetooth as State;

use crate::Subscription;
use crate::presence::{self, Presence};
use crate::store::Store;

struct Inner {
    store: Store<State>,
    bluetooth: RefCell<Option<astal_bluetooth::Bluetooth>>,
    present: Cell<bool>,
    presence: RefCell<Option<Presence>>,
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
        });
        let weak = Rc::downgrade(&inner);
        inner
            .store
            .set_reader(move || weak.upgrade().map(|inner| read(&inner)).unwrap_or_default());
        let weak = Rc::downgrade(&inner);
        // Not activated: on a machine without an adapter BlueZ will not start.
        let presence = presence::watch("org.bluez", false, move |present| {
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
    State {
        available: true,
        powered: adapters.iter().any(|adapter| adapter.is_powered()),
        connected_devices: u32::try_from(connected).unwrap_or(u32::MAX),
    }
}
