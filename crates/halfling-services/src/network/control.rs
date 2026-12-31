//! What the Network page does: connecting, with what comes of it, changing and
//! deleting saved connections.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use glib::Variant;
use glib::variant::{ObjectPath, ToVariant};

use super::hotspot;
use super::model::CONNECTION;
use super::profile::{Credentials, Profile, Security, WIFI, check_credentials};
use super::{NAME, PATH, WIRELESS};
use crate::bus::{Bus, Done};
use crate::{Failure, Secret};

const SETTINGS: &str = "org.freedesktop.NetworkManager.Settings";
const SETTINGS_PATH: &str = "/org/freedesktop/NetworkManager/Settings";

// NetworkManager's device states.
const UNAVAILABLE: u32 = 20;
const ACTIVATED: u32 = 100;
const FAILED: u32 = 120;

// And an active connection's.
const ACTIVE_UP: u32 = 2;
const ACTIVE_ENDED: u32 = 4;
/// Why it ended: disconnected, or its settings deleted, by somebody.
const ENDED_ON_PURPOSE: [u32; 2] = [2, 11];

/// Why something did not work, in words for a person.
pub fn explain(failure: &Failure) -> String {
    let name = failure.name.as_str();
    if name.ends_with("PermissionDenied")
        || name.ends_with("NotAuthorized")
        || name.ends_with("AccessDenied")
    {
        "Not allowed. Your account has to be in the networkmanager group, or allowed by polkit."
            .into()
    } else if name == "org.freedesktop.DBus.Error.ServiceUnknown"
        || name == "org.freedesktop.DBus.Error.NameHasNoOwner"
    {
        "NetworkManager is not running".into()
    } else {
        failure.message.clone()
    }
}

/// Why a device gave up, from NetworkManager's reason.
fn reason(number: u32, password: bool) -> String {
    match number {
        7..=11 if password => "The password was not accepted".into(),
        7 => "The network asked for something that was not given".into(),
        8..=11 => "The network did not let this computer on".into(),
        53 => "The network is out of range".into(),
        5 | 15..=17 => "The network gave no address".into(),
        36 => "The network device went away".into(),
        n => format!("Could not connect (NetworkManager reason {n})"),
    }
}

/// Why an active connection ended, from NetworkManager's reason.
fn ended(number: u32) -> String {
    match number {
        2 => "It was disconnected".into(),
        3 => "The network device lost its connection".into(),
        5 => "The network gave no address".into(),
        6 | 7 => "It took too long".into(),
        8 => "The VPN service could not start".into(),
        9 => "The password or key it needs was not given".into(),
        10 => "The password or key was not accepted".into(),
        11 => "The connection was deleted".into(),
        12 => "The connection it goes over failed".into(),
        n => format!("Could not connect (NetworkManager reason {n})"),
    }
}

/// How the latest wish to connect is going.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Attempt {
    #[default]
    None,
    Connecting(String),
    Failed(String, String),
}

struct Running {
    number: u64,
    name: String,
    device: String,
    /// The connection, once NetworkManager has said which.
    connection: Option<String>,
    active: Option<String>,
    /// Made for this attempt, so removed if it fails.
    added: bool,
    password: bool,
}

#[derive(Default)]
struct Cached {
    profile: Profile,
    /// Changes sent and not yet answered; what is read meanwhile is stale.
    writing: u32,
}

#[derive(Default)]
struct State {
    running: Option<Running>,
    attempt: Attempt,
    attempts: u64,
    saved: BTreeMap<String, Cached>,
    /// What the last change or deletion complained of.
    error: Option<String>,
}

pub(crate) struct Control {
    bus: Rc<dyn Bus>,
    state: RefCell<State>,
    changed: Box<dyn Fn()>,
}

fn path(text: &str) -> Option<ObjectPath> {
    ObjectPath::try_from(text.to_owned()).ok()
}

impl Control {
    pub fn new(bus: Rc<dyn Bus>, changed: impl Fn() + 'static) -> Rc<Self> {
        Rc::new(Self {
            bus,
            state: RefCell::default(),
            changed: Box::new(changed),
        })
    }

    pub fn attempt(&self) -> Attempt {
        self.state.borrow().attempt.clone()
    }

