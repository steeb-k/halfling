//! A copy of the objects a system daemon publishes through
//! `org.freedesktop.DBus.ObjectManager`, kept up to date from its signals and
//! read again whenever it restarts. NetworkManager and BlueZ both work so.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use glib::Variant;

const MANAGER: &str = "org.freedesktop.DBus.ObjectManager";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

pub(crate) type Properties = BTreeMap<String, Variant>;
type Interfaces = BTreeMap<String, Properties>;

/// Interfaces and their properties, by object path. Everything that does not
/// have the expected type is left out.
#[derive(Default)]
pub(crate) struct Objects(BTreeMap<String, Interfaces>);

impl Objects {
    /// The answer to `GetManagedObjects`, a `(a{oa{sa{sv}}})`.
    pub fn replace(&mut self, reply: &Variant) {
        self.0.clear();
        if reply.type_().as_str() != "(a{oa{sa{sv}}})" {
            return;
        }
        for object in reply.child_value(0).iter() {
            self.add(&object.child_value(0), &object.child_value(1));
        }
    }

    /// The arguments of `InterfacesAdded`, `(oa{sa{sv}})`.
    pub fn added(&mut self, arguments: &Variant) {
        if arguments.type_().as_str() == "(oa{sa{sv}})" {
            self.add(&arguments.child_value(0), &arguments.child_value(1));
        }
    }

    fn add(&mut self, path: &Variant, interfaces: &Variant) {
        let Some(path) = path.str() else { return };
        let object = self.0.entry(path.to_owned()).or_default();
        for interface in interfaces.iter() {
            if let Some(name) = interface.child_value(0).str() {
                object.insert(name.to_owned(), properties(&interface.child_value(1)));
            }
        }
    }

    /// The arguments of `InterfacesRemoved`, `(oas)`.
    pub fn removed(&mut self, arguments: &Variant) {
        let Some((path, interfaces)) = arguments.get::<(glib::variant::ObjectPath, Vec<String>)>()
        else {
            return;
        };
        if let Some(object) = self.0.get_mut(path.as_str()) {
            for interface in interfaces {
                object.remove(&interface);
            }
            if object.is_empty() {
                self.0.remove(path.as_str());
            }
        }
    }

    /// The arguments of `PropertiesChanged`, `(sa{sv}as)`, from the object at
    /// `path`. Whether an object that is known here changed.
    pub fn changed(&mut self, path: &str, arguments: &Variant) -> bool {
        if arguments.type_().as_str() != "(sa{sv}as)" {
            return false;
        }
        let Some(known) = arguments
            .child_value(0)
            .str()
            .and_then(|interface| self.0.get_mut(path)?.get_mut(interface))
        else {
            return false;
        };
        known.extend(properties(&arguments.child_value(1)));
        for gone in arguments.child_value(2).iter() {
            if let Some(name) = gone.str() {
                known.remove(name);
            }
        }
        true
    }

    /// One interface of an object, read on its own.
    pub fn insert(&mut self, path: &str, interface: &str, values: &Variant) {
        self.0
            .entry(path.to_owned())
            .or_default()
            .insert(interface.to_owned(), properties(values));
    }

    pub fn remove(&mut self, path: &str) {
        self.0.remove(path);
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn interface(&self, path: &str, interface: &str) -> Option<&Properties> {
        self.0.get(path)?.get(interface)
    }

    pub fn property<T: glib::variant::FromVariant>(
        &self,
        path: &str,
        interface: &str,
        name: &str,
    ) -> Option<T> {
        self.interface(path, interface)?.get(name)?.get()
    }

    /// Every object that has `interface`, in path order.
    pub fn with<'a>(
        &'a self,
        interface: &'a str,
    ) -> impl Iterator<Item = (&'a str, &'a Properties)> {
        self.0
            .iter()
            .filter_map(move |(path, object)| Some((path.as_str(), object.get(interface)?)))
    }
}

/// An `a{sv}`.
fn properties(dictionary: &Variant) -> Properties {
    dictionary
        .iter()
        .filter_map(|entry| {
            let name = entry.child_value(0).str()?.to_owned();
            Some((name, entry.child_value(1).as_variant()?))
        })
        .collect()
}

struct Shared {
    objects: RefCell<Objects>,
    /// The daemon is there and its objects have been read.
    present: Cell<bool>,
    /// Counts owners, so that a late answer from an earlier one is dropped.
    generation: Cell<u64>,
    signals: RefCell<Vec<gio::SignalSubscription>>,
    on_change: Box<dyn Fn()>,
}

/// Changes are no longer reported once this is dropped.
pub(crate) struct Mirror {
    shared: Rc<Shared>,
}

