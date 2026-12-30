//! What the Bluetooth page does with adapters and devices.

use std::cell::RefCell;
use std::rc::Rc;

use glib::Variant;
use glib::variant::{ObjectPath, ToVariant};

use super::{ADAPTER, DEVICE};
use crate::Failure;
use crate::bus::{Bus, Done};

const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

/// The device has no service this computer takes part in. BlueZ says so by name
/// or, under the name for any failure, in words.
fn nothing_to_connect(failure: &Failure) -> bool {
    failure.name.ends_with(".NotAvailable")
        || failure.message.contains("No more profiles to connect to")
        || failure.message.contains("profile-unavailable")
}

/// Why something did not work, in words for a person.
pub(crate) fn explain(failure: &Failure) -> String {
    let name = failure.name.as_str();
    let said = match name.strip_prefix("org.bluez.Error.").unwrap_or(name) {
        "AuthenticationCanceled" => "Pairing was canceled",
        "AuthenticationFailed" => "Pairing failed: the codes did not match",
        "AuthenticationRejected" => "Pairing was refused",
        "AuthenticationTimeout" => "The device did not answer in time",
        "ConnectionAttemptFailed" => "The device did not answer. Is it on and in range?",
        "NotReady" => "Bluetooth is off",
        _ if nothing_to_connect(failure) => "The device offers nothing this computer can use",
        "Blocked" => "Bluetooth is blocked. Look for a switch or an airplane mode key.",
        "org.freedesktop.DBus.Error.UnknownObject" => "The device is gone",
        "org.freedesktop.DBus.Error.NoReply" => "The device did not answer in time",
        "org.freedesktop.DBus.Error.ServiceUnknown"
        | "org.freedesktop.DBus.Error.NameHasNoOwner" => "The Bluetooth service is not running",
        // What BlueZ says of a connection itself is a code, not a sentence.
        _ if failure.message.contains("page-timeout") => {
            "The device did not answer. Is it on and in range?"
        }
        _ if failure.message.contains("-connection-") => "The device did not take the connection",
        _ => return failure.message.clone(),
    };
    said.into()
}

#[derive(Default)]
struct State {
    /// The device being paired.
    pairing: Option<String>,
    /// Devices a connection or disconnection is under way to.
    busy: Vec<String>,
    error: Option<String>,
}

pub(crate) struct Control {
    bus: Rc<dyn Bus>,
    state: RefCell<State>,
    changed: Box<dyn Fn()>,
}

fn argument(value: impl ToVariant) -> Option<Variant> {
    Some(Variant::tuple_from_iter([value.to_variant()]))
}

impl Control {
    pub fn new(bus: Rc<dyn Bus>, changed: impl Fn() + 'static) -> Rc<Self> {
        Rc::new(Self {
            bus,
            state: RefCell::default(),
            changed: Box::new(changed),
        })
    }

    pub fn pairing(&self) -> Option<String> {
        self.state.borrow().pairing.clone()
    }

    pub fn busy(&self) -> Vec<String> {
        self.state.borrow().busy.clone()
    }

    pub fn error(&self) -> Option<String> {
        self.state.borrow().error.clone()
    }

    pub fn dismiss(&self) {
        self.state.borrow_mut().error = None;
        (self.changed)();
    }

    fn call(
        self: &Rc<Self>,
        path: &str,
        interface: &str,
        method: &str,
        arguments: Option<Variant>,
        then: impl FnOnce(&Rc<Self>, Result<(), Failure>) + 'static,
    ) {
        let weak = Rc::downgrade(self);
        let done: Done = Box::new(move |result| {
            if let Some(control) = weak.upgrade() {
                then(&control, result.map(drop));
                (control.changed)();
            }
        });
        self.bus.call(path, interface, method, arguments, done);
    }

    fn report(&self, failure: &Failure) {
        log::warn!("Bluetooth: {}", failure.message);
        self.state.borrow_mut().error = Some(explain(failure));
    }

    fn simply(
        self: &Rc<Self>,
        path: &str,
        interface: &str,
        method: &str,
        arguments: Option<Variant>,
    ) {
        self.state.borrow_mut().error = None;
        self.call(path, interface, method, arguments, |control, result| {
            if let Err(failure) = result {
                control.report(&failure);
            }
        });
        (self.changed)();
    }

    pub fn set(self: &Rc<Self>, path: &str, interface: &str, name: &str, value: Variant) {
        let arguments = Variant::tuple_from_iter([
            interface.to_variant(),
            name.to_variant(),
            Variant::from_variant(&value),
        ]);
        self.simply(path, PROPERTIES, "Set", Some(arguments));
    }

    pub fn discover(self: &Rc<Self>, adapter: &str, on: bool) {
        let method = if on {
            "StartDiscovery"
        } else {
            "StopDiscovery"
        };
        self.call(adapter, ADAPTER, method, None, move |control, result| {
            // Stopping what has stopped, or starting twice, is no news.
            if let Err(failure) = result
                && on
                && !failure.name.ends_with("InProgress")
            {
                control.report(&failure);
            }
        });
    }

