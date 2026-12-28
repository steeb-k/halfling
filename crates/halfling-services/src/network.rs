//! What NetworkManager is connected to, through `astal-network`.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

use astal_network::prelude::*;
use glib::Variant;
use glib::variant::ToVariant;
pub use halfling_ipc::state::{Network as State, NetworkKind as Kind};

use crate::pending::{PATIENCE, Pending};
use crate::presence::{self, Presence};
use crate::store::Store;
use crate::{Error, Subscription, dbus};

const NAME: &str = "org.freedesktop.NetworkManager";
const NO_WIFI: &str = "no Wi-Fi device";

struct Inner {
    store: Store<State>,
    /// Set once NetworkManager has been seen; it follows restarts itself.
    network: RefCell<Option<astal_network::Network>>,
    present: std::cell::Cell<bool>,
    presence: RefCell<Option<Presence>>,
    wifi_enabled: RefCell<Pending<bool>>,
}

#[derive(Clone)]
pub struct Network(Rc<Inner>);

impl Network {
    pub(crate) fn new() -> Self {
        let inner = Rc::new(Inner {
            store: Store::new(),
            network: RefCell::default(),
            present: Default::default(),
            presence: RefCell::default(),
            wifi_enabled: RefCell::default(),
        });
        let weak = Rc::downgrade(&inner);
        inner
            .store
            .set_reader(move || weak.upgrade().map(|inner| read(&inner)).unwrap_or_default());
        let weak = Rc::downgrade(&inner);
        let presence = presence::watch(NAME, false, move |present| {
            let Some(inner) = weak.upgrade() else { return };
            inner.present.set(present);
            if present && inner.network.borrow().is_none() {
                let network = connect(&inner.store);
                inner.network.replace(network);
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

    /// Turns the Wi-Fi radio on or off. Not through libnm, whose setter waits
    /// for NetworkManager's answer.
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
            "/org/freedesktop/NetworkManager",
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

fn connect(store: &Store<State>) -> Option<astal_network::Network> {
    // `default`, not `new`: the latter is not in the built library.
    let network = astal_network::functions::default();
    let changed = store.notifier();
    let watch = |object: &glib::Object| {
        let changed = changed.clone();
        object.connect_notify_local(None, move |_, _| changed());
    };
    watch(network.upcast_ref());
    if let Some(wifi) = network.wifi() {
        watch(wifi.upcast_ref());
    }
    if let Some(wired) = network.wired() {
        watch(wired.upcast_ref());
    }
    Some(network)
}

fn read(inner: &Inner) -> State {
    let network = inner.network.borrow();
    let (true, Some(network)) = (inner.present.get(), network.as_ref()) else {
        return State::default();
    };
    use astal_network::{Internet, Primary, State as Nm};
    let overall = network.state();
    let mut state = State {
        available: true,
        connected: matches!(
            overall,
            Nm::ConnectedLocal | Nm::ConnectedSite | Nm::ConnectedGlobal
        ),
        connecting: overall == Nm::Connecting,
        primary: match network.primary() {
            Primary::Wired => Kind::Wired,
            Primary::Wifi => Kind::Wifi,
            _ => Kind::None,
        },
        ..State::default()
    };

    let mut wifi_connected = false;
    if let Some(wifi) = network.wifi() {
        // Read as properties: the typed getters cannot express NULL.
        state.wifi_present = wifi.property::<Option<glib::Object>>("device").is_some();
        if state.wifi_present {
            state.wifi_enabled = inner.wifi_enabled.borrow_mut().resolve(
                wifi.is_enabled(),
                Instant::now(),
                |a, b| a == b,
            );
            state.wifi_name = wifi.property::<Option<String>>("ssid");
            state.wifi_strength = wifi.active_access_point().map(|_| wifi.strength());
            wifi_connected = wifi.internet() == Internet::Connected;
        }
    }
    let wired_connected = network.wired().is_some_and(|wired| {
        wired.property::<Option<glib::Object>>("device").is_some()
            && wired.internet() == Internet::Connected
    });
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wifi_is_switched_with_a_boolean_property() {
        let parameters = set_parameters(true);
        assert_eq!(parameters.type_().as_str(), "(ssv)");
    }
}