    pub fn error(&self) -> Option<String> {
        self.state.borrow().error.clone()
    }

    pub fn profiles(&self) -> BTreeMap<String, Profile> {
        self.state
            .borrow()
            .saved
            .iter()
            .filter(|(_, cached)| !cached.profile.0.is_empty())
            .map(|(path, cached)| (path.clone(), cached.profile.clone()))
            .collect()
    }

    /// A call whose failure is shown and nothing else.
    fn simply(
        self: &Rc<Self>,
        at: &str,
        interface: &str,
        method: &str,
        arguments: Option<Variant>,
    ) {
        self.state.borrow_mut().error = None;
        let weak = Rc::downgrade(self);
        let what = method.to_owned();
        self.call(at, interface, method, arguments, move |result| {
            if let (Err(failure), Some(control)) = (result, weak.upgrade()) {
                log::warn!("{what}: {}", failure.message);
                control.state.borrow_mut().error = Some(explain(&failure));
                (control.changed)();
            }
        });
        (self.changed)();
    }

    fn call(
        &self,
        at: &str,
        interface: &str,
        method: &str,
        arguments: Option<Variant>,
        done: impl FnOnce(Result<Variant, Failure>) + 'static,
    ) {
        let done: Done = Box::new(done);
        self.bus.call(at, interface, method, arguments, done);
    }

    /// The connections there are now: those not yet read are.
    pub fn follow(self: &Rc<Self>, paths: &[String]) {
        let unread: Vec<String> = {
            let mut state = self.state.borrow_mut();
            state.saved.retain(|path, _| paths.contains(path));
            paths
                .iter()
                .filter(|path| !state.saved.contains_key(*path))
                .cloned()
                .collect()
        };
        for path in unread {
            self.state
                .borrow_mut()
                .saved
                .insert(path.clone(), Cached::default());
            self.load(&path);
        }
    }

    /// Reads one connection's settings, which hold no secrets.
    pub fn load(self: &Rc<Self>, connection: &str) {
        let weak = Rc::downgrade(self);
        let at = connection.to_owned();
        self.call(connection, CONNECTION, "GetSettings", None, move |result| {
            let Some(control) = weak.upgrade() else {
                return;
            };
            match result {
                Ok(reply) if reply.n_children() == 1 => {
                    let profile = Profile::from_variant(&reply.child_value(0));
                    if let Some(cached) = control.state.borrow_mut().saved.get_mut(&at)
                        && cached.writing == 0
                    {
                        cached.profile = profile;
                    }
                    (control.changed)();
                }
                Ok(_) => {}
                Err(failure) => log::debug!("cannot read a connection: {}", failure.message),
            }
        });
    }

    /// Changes a saved connection and, if it is in use and `reconnect` is set,
    /// brings it up again so that the change takes hold.
    pub fn edit(
        self: &Rc<Self>,
        connection: &str,
        reconnect: bool,
        change: impl FnOnce(&mut Profile) -> Result<(), String>,
    ) -> Result<(), String> {
        let arguments = {
            let mut state = self.state.borrow_mut();
            state.error = None;
            let cached = state
                .saved
                .get_mut(connection)
                .ok_or("That connection is no longer there")?;
            let mut profile = cached.profile.clone();
            profile.strip_secrets();
            change(&mut profile)?;
            cached.profile = profile;
            cached.writing += 1;
            // Secrets left out are kept by NetworkManager.
            Variant::tuple_from_iter([cached.profile.to_variant()])
        };
        let weak = Rc::downgrade(self);
        let at = connection.to_owned();
        self.call(
            connection,
            CONNECTION,
            "Update",
            Some(arguments),
            move |result| {
                let Some(control) = weak.upgrade() else {
                    return;
                };
                let left = control.state.borrow_mut().saved.get_mut(&at).map(|cached| {
                    cached.writing -= 1;
                    cached.writing
                });
                match result {
                    Err(failure) => {
                        control.state.borrow_mut().error = Some(explain(&failure));
                    }
                    Ok(_) if reconnect && left == Some(0) => {
                        control.simply(PATH, NAME, "ActivateConnection", activation(&at, "/", "/"))
                    }
                    Ok(_) => {}
                }
                if left == Some(0) {
                    control.load(&at);
                }
                (control.changed)();
            },
        );
        (self.changed)();
        Ok(())
    }

