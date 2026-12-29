//! The StatusNotifier side of the system tray: halfling is the watcher that
//! applications register with, and the one host that shows them. No widgets
//! here; `bar::tray` has those.
//!
//! D-Bus traffic runs on GDBus's own thread. Everything here is called on the
//! main loop and never waits for an application.

mod icon;
mod item;
mod menu;
mod watcher;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::gio;
use gtk::glib;

pub use item::Item;
pub use menu::{ACTIONS, Menu};

const WATCHER: &str = "org.kde.StatusNotifierWatcher";

/// What to do on learning whether the watcher name is owned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Watcher {
    /// Nobody has it: start our own tray.
    Start,
    /// Somebody else has it: show no tray, and say so.
    Taken,
    Nothing,
}

fn watcher_owner(started: bool, owned: bool) -> Watcher {
    match (started, owned) {
        (true, _) => Watcher::Nothing,
        (false, false) => Watcher::Start,
        (false, true) => Watcher::Taken,
    }
}

type Listener = Rc<dyn Fn()>;

/// Callbacks that can be taken off again.
#[derive(Default)]
struct Listeners {
    list: RefCell<Vec<(u64, Listener)>>,
    next_id: Cell<u64>,
}

impl Listeners {
    fn add(&self, listener: Listener) -> u64 {
        let id = self.next_id.get();
        self.next_id.set(id + 1);
        self.list.borrow_mut().push((id, listener));
        id
    }

    fn remove(&self, id: u64) {
        self.list.borrow_mut().retain(|(known, _)| *known != id);
    }

    fn call(&self) {
        // Taken out first: a callback may add or remove.
        let listeners: Vec<_> = self
            .list
            .borrow()
            .iter()
            .map(|(_, listener)| listener.clone())
            .collect();
        for listener in listeners {
            listener();
        }
    }
}

/// The one tray of the process; bars come and go around it.
#[derive(Default)]
struct Host {
    watching: Cell<bool>,
    serving: Cell<bool>,
    connection: RefCell<Option<gio::DBusConnection>>,
    /// Registered, but not yet heard from.
    pending: RefCell<Vec<Rc<Item>>>,
    /// In the order they became ready.
    items: RefCell<Vec<Rc<Item>>>,
    listeners: Listeners,
}

thread_local! {
    static HOST: Rc<Host> = Rc::default();
}

fn host() -> Rc<Host> {
    HOST.with(Rc::clone)
}

/// Starts being the tray, so that applications started from now on register
/// even before a bar shows them. Harmless to repeat.
pub fn start() {
    if host().watching.replace(true) {
        return;
    }
    // Two trays would show one set of items twice, so look first. Watched for
    // as long as the shell runs: if the other one leaves, halfling takes over.
    // The id is only needed to stop watching, which never happens.
    let _ = gio::bus_watch_name(
        gio::BusType::Session,
        WATCHER,
        gio::BusNameWatcherFlags::NONE,
        |_, _, _| on_watcher(true),
        |_, _| on_watcher(false),
    );
}

fn on_watcher(owned: bool) {
    let host = host();
    match watcher_owner(host.serving.get(), owned) {
        Watcher::Start => {
            host.serving.set(true);
            watcher::serve();
        }
        Watcher::Taken => {
            log::warn!("another tray host owns {WATCHER}; halfling shows no tray while it does");
        }
        Watcher::Nothing => {}
    }
}

/// Calls `listener` whenever items appear or vanish.
pub fn subscribe(listener: impl Fn() + 'static) -> u64 {
    host().listeners.add(Rc::new(listener))
}

pub fn unsubscribe(id: u64) {
    // At process exit the host may be gone first.
    let _ = HOST.try_with(|host| host.listeners.remove(id));
}

/// The items to show.
pub fn items() -> Vec<Rc<Item>> {
    host().items.borrow().clone()
}

fn known(list: &RefCell<Vec<Rc<Item>>>, id: &str) -> Option<Rc<Item>> {
    list.borrow().iter().find(|item| item.id() == id).cloned()
}

/// An application registered an item, perhaps again.
fn register(bus: &str, path: &str) {
    let host = host();
    let Some(connection) = host.connection.borrow().clone() else {
        return;
    };
    let id = format!("{bus}{path}");
    if known(&host.items, &id).is_some() {
        return;
    }
    if let Some(item) = known(&host.pending, &id) {
        item.fetch_later();
        return;
    }
    let item = Item::new(connection, bus, path);
    host.pending.borrow_mut().push(item.clone());
    item.set_up();
}

/// The item has told what it is, and can be shown.
fn ready(item: &Rc<Item>) {
    let host = host();
    let position = host
        .pending
        .borrow()
        .iter()
        .position(|pending| Rc::ptr_eq(pending, item));
    let Some(position) = position else { return };
    let item = host.pending.borrow_mut().remove(position);
    host.items.borrow_mut().push(item);
    host.listeners.call();
}

/// Forgets every item whose bus name is `bus`, and returns their ids.
fn forget(bus: &str) -> Vec<String> {
    let host = host();
    let mut gone = Vec::new();
    let mut shown = false;
    for (list, listed) in [(&host.pending, false), (&host.items, true)] {
        list.borrow_mut().retain(|item| {
            let keep = item.bus() != bus;
            if !keep {
                gone.push(item.id().to_owned());
                shown |= listed;
            }
            keep
        });
    }
    if shown {
        host.listeners.call();
    }
    gone
}

/// Calls a method of an application, giving it `patience` to answer.
fn call(
    connection: &gio::DBusConnection,
    (bus, path, interface): (&str, &str, &str),
    method: &str,
    parameters: &glib::Variant,
    patience: i32,
    done: impl FnOnce(Result<glib::Variant, glib::Error>) + 'static,
) {
    connection.call(
        Some(bus),
        path,
        interface,
        method,
        Some(parameters),
        None,
        gio::DBusCallFlags::NONE,
        patience,
        gio::Cancellable::NONE,
        done,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halfling_starts_a_tray_only_where_there_is_none() {
        assert_eq!(watcher_owner(false, false), Watcher::Start);
        assert_eq!(watcher_owner(false, true), Watcher::Taken);
        // Its own taking of the name.
        assert_eq!(watcher_owner(true, true), Watcher::Nothing);
    }
}
