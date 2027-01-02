//! `org.freedesktop.impl.portal.Inhibit` on the session bus: the backend that
//! xdg-desktop-portal asks when a sandboxed program wants the session not to
//! end, the machine not to suspend or the screen not to go idle.
//!
//! The request's object lives as long as the request. It ends with `Close` on
//! that object, or with the program that asked leaving the bus (that is the
//! portal, which then has nothing left to ask for).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::os::fd::OwnedFd;
use std::rc::{Rc, Weak};

use glib::variant::{ObjectPath, ToVariant};
use glib::{Variant, VariantTy};

use super::model::{self, Refused, Registry, SUSPEND, Summary};
use crate::Subscription;
use crate::store::Store;

pub const NAME: &str = "org.freedesktop.impl.portal.desktop.halfling";
const PATH: &str = "/org/freedesktop/portal/desktop";
const INHIBIT: &str = "org.freedesktop.impl.portal.Inhibit";
const REQUEST: &str = "org.freedesktop.impl.portal.Request";
const SESSION: &str = "org.freedesktop.impl.portal.Session";

/// The session as `StateChanged` says it.
pub const RUNNING: u32 = 1;
pub const ENDING: u32 = 3;

const INTERFACES: &str = r#"<node>
  <interface name="org.freedesktop.impl.portal.Inhibit">
    <method name="Inhibit">
      <arg type="o" name="handle" direction="in"/>
      <arg type="s" name="app_id" direction="in"/>
      <arg type="s" name="window" direction="in"/>
      <arg type="u" name="flags" direction="in"/>
      <arg type="a{sv}" name="options" direction="in"/>
    </method>
    <method name="CreateMonitor">
      <arg type="o" name="handle" direction="in"/>
      <arg type="o" name="session_handle" direction="in"/>
      <arg type="s" name="app_id" direction="in"/>
      <arg type="s" name="window" direction="in"/>
      <arg type="u" name="response" direction="out"/>
    </method>
    <signal name="StateChanged">
      <arg type="o" name="session_handle"/>
      <arg type="a{sv}" name="state"/>
    </signal>
    <method name="QueryEndResponse">
      <arg type="o" name="session_handle" direction="in"/>
    </method>
  </interface>
  <interface name="org.freedesktop.impl.portal.Request">
    <method name="Close"/>
  </interface>
  <interface name="org.freedesktop.impl.portal.Session">
    <method name="Close"/>
    <signal name="Closed"/>
    <property name="version" type="u" access="read"/>
  </interface>
</node>"#;

/// Takes a logind inhibitor that blocks sleep, for the program named and the
/// reason given, and hands the descriptor that holds it to the callback; `None`
/// if it could not be had. Closing the descriptor lets the machine sleep again.
pub type TakeBlock = Rc<dyn Fn(&str, &str, Box<dyn FnOnce(Option<OwnedFd>)>)>;

struct Monitor {
    sender: String,
    object: gio::RegistrationId,
}

struct Inner {
    registry: RefCell<Registry>,
    /// The sleep blocks held for requests, by their numbers.
    blocks: RefCell<HashMap<u64, OwnedFd>>,
    /// The Request objects on the bus, by the numbers of their requests.
    objects: RefCell<HashMap<u64, gio::RegistrationId>>,
    monitors: RefCell<HashMap<String, Monitor>>,
    take: TakeBlock,
    connection: RefCell<Option<gio::DBusConnection>>,
    store: Store<Summary>,
    screensaver_active: Cell<bool>,
    session_state: Cell<u32>,
}

/// The backend. Handles are cheap to clone.
#[derive(Clone)]
pub struct Portal(Rc<Inner>);

impl Portal {
    /// Asks for the name and serves the interface. It lasts as long as the
    /// process, and when another program has the name this one waits.
    pub fn new(take: TakeBlock) -> Self {
        let inner = Rc::new(Inner {
            registry: RefCell::default(),
            blocks: RefCell::default(),
            objects: RefCell::default(),
            monitors: RefCell::default(),
            take,
            connection: RefCell::default(),
            store: Store::new(),
            screensaver_active: Cell::new(false),
            session_state: Cell::new(RUNNING),
        });
        own(&inner);
        Self(inner)
    }