    /// Makes a hotspot and starts it on `device`.
    pub fn new_hotspot(
        self: &Rc<Self>,
        device: &str,
        settings: &hotspot::Settings,
    ) -> Result<(), String> {
        hotspot::check(settings, false)?;
        let at_device = path(device).ok_or("That device is gone")?;
        let none = path("/").ok_or("That device is gone")?;
        let number = self.begin(&crate::plain(&settings.name), device, true, true);
        let arguments = Variant::tuple_from_iter([
            hotspot::profile(settings).to_variant(),
            at_device.to_variant(),
            none.to_variant(),
        ]);
        let weak = Rc::downgrade(self);
        self.call(
            PATH,
            NAME,
            "AddAndActivateConnection",
            Some(arguments),
            move |result| {
                if let Some(control) = weak.upgrade() {
                    control.started(number, result);
                }
            },
        );
        (self.changed)();
        Ok(())
    }

    /// Starts a saved hotspot on `device`, whose name is `interface`. What
    /// `settings` change is saved first; a connection that already is as they
    /// say, perhaps made with another tool, is left as it is.
    pub fn saved_hotspot(
        self: &Rc<Self>,
        connection: &str,
        device: &str,
        interface: &str,
        settings: &hotspot::Settings,
    ) -> Result<(), String> {
        let arguments = {
            let state = self.state.borrow();
            let cached = state
                .saved
                .get(connection)
                .ok_or("The hotspot's connection is no longer there")?;
            // NetworkManager ties a new one to the radio it was made on.
            let elsewhere = cached
                .profile
                .get::<String>("connection", "interface-name")
                .is_some_and(|tied| !tied.is_empty() && tied != interface);
            if !elsewhere && hotspot::is_so(&cached.profile, settings) {
                drop(state);
                self.activate(connection, device, "/");
                return Ok(());
            }
            hotspot::check(settings, true)?;
            let mut profile = cached.profile.clone();
            profile.strip_secrets();
            if elsewhere {
                profile.remove("connection", "interface-name");
            }
            hotspot::apply(&mut profile, settings);
            Variant::tuple_from_iter([profile.to_variant()])
        };
        self.state.borrow_mut().error = None;
        let weak = Rc::downgrade(self);
        let (at, device) = (connection.to_owned(), device.to_owned());
        self.call(
            connection,
            CONNECTION,
            "Update",
            Some(arguments),
            move |result| {
                let Some(control) = weak.upgrade() else {
                    return;
                };
                match result {
                    Ok(_) => {
                        control.load(&at);
                        control.activate(&at, &device, "/");
                    }
                    Err(failure) => {
                        control.state.borrow_mut().error = Some(explain(&failure));
                        (control.changed)();
                    }
                }
            },
        );
        (self.changed)();
        Ok(())
    }

    /// The saved password of a Wi-Fi connection, to be shown on request.
    pub fn password(
        self: &Rc<Self>,
        connection: &str,
        done: impl FnOnce(Result<Secret, String>) + 'static,
    ) {
        let section = "802-11-wireless-security";
        self.call(
            connection,
            CONNECTION,
            "GetSecrets",
            Some(Variant::tuple_from_iter([section.to_variant()])),
            move |result| {
                done(match result {
                    Ok(reply) if reply.n_children() == 1 => {
                        Profile::from_variant(&reply.child_value(0))
                            .get::<String>(section, "psk")
                            .map(Secret::new)
                            .ok_or_else(|| "NetworkManager has no password for it".into())
                    }
                    Ok(_) => Err("NetworkManager has no password for it".into()),
                    Err(failure) => Err(explain(&failure)),
                });
            },
        );
    }

    pub fn delete(self: &Rc<Self>, connection: &str) {
        self.simply(connection, CONNECTION, "Delete", None);
    }

    pub fn add(self: &Rc<Self>, profile: &Profile) {
        let arguments = Variant::tuple_from_iter([profile.to_variant()]);
        self.simply(SETTINGS_PATH, SETTINGS, "AddConnection", Some(arguments));
    }

