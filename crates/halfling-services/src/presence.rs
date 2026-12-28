//! Whether a daemon is on the system bus. The Astal libraries are only touched
//! once it is: without its daemon, creating one of their objects can block, and
//! several of their getters then return NULL where the bindings cannot take it.

use std::cell::RefCell;
use std::rc::Rc;

use gio::prelude::*;

/// Stops watching when dropped.
pub(crate) struct Presence(Rc<RefCell<Option<gio::DBusProxy>>>);

/// Calls `on_change` with whether `name` has an owner: once when that is first
/// known and then on every change. `start` asks the bus to activate it.
pub(crate) fn watch(
    name: &'static str,
    start: bool,
    on_change: impl Fn(bool) + 'static,
) -> Presence {
    let slot = Rc::new(RefCell::new(None));
    let keep = Rc::downgrade(&slot);
    let mut flags =
        gio::DBusProxyFlags::DO_NOT_LOAD_PROPERTIES | gio::DBusProxyFlags::DO_NOT_CONNECT_SIGNALS;
    if !start {
        flags |= gio::DBusProxyFlags::DO_NOT_AUTO_START;
    }
    // Only the owner of the name matters, so any path and interface will do.
    gio::DBusProxy::for_bus(
        gio::BusType::System,
        flags,
        None,
        name,
        "/",
        "org.freedesktop.DBus.Peer",
        gio::Cancellable::NONE,
        move |proxy| {
            let Some(slot) = keep.upgrade() else { return };
            let proxy = match proxy {
                Ok(proxy) => proxy,
                Err(error) => {
                    log::warn!("cannot watch {name} on the system bus: {error}");
                    return;
                }
            };
            let on_change = Rc::new(on_change);
            let changed = on_change.clone();
            proxy.connect_notify_local(Some("g-name-owner"), move |proxy, _| {
                changed(proxy.name_owner().is_some());
            });
            let owned = proxy.name_owner().is_some();
            slot.replace(Some(proxy));
            on_change(owned);
        },
    );
    Presence(slot)
}

impl Drop for Presence {
    fn drop(&mut self) {
        self.0.replace(None);
    }
}