    pub fn state(&self) -> Summary {
        self.0.store.get()
    }

    pub fn subscribe(&self, callback: impl Fn(&Summary) + 'static) -> Subscription {
        self.0.store.subscribe(callback)
    }

    /// Tells the programs that watch the session, if it changed.
    pub fn set_screensaver_active(&self, active: bool) {
        if self.0.screensaver_active.replace(active) != active {
            self.0.tell_monitors(None);
        }
    }

    /// The session is about to end.
    pub fn set_ending(&self) {
        if self.0.session_state.replace(ENDING) != ENDING {
            self.0.tell_monitors(None);
        }
    }
}

impl Inner {
    fn state_dict(&self) -> Variant {
        let mut state: HashMap<String, Variant> = HashMap::new();
        state.insert(
            "screensaver-active".into(),
            self.screensaver_active.get().to_variant(),
        );
        state.insert(
            "session-state".into(),
            self.session_state.get().to_variant(),
        );
        state.to_variant()
    }

    /// Sends the state to every monitor, or only to `only`.
    fn tell_monitors(&self, only: Option<&str>) {
        let Some(connection) = self.connection.borrow().clone() else {
            return;
        };
        let state = self.state_dict();
        for (path, monitor) in self.monitors.borrow().iter() {
            if only.is_some_and(|only| only != path) {
                continue;
            }
            let Ok(session) = ObjectPath::try_from(path.as_str()) else {
                continue;
            };
            let parameters = Variant::tuple_from_iter([session.to_variant(), state.clone()]);
            if let Err(error) = connection.emit_signal(
                Some(&monitor.sender),
                PATH,
                INHIBIT,
                "StateChanged",
                Some(&parameters),
            ) {
                log::warn!("cannot tell a monitor of the session: {error}");
            }
        }
    }

    fn publish(&self) {
        let summary = self.registry.borrow().summary();
        self.store.publish(summary);
    }

    /// Lets go of everything held for the request `number`.
    fn release(&self, number: u64) {
        // The descriptor closing is what lets the machine sleep.
        self.blocks.borrow_mut().remove(&number);
        let object = self.objects.borrow_mut().remove(&number);
        if let (Some(object), Some(connection)) = (object, self.connection.borrow().as_ref()) {
            let _ = connection.unregister_object(object);
        }
    }

    fn sender_gone(&self, name: &str) {
        let gone = self.registry.borrow_mut().sender_gone(name);
        for number in &gone {
            self.release(*number);
        }
        let monitors: Vec<String> = self
            .monitors
            .borrow()
            .iter()
            .filter(|(_, monitor)| monitor.sender == name)
            .map(|(path, _)| path.clone())
            .collect();
        for path in monitors {
            self.end_monitor(&path);
        }
        if !gone.is_empty() {
            log::debug!("{name} left, and with it {} requests", gone.len());
            self.publish();
        }
    }

    fn end_monitor(&self, path: &str) {
        let monitor = self.monitors.borrow_mut().remove(path);
        if let (Some(monitor), Some(connection)) = (monitor, self.connection.borrow().as_ref()) {
            let _ = connection.unregister_object(monitor.object);
        }
    }
}

fn own(inner: &Rc<Inner>) {
    let weak = Rc::downgrade(inner);
    let _ = gio::bus_own_name(
        gio::BusType::Session,
        NAME,
        gio::BusNameOwnerFlags::NONE,
        move |connection, _| serve(&weak, connection),
        move |_, _| log::info!("serving the inhibit portal"),
        move |_, _| {
            log::warn!("{NAME} is not ours; programs cannot hold back sleep or logout");
        },
    );
}

fn interface(name: &str) -> Option<gio::DBusInterfaceInfo> {
    gio::DBusNodeInfo::for_xml(INTERFACES)
        .ok()
        .and_then(|node| node.lookup_interface(name))
}