    pub fn deactivate(self: &Rc<Self>, active: &str) {
        if let Some(active) = path(active) {
            let arguments = Variant::tuple_from_iter([active.to_variant()]);
            self.simply(PATH, NAME, "DeactivateConnection", Some(arguments));
        }
    }

    pub fn scan(self: &Rc<Self>, device: &str) {
        let none = glib::VariantDict::new(None).end();
        let arguments = Variant::tuple_from_iter([none]);
        // Refused when the last one was a moment ago or is still going: what
        // is found then is just as fresh, so there is nothing to tell.
        self.call(device, WIRELESS, "RequestScan", Some(arguments), |result| {
            if let Err(failure) = result {
                log::debug!("RequestScan: {}", failure.message);
            }
        });
    }

    fn begin(&self, name: &str, device: &str, added: bool, password: bool) -> u64 {
        let mut state = self.state.borrow_mut();
        state.attempts += 1;
        let number = state.attempts;
        state.running = Some(Running {
            number,
            name: name.to_owned(),
            device: device.to_owned(),
            connection: None,
            active: None,
            added,
            password,
        });
        state.attempt = Attempt::Connecting(name.to_owned());
        state.error = None;
        number
    }

    /// Brings a saved connection up on `device` (`/` for any).
    pub fn activate(self: &Rc<Self>, connection: &str, device: &str, access_point: &str) {
        let (name, password) = self
            .state
            .borrow()
            .saved
            .get(connection)
            .map(|c| {
                (
                    crate::plain(&c.profile.id()),
                    c.profile.security() != Security::Open,
                )
            })
            .unwrap_or_default();
        let number = self.begin(&name, device, false, password);
        if let Some(running) = &mut self.state.borrow_mut().running {
            running.connection = Some(connection.to_owned());
        }
        let weak = Rc::downgrade(self);
        self.call(
            PATH,
            NAME,
            "ActivateConnection",
            activation(connection, device, access_point),
            move |result| {
                if let Some(control) = weak.upgrade() {
                    control.started(number, result);
                }
            },
        );
        (self.changed)();
    }

    /// Connects to a network not yet saved, whose `ssid` the access point must
    /// have: NetworkManager numbers access points anew when it restarts, and a
    /// password must not go to the one that has the number now. A hidden
    /// network has no access point (`/`) nor `ssid`, and goes by `name`.
    pub fn connect_new(
        self: &Rc<Self>,
        name: &str,
        device: &str,
        access_point: &str,
        security: Security,
        credentials: &Credentials,
        ssid: Option<&[u8]>,
    ) -> Result<(), String> {
        check_credentials(security, credentials)?;
        let profile = if let Some(ssid) = ssid {
            let mut profile = Profile::wifi(security, credentials);
            profile.set(WIFI, "ssid", ssid.to_vec());
            profile
        } else if (1..=32).contains(&name.len()) {
            Profile::hidden(name, security, credentials)
        } else {
            return Err("A network's name has 1 to 32 bytes".into());
        };
        let (Some(at_device), Some(at_point)) = (path(device), path(access_point)) else {
            return Err("That network is gone".into());
        };
        let number = self.begin(name, device, true, *credentials != Credentials::None);
        let arguments = Variant::tuple_from_iter([
            profile.to_variant(),
            at_device.to_variant(),
            at_point.to_variant(),
        ]);
        let weak = Rc::downgrade(self);
        self.call(
            PATH,
            NAME,
            "AddAndActivateConnection",
            Some(arguments),
            move |result| {
                if let Some(control) = weak.upgrade() {
                    control.started(number, result);
                }
            },
        );
        (self.changed)();
        Ok(())
    }

