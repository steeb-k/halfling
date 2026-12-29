//! The battery, as UPower's combined "display device", over D-Bus.

use std::cell::RefCell;
use std::rc::Rc;

use gio::prelude::*;
use glib::Variant;
pub use halfling_ipc::state::Battery as State;

use crate::Subscription;
use crate::store::Store;

const NAME: &str = "org.freedesktop.UPower";
const PATH: &str = "/org/freedesktop/UPower/devices/DisplayDevice";
const INTERFACE: &str = "org.freedesktop.UPower.Device";

// UPower's numbers, from its D-Bus interface.
const TYPE_UNKNOWN: u32 = 0;
const TYPE_LINE_POWER: u32 = 1;
const STATE_CHARGING: u32 = 1;
const STATE_FULLY_CHARGED: u32 = 4;

struct Inner {
    store: Store<State>,
    proxy: RefCell<Option<gio::DBusProxy>>,
}

#[derive(Clone)]
pub struct Battery(Rc<Inner>);

impl Battery {
    pub(crate) fn new() -> Self {
        let inner = Rc::new(Inner {
            store: Store::new(),
            proxy: RefCell::default(),
        });
        let weak = Rc::downgrade(&inner);
        inner
            .store
            .set_reader(move || weak.upgrade().map(|inner| read(&inner)).unwrap_or_default());
        let weak = Rc::downgrade(&inner);
        // Asks the bus to start UPower, and follows it through restarts.
        gio::DBusProxy::for_bus(
            gio::BusType::System,
            gio::DBusProxyFlags::NONE,
            None,
            NAME,
            PATH,
            INTERFACE,
            gio::Cancellable::NONE,
            move |proxy| {
                let Some(inner) = weak.upgrade() else { return };
                let proxy = match proxy {
                    Ok(proxy) => proxy,
                    Err(error) => {
                        log::warn!("cannot reach UPower: {error}");
                        return;
                    }
                };
                let changed = inner.store.notifier();
                proxy.connect_local("g-properties-changed", false, move |_| {
                    changed();
                    None
                });
                // Sent once the new owner's properties have been loaded.
                let changed = inner.store.notifier();
                proxy.connect_notify_local(Some("g-name-owner"), move |_, _| changed());
                inner.proxy.replace(Some(proxy));
                inner.store.refresh();
            },
        );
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
    let proxy = inner.proxy.borrow();
    let Some(proxy) = proxy.as_ref().filter(|proxy| proxy.name_owner().is_some()) else {
        return State::default();
    };
    parse(|property| proxy.cached_property(property))
}

/// The state, from the display device's properties.
fn parse(property: impl Fn(&str) -> Option<Variant>) -> State {
    let flag = |name| property(name).and_then(|value| value.get::<bool>());
    let number = |name| property(name).and_then(|value| value.get::<u32>());
    let seconds = |name| {
        property(name)
            .and_then(|value| value.get::<i64>())
            .and_then(|n| u64::try_from(n).ok())
            .filter(|&n| n > 0)
    };
    let is_battery =
        number("Type").is_some_and(|kind| kind != TYPE_UNKNOWN && kind != TYPE_LINE_POWER);
    let percentage = property("Percentage")
        .and_then(|value| value.get::<f64>())
        .filter(|percentage| percentage.is_finite());
    let (Some(true), true, Some(percentage)) = (flag("IsPresent"), is_battery, percentage) else {
        return State::default();
    };
    State {
        available: true,
        // In thousandths, so that noise is not a change.
        level: ((percentage / 100.0).clamp(0.0, 1.0) * 1000.0).round() / 1000.0,
        charging: matches!(number("State"), Some(STATE_CHARGING | STATE_FULLY_CHARGED)),
        seconds_to_empty: seconds("TimeToEmpty"),
        seconds_to_full: seconds("TimeToFull"),
    }
}

#[cfg(test)]
mod tests {
    use glib::VariantDict;

    use super::*;

    /// The answer to `GetAll` for a display device, as UPower words it.
    fn device(text: &str) -> State {
        let properties = VariantDict::new(Some(
            &Variant::parse(Some(glib::VariantTy::VARDICT), text).unwrap(),
        ));
        parse(|name| properties.lookup_value(name, None))
    }

    #[test]
    fn a_discharging_battery() {
        let state = device(
            "{'Type': <uint32 2>, 'IsPresent': <true>, 'State': <uint32 2>, \
              'Percentage': <84.04>, 'TimeToEmpty': <int64 4800>, 'TimeToFull': <int64 0>}",
        );
        assert_eq!(
            state,
            State {
                available: true,
                level: 0.84,
                charging: false,
                seconds_to_empty: Some(4800),
                seconds_to_full: None,
            }
        );
    }

    #[test]
    fn charging_and_full_both_count_as_charging() {
        for number in [1, 4] {
            let state = device(&format!(
                "{{'Type': <uint32 2>, 'IsPresent': <true>, 'State': <uint32 {number}>, \
                   'Percentage': <45.0>, 'TimeToFull': <int64 600>}}"
            ));
            assert!(state.charging);
            assert_eq!(state.seconds_to_full, Some(600));
        }
    }

    #[test]
    fn no_battery_is_unavailable() {
        // What a machine without one answers.
        let desktop = device("{'Type': <uint32 0>, 'IsPresent': <false>, 'Percentage': <0.0>}");
        assert_eq!(desktop, State::default());
        let line = device("{'Type': <uint32 1>, 'IsPresent': <true>, 'Percentage': <0.0>}");
        assert_eq!(line, State::default());
        assert_eq!(device("@a{sv} {}"), State::default());
        let odd = device("{'Type': <uint32 2>, 'IsPresent': <true>, 'Percentage': <nan>}");
        assert_eq!(odd, State::default());
    }
}