    /// Pairs, then trusts and connects, which is what pairing is for.
    pub fn pair(self: &Rc<Self>, device: &str) {
        {
            let mut state = self.state.borrow_mut();
            if state.pairing.is_some() {
                return;
            }
            state.pairing = Some(device.to_owned());
            state.error = None;
        }
        let at = device.to_owned();
        self.call(device, DEVICE, "Pair", None, move |control, result| {
            // Given up meanwhile: what came of it is not news.
            if control.state.borrow().pairing.as_deref() != Some(&at) {
                return;
            }
            control.state.borrow_mut().pairing = None;
            match result {
                Ok(()) => {
                    control.set(&at, DEVICE, "Trusted", true.to_variant());
                    control.connect_paired(&at);
                }
                Err(failure) if failure.name.ends_with("AlreadyExists") => {
                    control.connect(&at, true);
                }
                Err(failure) => control.report(&failure),
            }
        });
        (self.changed)();
    }

    pub fn cancel_pairing(self: &Rc<Self>) {
        let device = self.state.borrow_mut().pairing.take();
        if let Some(device) = device {
            self.simply(&device, DEVICE, "CancelPairing", None);
        }
    }

    /// The connection after pairing. That a device offers nothing to connect
    /// to, as many phones and computers do not, takes nothing from its being
    /// paired.
    fn connect_paired(self: &Rc<Self>, device: &str) {
        self.connecting(device, true, |failure| !nothing_to_connect(failure));
    }

    pub fn connect(self: &Rc<Self>, device: &str, on: bool) {
        self.connecting(device, on, |_| true);
    }

    fn connecting(self: &Rc<Self>, device: &str, on: bool, tell: fn(&Failure) -> bool) {
        {
            let mut state = self.state.borrow_mut();
            if state.busy.iter().any(|d| d == device) {
                return;
            }
            state.busy.push(device.to_owned());
            state.error = None;
        }
        let at = device.to_owned();
        let method = if on { "Connect" } else { "Disconnect" };
        self.call(device, DEVICE, method, None, move |control, result| {
            control.state.borrow_mut().busy.retain(|d| *d != at);
            if let Err(failure) = result
                && tell(&failure)
            {
                control.report(&failure);
            }
        });
        (self.changed)();
    }

    pub fn remove(self: &Rc<Self>, adapter: &str, device: &str) {
        if let Ok(path) = ObjectPath::try_from(device.to_owned()) {
            self.simply(adapter, ADAPTER, "RemoveDevice", argument(path));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bus::fake::{Fake, refused, unit};

    fn setup() -> (Rc<Fake>, Rc<Control>) {
        let fake = Rc::new(Fake::default());
        let control = Control::new(fake.clone(), || {});
        (fake, control)
    }

    #[test]
    fn pairing_goes_on_to_trust_and_connect() {
        let (fake, control) = setup();
        control.pair("/d");
        control.pair("/e");
        assert_eq!(control.pairing().as_deref(), Some("/d"));
        fake.answer("Pair", unit());
        assert_eq!(fake.methods(), ["Pair", "Set", "Connect"]);
        assert_eq!(control.busy(), ["/d"]);
        fake.answer(
            "Connect",
            refused("org.bluez.Error.ConnectionAttemptFailed"),
        );
        assert!(control.busy().is_empty());
        assert!(control.error().unwrap().contains("in range"));
    }

    #[test]
    fn nothing_to_connect_is_told_only_when_asked_to_connect() {
        let (fake, control) = setup();
        let nothing = || refused("org.bluez.Error.NotAvailable");
        control.pair("/d");
        fake.answer("Pair", unit());
        fake.answer("Connect", nothing());
        assert_eq!(control.error(), None);
        control.connect("/d", true);
        fake.answer("Connect", nothing());
        assert!(control.error().unwrap().contains("nothing"));
        assert!(nothing_to_connect(&Failure {
            name: "org.bluez.Error.Failed".into(),
            message: "No more profiles to connect to".into(),
        }));
    }

    #[test]
    fn each_way_pairing_fails() {
        for (name, said) in [
            ("org.bluez.Error.AuthenticationFailed", "did not match"),
            ("org.bluez.Error.AuthenticationTimeout", "in time"),
            ("org.bluez.Error.AuthenticationRejected", "refused"),
            ("org.freedesktop.DBus.Error.UnknownObject", "gone"),
        ] {
            let (fake, control) = setup();
            control.pair("/d");
            fake.answer("Pair", refused(name));
            assert!(control.error().unwrap().contains(said), "{name}");
            assert_eq!(control.pairing(), None);
            control.dismiss();
            assert_eq!(control.error(), None);
        }
    }

    #[test]
    fn canceling_says_nothing_afterwards() {
        let (fake, control) = setup();
        control.pair("/d");
        control.cancel_pairing();
        fake.answer("Pair", refused("org.bluez.Error.AuthenticationCanceled"));
        assert_eq!(control.error(), None);
        assert_eq!(fake.methods(), ["Pair", "CancelPairing"]);
    }
}
