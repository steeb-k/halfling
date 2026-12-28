//! The battery, as UPower's combined "display device", through `astal-battery`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use glib::prelude::*;
pub use halfling_ipc::state::Battery as State;

use astal_battery::prelude::*;

use crate::Subscription;
use crate::presence::{self, Presence};
use crate::store::Store;

struct Inner {
    store: Store<State>,
    device: RefCell<Option<astal_battery::Device>>,
    present: Cell<bool>,
    presence: RefCell<Option<Presence>>,
}

#[derive(Clone)]
pub struct Battery(Rc<Inner>);

impl Battery {
    pub(crate) fn new() -> Self {
        let inner = Rc::new(Inner {
            store: Store::new(),
            device: RefCell::default(),
            present: Cell::default(),
            presence: RefCell::default(),
        });
        let weak = Rc::downgrade(&inner);
        inner
            .store
            .set_reader(move || weak.upgrade().map(|inner| read(&inner)).unwrap_or_default());
        let weak = Rc::downgrade(&inner);
        let presence = presence::watch("org.freedesktop.UPower", true, move |present| {
            let Some(inner) = weak.upgrade() else { return };
            inner.present.set(present);
            if present && inner.device.borrow().is_none() {
                let device = astal_battery::Device::default();
                if let Some(device) = &device {
                    let changed = inner.store.notifier();
                    device.connect_notify_local(None, move |_, _| changed());
                }
                inner.device.replace(device);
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

fn read(inner: &Inner) -> State {
    let device = inner.device.borrow();
    let (true, Some(device)) = (inner.present.get(), device.as_ref()) else {
        return State::default();
    };
    if !device.is_present() || !device.is_battery() {
        return State::default();
    }
    let seconds = |n: i64| u64::try_from(n).ok().filter(|&n| n > 0);
    State {
        available: true,
        // In thousandths, so that noise is not a change.
        level: (device.percentage().clamp(0.0, 1.0) * 1000.0).round() / 1000.0,
        charging: device.is_charging(),
        seconds_to_empty: seconds(device.time_to_empty()),
        seconds_to_full: seconds(device.time_to_full()),
    }
}