impl Mirror {
    /// Watches the daemon `name`, whose object manager is at `root`, and calls
    /// `on_change` after every change, including its coming and going. It is
    /// never asked to start.
    pub fn new(name: &'static str, root: &'static str, on_change: impl Fn() + 'static) -> Self {
        let shared = Rc::new(Shared {
            objects: RefCell::default(),
            present: Cell::new(false),
            generation: Cell::new(0),
            signals: RefCell::default(),
            on_change: Box::new(on_change),
        });
        let appeared = Rc::downgrade(&shared);
        let vanished = Rc::downgrade(&shared);
        // The callbacks hold weak references, so the watch itself can stay.
        let _ = gio::bus_watch_name(
            gio::BusType::System,
            name,
            gio::BusNameWatcherFlags::NONE,
            move |bus, _, _| {
                if let Some(shared) = appeared.upgrade() {
                    read_all(&shared, &bus, name, root);
                }
            },
            move |_, _| {
                if let Some(shared) = vanished.upgrade() {
                    shared.generation.set(shared.generation.get() + 1);
                    shared.present.set(false);
                    shared.objects.borrow_mut().clear();
                    (shared.on_change)();
                }
            },
        );
        Self { shared }
    }

    /// `None` while the daemon is not there.
    pub fn read<T>(&self, read: impl FnOnce(&Objects) -> T) -> Option<T> {
        self.shared
            .present
            .get()
            .then(|| read(&self.shared.objects.borrow()))
    }
}

/// Listens to the daemon's signals, then asks for everything. The bus keeps
/// the two in order: what the answer does not have yet arrives after it.
fn read_all(shared: &Rc<Shared>, bus: &gio::DBusConnection, name: &'static str, root: &str) {
    if shared.signals.borrow().is_empty() {
        let subscribe = |interface, member, apply: fn(&mut Objects, &str, &Variant) -> bool| {
            let weak = Rc::downgrade(shared);
            bus.subscribe_to_signal(
                Some(name),
                Some(interface),
                Some(member),
                None,
                None,
                gio::DBusSignalFlags::NONE,
                move |signal| {
                    let Some(shared) = weak.upgrade() else { return };
                    let changed = apply(
                        &mut shared.objects.borrow_mut(),
                        signal.object_path,
                        signal.parameters,
                    );
                    if changed && shared.present.get() {
                        (shared.on_change)();
                    }
                },
            )
        };
        let signals = vec![
            subscribe(MANAGER, "InterfacesAdded", |objects, _, arguments| {
                objects.added(arguments);
                true
            }),
            subscribe(MANAGER, "InterfacesRemoved", |objects, _, arguments| {
                objects.removed(arguments);
                true
            }),
            subscribe(
                PROPERTIES,
                "PropertiesChanged",
                |objects, path, arguments| objects.changed(path, arguments),
            ),
        ];
        shared.signals.replace(signals);
    }
    let generation = shared.generation.get() + 1;
    shared.generation.set(generation);
    let weak = Rc::downgrade(shared);
    bus.call(
        Some(name),
        root,
        MANAGER,
        "GetManagedObjects",
        None,
        None,
        gio::DBusCallFlags::NO_AUTO_START,
        -1,
        gio::Cancellable::NONE,
        move |reply| {
            let Some(shared) = weak.upgrade() else { return };
            if shared.generation.get() != generation {
                return;
            }
            match reply {
                Ok(reply) => {
                    shared.objects.borrow_mut().replace(&reply);
                    shared.present.set(true);
                    (shared.on_change)();
                }
                Err(error) => log::warn!("cannot read what {name} knows: {error}"),
            }
        },
    );
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Objects as `GetManagedObjects` would answer, from the text form of its
    /// dictionary.
    pub(crate) fn managed(dictionary: &str) -> Objects {
        let mut objects = Objects::default();
        objects.replace(&arguments(&format!("({dictionary},)")));
        objects
    }

    pub(crate) fn arguments(text: &str) -> Variant {
        Variant::parse(None, text).unwrap()
    }

    #[test]
    fn signals_keep_the_copy_up_to_date() {
        let mut objects = managed("{objectpath '/a': {'x.Thing': {'On': <false>, 'Name': <'a'>}}}");
        let on = |objects: &Objects, path| objects.property::<bool>(path, "x.Thing", "On");
        assert_eq!(on(&objects, "/a"), Some(false));

        assert!(objects.changed("/a", &arguments("('x.Thing', {'On': <true>}, ['Name'])")));
        assert_eq!(on(&objects, "/a"), Some(true));
        assert_eq!(objects.property::<String>("/a", "x.Thing", "Name"), None);
        // Nothing is made up from a change to what is not known.
        assert!(!objects.changed("/b", &arguments("('x.Thing', {'On': <true>}, @as [])")));
        assert_eq!(on(&objects, "/b"), None);

        objects.added(&arguments("(objectpath '/b', {'x.Thing': {'On': <true>}})"));
        assert_eq!(objects.with("x.Thing").count(), 2);
        objects.removed(&arguments("(objectpath '/a', ['x.Thing'])"));
        let left: Vec<_> = objects.with("x.Thing").map(|(path, _)| path).collect();
        assert_eq!(left, ["/b"]);
    }

    #[test]
    fn answers_of_the_wrong_shape_are_ignored() {
        let mut objects = managed("{objectpath '/a': {'x.Thing': @a{sv} {}}}");
        objects.added(&arguments("('nonsense',)"));
        objects.removed(&arguments("('nonsense',)"));
        assert!(!objects.changed("/a", &arguments("(1,)")));
        assert_eq!(objects.with("x.Thing").count(), 1);
        objects.replace(&arguments("('nonsense',)"));
        assert_eq!(objects.with("x.Thing").count(), 0);
    }
}
