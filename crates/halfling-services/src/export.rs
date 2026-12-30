//! An object of halfling's on the system bus that a daemon calls: the secret
//! agent for NetworkManager, the pairing agent for BlueZ. It registers itself
//! whenever the daemon appears.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use glib::Variant;

pub(crate) type Handler = dyn Fn(&str, Variant, gio::DBusMethodInvocation);

pub(crate) struct Export {
    connection: RefCell<Option<gio::DBusConnection>>,
    registered: RefCell<Option<gio::RegistrationId>>,
    /// The daemon's unique name: nobody else is listened to.
    owner: RefCell<String>,
    present: Cell<bool>,
}

impl Export {
    /// Watches for the daemon `name`, puts `path` up with `xml`'s interface
    /// `interface` and then calls `appeared` with the connection, to register.
    pub fn new(
        name: &'static str,
        path: &'static str,
        xml: &'static str,
        interface: &'static str,
        handler: Rc<Handler>,
        appeared: Rc<dyn Fn(&gio::DBusConnection)>,
    ) -> Rc<Self> {
        let export = Rc::new(Self {
            connection: RefCell::default(),
            registered: RefCell::default(),
            owner: RefCell::default(),
            present: Cell::new(false),
        });
        let weak = Rc::downgrade(&export);
        let gone = Rc::downgrade(&export);
        let _ = gio::bus_watch_name(
            gio::BusType::System,
            name,
            gio::BusNameWatcherFlags::NONE,
            move |bus, _, owner| {
                let Some(export) = weak.upgrade() else { return };
                export.owner.replace(owner.to_owned());
                export.present.set(true);
                export.connection.replace(Some(bus.clone()));
                if export.registered.borrow().is_none() {
                    let info = gio::DBusNodeInfo::for_xml(xml)
                        .ok()
                        .and_then(|node| node.lookup_interface(interface));
                    let Some(info) = info else {
                        log::error!("the {interface} interface cannot be read");
                        return;
                    };
                    let checked = Rc::downgrade(&export);
                    let handler = handler.clone();
                    let registered = bus
                        .register_object(path, &info)
                        .method_call(move |_, sender, _, _, method, arguments, invocation| {
                            let allowed = checked.upgrade().is_some_and(|export| {
                                sender.is_some_and(|sender| sender == *export.owner.borrow())
                            });
                            if allowed {
                                handler(method, arguments, invocation);
                            } else {
                                invocation.return_dbus_error(
                                    "org.freedesktop.DBus.Error.AccessDenied",
                                    "not for you",
                                );
                            }
                        })
                        .build();
                    match registered {
                        Ok(id) => {
                            export.registered.replace(Some(id));
                        }
                        Err(error) => {
                            log::error!("cannot serve {interface}: {error}");
                            return;
                        }
                    }
                }
                appeared(&bus);
            },
            move |_, _| {
                if let Some(export) = gone.upgrade() {
                    export.present.set(false);
                    export.owner.replace(String::new());
                }
            },
        );
        export
    }
}