    /// NetworkManager's answer to the request, not yet the outcome.
    fn started(self: &Rc<Self>, number: u64, result: Result<Variant, Failure>) {
        let mut state = self.state.borrow_mut();
        let current = state.running.as_ref().is_some_and(|r| r.number == number);
        match result {
            Ok(reply) => {
                let paths: Vec<String> = reply
                    .iter()
                    .filter_map(|child| child.str().map(str::to_owned))
                    .collect();
                if current && let Some(running) = &mut state.running {
                    // `(o)` is the active connection, `(oo)` the new one first.
                    if let [connection, active] = paths.as_slice() {
                        running.connection = Some(connection.clone());
                        running.active = Some(active.clone());
                    } else {
                        running.active = paths.first().cloned();
                    }
                }
            }
            Err(failure) => {
                if current && let Some(running) = state.running.take() {
                    state.attempt = Attempt::Failed(running.name, explain(&failure));
                }
            }
        }
        drop(state);
        (self.changed)();
    }

    /// A device went from one state to another.
    pub fn device_state(self: &Rc<Self>, device: &str, new: u32, why: u32) {
        let mut state = self.state.borrow_mut();
        // One for any device is followed by its active connection instead.
        if state.running.as_ref().is_none_or(|r| r.device != device) {
            return;
        }
        let failed = new == FAILED || (new == UNAVAILABLE && why != 0);
        if new != ACTIVATED && !failed {
            return;
        }
        let Some(running) = state.running.take() else {
            return;
        };
        if new == ACTIVATED {
            state.attempt = Attempt::None;
            drop(state);
        } else {
            state.attempt = Attempt::Failed(running.name, reason(why, running.password));
            drop(state);
            // Not left behind as if it were a network that works.
            if running.added
                && let Some(connection) = running.connection
            {
                self.delete(&connection);
            }
        }
        (self.changed)();
    }

    /// An active connection went to another state: what is asked for on any
    /// device, such as a VPN, comes up or fails there.
    pub fn active_state(&self, active: &str, new: u32, why: u32) {
        let mut state = self.state.borrow_mut();
        let of_device = match &state.running {
            Some(running) if running.active.as_deref() == Some(active) => running.device != "/",
            _ => return,
        };
        // The device tells how it went, but not that somebody called it off in
        // another program.
        if of_device && new == ACTIVE_ENDED && ENDED_ON_PURPOSE.contains(&why) {
            state.running = None;
            state.attempt = Attempt::None;
            drop(state);
            (self.changed)();
            return;
        }
        if of_device || !matches!(new, ACTIVE_UP | ACTIVE_ENDED) {
            return;
        }
        let Some(running) = state.running.take() else {
            return;
        };
        state.attempt = if new == ACTIVE_UP {
            Attempt::None
        } else {
            Attempt::Failed(running.name, ended(why))
        };
        drop(state);
        (self.changed)();
    }

    /// The person gave up.
    pub fn cancel(self: &Rc<Self>) {
        let running = self.state.borrow_mut().running.take();
        self.state.borrow_mut().attempt = Attempt::None;
        if let Some(running) = running {
            if let Some(active) = running.active {
                self.deactivate(&active);
            }
            if running.added
                && let Some(connection) = running.connection
            {
                self.delete(&connection);
            }
        }
        (self.changed)();
    }

    pub fn dismiss(&self) {
        let mut state = self.state.borrow_mut();
        state.error = None;
        if matches!(state.attempt, Attempt::Failed(..)) {
            state.attempt = Attempt::None;
        }
        drop(state);
        (self.changed)();
    }
}

fn activation(connection: &str, device: &str, access_point: &str) -> Option<Variant> {
    Some(Variant::tuple_from_iter([
        path(connection)?.to_variant(),
        path(device)?.to_variant(),
        path(access_point)?.to_variant(),
    ]))
}

#[cfg(test)]
mod tests {
    use super::super::profile::Ip;
    use super::*;
    use crate::Secret;
    use crate::bus::fake::{Fake, refused, unit};

    const HOME: Option<&[u8]> = Some(b"home");

    fn setup() -> (Rc<Fake>, Rc<Control>) {
        let fake = Rc::new(Fake::default());
        let control = Control::new(fake.clone(), || {});
        (fake, control)
    }

    fn password() -> Credentials {
        Credentials::Password(Secret::new("12345678"))
    }

    fn paths(connection: &str, active: &str) -> Result<Variant, Failure> {
        Ok(Variant::tuple_from_iter([
            path(connection).unwrap().to_variant(),
            path(active).unwrap().to_variant(),
        ]))
    }

