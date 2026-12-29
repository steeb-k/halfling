//! `org.kde.StatusNotifierWatcher`: where applications register their items.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

use gtk::gio;
use gtk::gio::prelude::*;
use gtk::glib;
use gtk::glib::variant::ToVariant;

use super::{WATCHER, forget, host, register};

const PATH: &str = "/StatusNotifierWatcher";
/// Where an item is when an application names only its bus name.
const ITEM_PATH: &str = "/StatusNotifierItem";

const INTERFACE: &str = r#"
<node>
  <interface name="org.kde.StatusNotifierWatcher">
    <method name="RegisterStatusNotifierItem">
      <arg name="service" type="s" direction="in"/>
    </method>
    <method name="RegisterStatusNotifierHost">
      <arg name="service" type="s" direction="in"/>
    </method>
    <property name="RegisteredStatusNotifierItems" type="as" access="read"/>
    <property name="IsStatusNotifierHostRegistered" type="b" access="read"/>
    <property name="ProtocolVersion" type="i" access="read"/>
    <signal name="StatusNotifierItemRegistered">
      <arg name="service" type="s"/>
    </signal>
    <signal name="StatusNotifierItemUnregistered">
      <arg name="service" type="s"/>
    </signal>
    <signal name="StatusNotifierHostRegistered"/>
    <signal name="StatusNotifierHostUnregistered"/>
  </interface>
</node>"#;

/// The ids of the registered items: bus name followed by object path.
type Registered = Rc<RefCell<BTreeSet<String>>>;

/// The bus name and object path meant by what an application registered.
/// `sender` is its own name on the bus.
fn address(service: &str, sender: &str) -> Option<(String, String)> {
    let (bus, path) = match service.find('/') {
        Some(0) => (sender, service),
        Some(at) => service.split_at(at),
        None => (service, ITEM_PATH),
    };
    (gio::dbus_is_name(bus) && glib::Variant::is_object_path(path))
        .then(|| (bus.to_owned(), path.to_owned()))
}

fn emit(connection: &gio::DBusConnection, signal: &str, id: &str) {
    let arguments = (id,).to_variant();
    if let Err(error) = connection.emit_signal(None, PATH, WATCHER, signal, Some(&arguments)) {
        log::warn!("cannot announce a tray item: {error}");
    }
}

/// Exports the watcher and takes its name.
pub(super) fn serve() {
    let registered = Registered::default();
    // Never given up, so the id is not kept. If someone else gets there first
    // this waits in the queue.
    let _ = gio::bus_own_name(
        gio::BusType::Session,
        WATCHER,
        gio::BusNameOwnerFlags::NONE,
        move |connection, _| {
            if let Err(error) = export(&connection, &registered) {
                log::warn!("cannot be a tray: {error}");
            }
        },
        |_, _| {},
        |_, _| log::warn!("{WATCHER} is someone else's; halfling shows no tray"),
    );
}

fn export(connection: &gio::DBusConnection, registered: &Registered) -> Result<(), glib::Error> {
    host().connection.replace(Some(connection.clone()));

    // Applications that leave the bus take their items with them.
    let weak = connection.downgrade();
    let items = registered.clone();
    let left = connection.subscribe_to_signal(
        Some("org.freedesktop.DBus"),
        Some("org.freedesktop.DBus"),
        Some("NameOwnerChanged"),
        Some("/org/freedesktop/DBus"),
        None,
        gio::DBusSignalFlags::NONE,
        move |signal| {
            let Some((name, _, new)) = signal.parameters.get::<(String, String, String)>() else {
                return;
            };
            if !new.is_empty() {
                return;
            }
            forget(&name);
            let prefix = format!("{name}/");
            let gone: Vec<String> = items
                .borrow()
                .iter()
                .filter(|id| id.starts_with(&prefix))
                .cloned()
                .collect();
            for id in gone {
                items.borrow_mut().remove(&id);
                if let Some(connection) = weak.upgrade() {
                    emit(&connection, "StatusNotifierItemUnregistered", &id);
                }
            }
        },
    );
    // For as long as the shell runs.
    std::mem::forget(left);

    let node = gio::DBusNodeInfo::for_xml(INTERFACE)?;
    let interface = node
        .lookup_interface(WATCHER)
        .ok_or_else(|| glib::Error::new(gio::IOErrorEnum::Failed, "the watcher's interface"))?;
    let items = registered.clone();
    let listed = registered.clone();
    connection
        .register_object(PATH, &interface)
        .method_call(
            move |connection, sender, _, _, method, arguments, invocation| {
                if method != "RegisterStatusNotifierItem" {
                    // Hosts are not counted: there is this one.
                    invocation.return_value(None);
                    return;
                }
                let address = arguments
                    .get::<(String,)>()
                    .zip(sender)
                    .and_then(|((service,), sender)| address(&service, sender));
                let Some((bus, path)) = address else {
                    invocation.return_dbus_error(
                        "org.freedesktop.DBus.Error.InvalidArgs",
                        "not a bus name or object path",
                    );
                    return;
                };
                invocation.return_value(None);
                let id = format!("{bus}{path}");
                items.borrow_mut().insert(id.clone());
                emit(&connection, "StatusNotifierItemRegistered", &id);
                register(&bus, &path);
            },
        )
        .property(move |_, _, _, _, property| match property {
            "RegisteredStatusNotifierItems" => listed
                .borrow()
                .iter()
                .cloned()
                .collect::<Vec<_>>()
                .to_variant(),
            "IsStatusNotifierHostRegistered" => true.to_variant(),
            _ => 0_i32.to_variant(),
        })
        .build()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_applications_register_is_understood() {
        let both = |bus: &str, path: &str| Some((bus.to_owned(), path.to_owned()));
        assert_eq!(
            address("/org/ayatana/item", ":1.42"),
            both(":1.42", "/org/ayatana/item")
        );
        assert_eq!(
            address("org.example.App", ":1.42"),
            both("org.example.App", "/StatusNotifierItem")
        );
        assert_eq!(address(":1.7/Item", ":1.42"), both(":1.7", "/Item"));
        assert_eq!(address("nonsense", ":1.42"), None);
        assert_eq!(address("org.example.App/bad path", ":1.42"), None);
    }

    #[test]
    fn the_interface_parses() {
        let node = gio::DBusNodeInfo::for_xml(INTERFACE).unwrap();
        assert!(node.lookup_interface(WATCHER).is_some());
    }
}