/// Puts the objects up, before the name is asked for.
fn serve(inner: &Weak<Inner>, connection: gio::DBusConnection) {
    let Some(strong) = inner.upgrade() else {
        return;
    };
    let Some(info) = interface(INHIBIT) else {
        log::error!("the inhibit interface cannot be read");
        return;
    };
    let weak = inner.clone();
    let registered = connection
        .register_object(PATH, &info)
        .method_call(
            move |connection, sender, _, _, method, parameters, invocation| {
                let Some(inner) = weak.upgrade() else { return };
                inhibit_call(
                    &inner,
                    &connection,
                    sender.unwrap_or_default(),
                    method,
                    &parameters,
                    invocation,
                );
            },
        )
        .build();
    if let Err(error) = registered {
        log::error!("cannot serve the inhibit portal: {error}");
        return;
    }
    // Who is still there.
    let weak = inner.clone();
    #[allow(deprecated)]
    let _ = connection.signal_subscribe(
        Some("org.freedesktop.DBus"),
        Some("org.freedesktop.DBus"),
        Some("NameOwnerChanged"),
        Some("/org/freedesktop/DBus"),
        None,
        gio::DBusSignalFlags::NONE,
        move |_, _, _, _, _, parameters| {
            let Some(inner) = weak.upgrade() else { return };
            let Some((name, _, new)) = parameters.get::<(String, String, String)>() else {
                return;
            };
            if name.starts_with(':') && new.is_empty() {
                inner.sender_gone(&name);
            }
        },
    );
    strong.connection.replace(Some(connection));
}

fn invalid(invocation: gio::DBusMethodInvocation, message: &str) {
    invocation.return_dbus_error("org.freedesktop.DBus.Error.InvalidArgs", message);
}

/// An object path as text, if it is one and not the backend's own.
fn handle(value: &Variant) -> Option<String> {
    let text = value.str()?;
    (ObjectPath::try_from(text).is_ok() && text != "/" && text != PATH).then(|| text.to_owned())
}

/// The `reason` option, whatever it is boxed in.
fn reason_of(options: &Variant) -> String {
    for entry in options.iter() {
        if entry.child_value(0).str() != Some("reason") {
            continue;
        }
        let mut value = entry.child_value(1);
        while value.type_() == VariantTy::VARIANT {
            match value.as_variant() {
                Some(inner) => value = inner,
                None => break,
            }
        }
        return value.str().map(model::reason).unwrap_or_default();
    }
    String::new()
}