    fn connect(control: &Rc<Control>) {
        control
            .connect_new("home", "/d/w", "/ap/1", Security::Wpa, &password(), HOME)
            .unwrap();
    }

    #[test]
    fn a_connection_that_comes_up() {
        let (fake, control) = setup();
        connect(&control);
        assert_eq!(control.attempt(), Attempt::Connecting("home".into()));
        fake.answer("AddAndActivateConnection", paths("/s/9", "/a/1"));
        // Leaving the old network is not a failure.
        control.device_state("/d/w", 110, 60);
        control.device_state("/d/w", 30, 0);
        control.device_state("/d/other", FAILED, 7);
        assert_eq!(control.attempt(), Attempt::Connecting("home".into()));
        control.device_state("/d/w", ACTIVATED, 0);
        assert_eq!(control.attempt(), Attempt::None);
        assert_eq!(fake.methods(), ["AddAndActivateConnection"]);
    }

    #[test]
    fn every_way_it_fails_is_said_and_a_new_connection_removed() {
        for (why, said) in [
            (7, "password"),
            (8, "password"),
            (11, "password"),
            (53, "out of range"),
            (17, "no address"),
            (36, "went away"),
            (99, "99"),
        ] {
            let (fake, control) = setup();
            connect(&control);
            fake.answer("AddAndActivateConnection", paths("/s/9", "/a/1"));
            control.device_state("/d/w", FAILED, why);
            let Attempt::Failed(name, message) = control.attempt() else {
                panic!("{why}");
            };
            assert_eq!(name, "home");
            assert!(message.contains(said), "{message}");
            assert_eq!(fake.methods(), ["AddAndActivateConnection", "Delete"]);
        }
    }

    #[test]
    fn a_saved_connection_stays_and_a_refusal_is_explained() {
        let (fake, control) = setup();
        control.activate("/s/1", "/d/w", "/");
        control.device_state("/d/w", FAILED, 7);
        assert_eq!(fake.methods(), ["ActivateConnection"]);
        let (fake, control) = setup();
        connect(&control);
        fake.answer(
            "AddAndActivateConnection",
            refused("org.freedesktop.NetworkManager.PermissionDenied"),
        );
        assert!(matches!(control.attempt(), Attempt::Failed(_, m) if m.contains("group")));
        // Nothing was made.
        assert_eq!(fake.methods(), ["AddAndActivateConnection"]);
        control.dismiss();
        assert_eq!(control.attempt(), Attempt::None);
    }

    #[test]
    fn an_attempt_called_off_elsewhere_is_over() {
        for (why, over) in [(2, true), (11, true), (9, false)] {
            let (fake, control) = setup();
            connect(&control);
            fake.answer("AddAndActivateConnection", paths("/s/9", "/a/1"));
            control.active_state("/a/0", ACTIVE_ENDED, why);
            assert!(matches!(control.attempt(), Attempt::Connecting(_)));
            control.active_state("/a/1", ACTIVE_ENDED, why);
            assert_eq!(control.attempt() == Attempt::None, over, "{why}");
        }
    }

    #[test]
    fn a_vpn_is_followed_by_its_active_connection() {
        let start = || {
            let (fake, control) = setup();
            control.activate("/s/1", "/", "/");
            fake.answer(
                "ActivateConnection",
                Ok(Variant::tuple_from_iter([path("/a/7")
                    .unwrap()
                    .to_variant()])),
            );
            // Some other device or connection says nothing about it.
            control.device_state("/d/w", ACTIVATED, 0);
            control.active_state("/a/6", ACTIVE_ENDED, 2);
            control.active_state("/a/7", 1, 0);
            assert!(matches!(control.attempt(), Attempt::Connecting(_)));
            control
        };
        let control = start();
        control.active_state("/a/7", ACTIVE_UP, 1);
        assert_eq!(control.attempt(), Attempt::None);
        let control = start();
        control.active_state("/a/7", ACTIVE_ENDED, 9);
        assert!(matches!(control.attempt(), Attempt::Failed(_, m) if m.contains("not given")));
    }

    #[test]
    fn a_scan_refused_is_no_news() {
        let (fake, control) = setup();
        control.scan("/d/w");
        fake.answer("RequestScan", refused("x.NotAllowed"));
        assert_eq!(control.error(), None);
    }

    #[test]
    fn giving_up_and_a_late_answer() {
        let (fake, control) = setup();
        connect(&control);
        control.cancel();
        assert_eq!(control.attempt(), Attempt::None);
        fake.answer("AddAndActivateConnection", paths("/s/9", "/a/1"));
        control.device_state("/d/w", FAILED, 7);
        assert_eq!(control.attempt(), Attempt::None);
    }

    #[test]
    fn nothing_is_sent_that_cannot_work() {
        let (fake, control) = setup();
        let short = Credentials::Password(Secret::new("x"));
        assert!(
            control
                .connect_new("home", "/d/w", "/ap/1", Security::Wpa, &short, HOME)
                .is_err()
        );
        assert!(
            control
                .connect_new("", "/d/w", "/", Security::Open, &Credentials::None, None)
                .is_err()
        );
        assert!(fake.methods().is_empty());
    }

    #[test]
    fn the_password_goes_with_the_name_of_its_network() {
        let (fake, control) = setup();
        connect(&control);
        let sent = fake.arguments("AddAndActivateConnection");
        let sent = Profile::from_variant(&sent.child_value(0));
        assert_eq!(sent.ssid().as_deref(), HOME);
        assert_eq!(sent.get::<bool>(WIFI, "hidden"), None);
    }

    #[test]
    fn two_quick_changes_both_stay() {
        let (fake, control) = setup();
        control.follow(&["/s/1".to_owned()]);
        let mut profile = Profile::default();
        profile.set("connection", "id", "home");
        let reply = Variant::tuple_from_iter([profile.to_variant()]);
        fake.answer("GetSettings", Ok(reply.clone()));
        control
            .edit("/s/1", false, |p| {
                p.set_autoconnect(false);
                Ok(())
            })
            .unwrap();
        // Something else makes it read while the change is under way.
        control.load("/s/1");
        fake.answer("GetSettings", Ok(reply));
        control
            .edit("/s/1", false, |p| {
                p.set_metered(super::super::profile::Metered::Yes);
                Ok(())
            })
            .unwrap();
        let sent = Profile::from_variant(&fake.arguments("Update").child_value(0));
        assert!(!sent.autoconnect());
        fake.answer("Update", unit());
        fake.answer("Update", refused("x.Failed"));
        assert_eq!(control.error().as_deref(), Some("refused"));
        // Read again once nothing is on its way.
        assert_eq!(fake.methods().last().unwrap(), "GetSettings");
        // A wrong value changes nothing and sends nothing.
        let before = fake.methods().len();
        let wrong = Ip {
            how: super::super::profile::Addressing::Manual,
            ..Ip::default()
        };
        assert!(
            control
                .edit("/s/1", false, |p| p
                    .set_ip(super::super::profile::Family::V4, &wrong))
                .is_err()
        );
        assert_eq!(fake.methods().len(), before);
    }

    #[test]
    fn a_change_to_wireguard_never_carries_a_key() {
        use glib::VariantDict;
        let (fake, control) = setup();
        control.follow(&["/s/1".to_owned()]);
        let mut profile = Profile::default();
        profile.set("connection", "id", "wg");
        profile.set("connection", "type", "wireguard");
        // Not what NetworkManager answers GetSettings with, but should it.
        profile.set("wireguard", "private-key", "PRIVATE");
        profile.set("wireguard", "listen-port", 51820u32);
        let peer = VariantDict::new(None);
        peer.insert("public-key", "PUBLIC");
        peer.insert("endpoint", "host:1");
        peer.insert("preshared-key", "SHARED");
        profile.set_variant(
            "wireguard",
            "peers",
            Variant::array_from_iter_with_type(glib::VariantTy::VARDICT, [peer.end()]),
        );
        profile.set("ipv4", "method", "manual");
        fake.answer(
            "GetSettings",
            Ok(Variant::tuple_from_iter([profile.to_variant()])),
        );
        control
            .edit("/s/1", false, |p| {
                p.set_id(" home ")?;
                p.set_autoconnect(false);
                p.set_ip(
                    super::super::profile::Family::V6,
                    &Ip {
                        how: super::super::profile::Addressing::Disabled,
                        ..Ip::default()
                    },
                )
            })
            .unwrap();
        let sent = fake.arguments("Update").print(true).to_string();
        for secret in ["private-key", "PRIVATE", "preshared-key", "SHARED"] {
            assert!(!sent.contains(secret), "{sent}");
        }
        for kept in ["PUBLIC", "host:1", "51820", "home"] {
            assert!(sent.contains(kept), "{sent}");
        }
        assert!(control.edit("/s/1", false, |p| p.set_id("  ")).is_err());
    }