fn inhibit_call(
    inner: &Rc<Inner>,
    connection: &gio::DBusConnection,
    sender: &str,
    method: &str,
    parameters: &Variant,
    invocation: gio::DBusMethodInvocation,
) {
    match method {
        "Inhibit" => {
            if parameters.type_().as_str() != "(ossua{sv})" {
                return invalid(invocation, "unexpected arguments");
            }
            let part = |at| parameters.child_value(at);
            let (Some(request), Some(app), Some(flags)) = (
                handle(&part(0)),
                part(1).str().map(str::to_owned),
                part(3).get::<u32>(),
            ) else {
                return invalid(invocation, "unexpected arguments");
            };
            let reason = reason_of(&part(4));
            let app = model::reason(&app);
            let added = inner
                .registry
                .borrow_mut()
                .add(&request, sender, &app, &reason, flags);
            let number = match added {
                Ok(number) => number,
                Err(Refused::Taken) => return invalid(invocation, "that request exists"),
                Err(Refused::TooMany) => {
                    return invocation.return_dbus_error(
                        "org.freedesktop.DBus.Error.LimitsExceeded",
                        "too many",
                    );
                }
            };
            let Some(object) = request_object(inner, connection) else {
                inner.registry.borrow_mut().close(&request, sender);
                return invocation
                    .return_dbus_error("org.freedesktop.DBus.Error.Failed", "no request object");
            };
            match object.register(&request) {
                Ok(object) => {
                    inner.objects.borrow_mut().insert(number, object);
                }
                Err(error) => {
                    inner.registry.borrow_mut().close(&request, sender);
                    return invalid(invocation, &error.to_string());
                }
            }
            if flags & SUSPEND != 0 {
                let who = if app.is_empty() {
                    "An application"
                } else {
                    &app
                };
                let why = if reason.is_empty() {
                    "it asked for the computer to stay awake"
                } else {
                    &reason
                };
                let weak = Rc::downgrade(inner);
                (inner.take)(
                    who,
                    why,
                    Box::new(move |fd| {
                        let (Some(inner), Some(fd)) = (weak.upgrade(), fd) else {
                            return;
                        };
                        // It may have ended while logind was asked.
                        if inner.registry.borrow().entry(number).is_some() {
                            inner.blocks.borrow_mut().insert(number, fd);
                        }
                    }),
                );
            }
            invocation.return_value(None);
            inner.publish();
        }
        "CreateMonitor" => {
            if parameters.type_().as_str() != "(ooss)" {
                return invalid(invocation, "unexpected arguments");
            }
            let Some(session) = handle(&parameters.child_value(1)) else {
                return invalid(invocation, "unexpected arguments");
            };
            let Some(info) = interface(SESSION) else {
                return invalid(invocation, "no session interface");
            };
            let weak = Rc::downgrade(inner);
            let owner = sender.to_owned();
            let registered = connection
                .register_object(&session, &info)
                .method_call(move |_, sender, path, _, method, _, invocation| {
                    let Some(inner) = weak.upgrade() else { return };
                    let same = inner
                        .monitors
                        .borrow()
                        .get(path)
                        .is_some_and(|monitor| Some(monitor.sender.as_str()) == sender);
                    match method {
                        "Close" if same => {
                            invocation.return_value(None);
                            inner.end_monitor(path);
                        }
                        _ => invocation.return_dbus_error(
                            "org.freedesktop.DBus.Error.AccessDenied",
                            "not yours",
                        ),
                    }
                })
                .property(|_, _, _, _, _| 1_u32.to_variant())
                .build();
            match registered {
                Ok(object) => {
                    let mut monitors = inner.monitors.borrow_mut();
                    let monitor = Monitor {
                        sender: owner,
                        object,
                    };
                    if let Some(old) = monitors.insert(session.clone(), monitor) {
                        let _ = connection.unregister_object(old.object);
                    }
                }
                Err(error) => return invalid(invocation, &error.to_string()),
            }
            invocation.return_value(Some(&(0_u32,).to_variant()));
            // After the reply, which says there is a session to tell.
            let weak = Rc::downgrade(inner);
            glib::idle_add_local_once(move || {
                if let Some(inner) = weak.upgrade() {
                    inner.tell_monitors(Some(&session));
                }
            });
        }
        // Nothing asks at the end of a session, so there is nothing to answer.
        "QueryEndResponse" => invocation.return_value(None),
        _ => invocation
            .return_dbus_error("org.freedesktop.DBus.Error.UnknownMethod", "no such method"),
    }
}

/// What it takes to put a Request object on the bus.
struct RequestObject {
    connection: gio::DBusConnection,
    info: gio::DBusInterfaceInfo,
    inner: Weak<Inner>,
}

fn request_object(inner: &Rc<Inner>, connection: &gio::DBusConnection) -> Option<RequestObject> {
    Some(RequestObject {
        connection: connection.clone(),
        info: interface(REQUEST)?,
        inner: Rc::downgrade(inner),
    })
}

impl RequestObject {
    fn register(&self, path: &str) -> Result<gio::RegistrationId, glib::Error> {
        let weak = self.inner.clone();
        self.connection
            .register_object(path, &self.info)
            .method_call(move |_, sender, path, _, method, _, invocation| {
                let Some(inner) = weak.upgrade() else { return };
                if method != "Close" {
                    return invocation.return_dbus_error(
                        "org.freedesktop.DBus.Error.UnknownMethod",
                        "no such method",
                    );
                }
                let closed = inner
                    .registry
                    .borrow_mut()
                    .close(path, sender.unwrap_or_default());
                match closed {
                    Some(number) => {
                        invocation.return_value(None);
                        inner.release(number);
                        inner.publish();
                    }
                    // Closed already, or not the one that asked.
                    None => invocation.return_value(None),
                }
            })
            .build()
    }
}