    #[test]
    fn a_hotspot_is_made_started_changed_and_asked_for_its_password() {
        let settings = |password: Option<&str>| hotspot::Settings {
            name: "den".into(),
            password: password.map(Secret::new),
            band: hotspot::Band::Automatic,
        };
        let (fake, control) = setup();
        assert!(control.new_hotspot("/d/w", &settings(None)).is_err());
        assert!(fake.methods().is_empty());
        control
            .new_hotspot("/d/w", &settings(Some("correct horse")))
            .unwrap();
        let sent = fake.arguments("AddAndActivateConnection");
        let profile = Profile::from_variant(&sent.child_value(0));
        assert!(hotspot::is_hotspot(&profile));
        // One that fails is not left behind.
        fake.answer("AddAndActivateConnection", paths("/s/9", "/a/1"));
        control.device_state("/d/w", FAILED, 5);
        assert_eq!(fake.methods(), ["AddAndActivateConnection", "Delete"]);

        let (fake, control) = setup();
        control.follow(&["/s/1".to_owned()]);
        let reply = Variant::tuple_from_iter([profile.to_variant()]);
        fake.answer("GetSettings", Ok(reply));
        control
            .saved_hotspot("/s/1", "/d/w", "wlan0", &settings(None))
            .unwrap();
        // Nothing to change: only started.
        assert!(!fake.methods().contains(&"Update".to_owned()));
        assert!(fake.methods().contains(&"ActivateConnection".to_owned()));

        let (fake, control) = setup();
        control.follow(&["/s/1".to_owned()]);
        let mut tied = profile.clone();
        tied.set("connection", "interface-name", "wlan1");
        let reply = Variant::tuple_from_iter([tied.to_variant()]);
        fake.answer("GetSettings", Ok(reply));
        control
            .saved_hotspot("/s/1", "/d/w", "wlan0", &settings(None))
            .unwrap();
        let sent = fake.arguments("Update").print(true).to_string();
        assert!(!sent.contains("correct horse"), "{sent}");
        assert!(!sent.contains("wlan1"), "{sent}");
        // Started only once the change is saved.
        assert!(!fake.methods().contains(&"ActivateConnection".to_owned()));
        fake.answer("Update", unit());
        assert!(fake.methods().contains(&"ActivateConnection".to_owned()));

        let got = Rc::new(RefCell::new(None));
        let kept = got.clone();
        control.password("/s/1", move |found| *kept.borrow_mut() = Some(found));
        let mut secrets = Profile::default();
        secrets.set("802-11-wireless-security", "psk", "correct horse");
        fake.answer(
            "GetSecrets",
            Ok(Variant::tuple_from_iter([secrets.to_variant()])),
        );
        let found = got.borrow_mut().take().unwrap().unwrap();
        assert_eq!(found.expose(), "correct horse");
        assert!(!format!("{found:?}").contains("horse"));
    }

    #[test]
    fn connections_that_go_are_forgotten() {
        let (fake, control) = setup();
        control.follow(&["/s/1".to_owned(), "/s/2".to_owned()]);
        control.follow(&["/s/2".to_owned()]);
        let mut profile = Profile::default();
        profile.set("connection", "id", "x");
        let reply = Variant::tuple_from_iter([profile.to_variant()]);
        // The answer for the one that went is dropped.
        fake.answer("GetSettings", Ok(reply.clone()));
        fake.answer("GetSettings", Ok(reply));
        assert_eq!(control.profiles().len(), 1);
        assert!(control.edit("/s/1", false, |_| Ok(())).is_err());
    }
}
