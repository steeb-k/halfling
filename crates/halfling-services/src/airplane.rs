//! Airplane mode: Wi-Fi, mobile broadband and Bluetooth off at once, and
//! afterwards exactly what was on before. The radios are switched where
//! NetworkManager and BlueZ offer it. What was on is kept in a file, so that
//! it outlives this program. Without a usable note, leaving the mode switches
//! nothing on.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::BTreeMap;
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gio::prelude::*;
use glib::variant::ToVariant;
use serde::{Deserialize, Serialize};

use crate::bus::{self, Bus};
use crate::objects::{Mirror, Objects};
use crate::store::Store;
use crate::{Failure, Subscription};

const NM: &str = "org.freedesktop.NetworkManager";
const NM_PATH: &str = "/org/freedesktop/NetworkManager";
const BLUEZ: &str = "org.bluez";
const ADAPTER: &str = "org.bluez.Adapter1";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
/// NetworkManager's device type of a modem.
const MODEM: u32 = 8;
/// How long radios get to follow a press before what they say is shown again.
const SETTLING: Duration = Duration::from_secs(4);
/// How long after an adapter came BlueZ may be the one that switches it on.
const NEW: Duration = Duration::from_secs(6);
/// What is said when the mode ends and there is nothing to go by.
pub const LEFT_OFF: &str = "Radios were left off; turn on the ones you want";

/// One radio.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Radio {
    /// Switched on in software.
    pub on: bool,
    /// Held off by a switch or the firmware.
    pub blocked: bool,
}

impl Radio {
    fn transmits(self) -> bool {
        self.on && !self.blocked
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Adapter {
    path: String,
    radio: Radio,
}

/// The radios there are.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Radios {
    wifi: Option<Radio>,
    wwan: Option<Radio>,
    /// By address, which stays where an object path may not.
    bluetooth: BTreeMap<String, Adapter>,
}

impl Radios {
    fn all(&self) -> impl Iterator<Item = (&str, Radio)> {
        self.wifi
            .map(|radio| ("wifi", radio))
            .into_iter()
            .chain(self.wwan.map(|radio| ("wwan", radio)))
            .chain(
                self.bluetooth
                    .iter()
                    .map(|(address, one)| (address.as_str(), one.radio)),
            )
    }

    /// There are radios and none of them may transmit.
    pub fn airplane(&self) -> bool {
        self.all().next().is_some() && !self.all().any(|(_, radio)| radio.transmits())
    }

    /// In airplane mode with nothing that software could switch back on.
    fn blocked(&self) -> bool {
        self.airplane() && self.all().all(|(_, radio)| radio.blocked)
    }
}

impl Radios {
    /// As it will be once `changes` are done.
    fn expect(&mut self, changes: &[Change]) {
        for change in changes {
            match change {
                Change::Wifi(on) => {
                    if let Some(radio) = &mut self.wifi {
                        radio.on = *on;
                    }
                }
                Change::Wwan(on) => {
                    if let Some(radio) = &mut self.wwan {
                        radio.on = *on;
                    }
                }
                Change::Bluetooth(path, on) => {
                    for adapter in self.bluetooth.values_mut() {
                        if adapter.path == *path {
                            adapter.radio.on = *on;
                        }
                    }
                }
            }
        }
    }
}

/// What was on when airplane mode was switched on.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Saved {
    #[serde(default)]
    wifi: bool,
    #[serde(default)]
    wwan: bool,
    #[serde(default)]
    bluetooth: Vec<String>,
}

/// One radio to be switched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Wifi(bool),
    Wwan(bool),
    Bluetooth(String, bool),
}

/// What is to be remembered and done to switch airplane mode on.
fn enter(radios: &Radios) -> (Saved, Vec<Change>) {
    let mut saved = Saved::default();
    let mut changes = Vec::new();
    if radios.wifi.is_some_and(|radio| radio.on) {
        saved.wifi = true;
        changes.push(Change::Wifi(false));
    }
    if radios.wwan.is_some_and(|radio| radio.on) {
        saved.wwan = true;
        changes.push(Change::Wwan(false));
    }
    for (address, adapter) in &radios.bluetooth {
        if adapter.radio.on {
            saved.bluetooth.push(address.clone());
            changes.push(Change::Bluetooth(adapter.path.clone(), false));
        }
    }
    (saved, changes)
}

/// What is to be done to leave it. `None` without a note of what was on, or
/// with one that names nothing still there: nothing is switched on then.
fn leave(radios: &Radios, saved: Option<&Saved>) -> Option<Vec<Change>> {
    let there = |saved: &&Saved| {
        saved.wifi && radios.wifi.is_some()
            || saved.wwan && radios.wwan.is_some()
            || saved
                .bluetooth
                .iter()
                .any(|address| radios.bluetooth.contains_key(address))
    };
    let saved = saved.filter(there)?;
    let mut changes = Vec::new();
    // A blocked radio is still told: it comes on when the block is lifted.
    // BlueZ refuses that, so it is left out.
    if radios.wifi.is_some() && saved.wifi {
        changes.push(Change::Wifi(true));
    }
    if radios.wwan.is_some() && saved.wwan {
        changes.push(Change::Wwan(true));
    }
    for (address, adapter) in &radios.bluetooth {
        if !adapter.radio.blocked && saved.bluetooth.contains(address) {
            changes.push(Change::Bluetooth(adapter.path.clone(), true));
        }
    }
    Some(changes)
}

/// Whether somebody else ended airplane mode: all was off, and one of those
/// radios is on now. A `new` one says nothing.
fn ended(before: &Radios, now: &Radios, new: impl Fn(&str) -> bool) -> bool {
    before.airplane()
        && now.all().any(|(name, radio)| {
            radio.transmits() && !new(name) && before.all().any(|(known, _)| known == name)
        })
}

/// Bluetooth adapters that have just come and are now switched on, while
/// everything else is off: BlueZ does that by itself with every adapter it
/// finds, at a boot in airplane mode or as one returns after a sleep.
fn woken(before: &Radios, now: &Radios, new: impl Fn(&str) -> bool) -> Vec<Change> {
    let elsewhere = now
        .all()
        .any(|(name, radio)| radio.transmits() && !(now.bluetooth.contains_key(name) && new(name)));
    if elsewhere {
        return Vec::new();
    }
    now.bluetooth
        .iter()
        .filter(|(address, adapter)| {
            let was_on = |known: &Adapter| known.radio.transmits();
            adapter.radio.transmits() && !before.bluetooth.get(*address).is_some_and(was_on)
        })
        .map(|(_, adapter)| Change::Bluetooth(adapter.path.clone(), false))
        .collect()
}

fn read_file(file: &Path) -> Option<Saved> {
    serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()
}

fn write_file(file: &Path, saved: &Saved) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let temporary = file.with_extension("new");
    let mut out = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&temporary)?;
    out.write_all(&serde_json::to_vec(saved)?)?;
    drop(out);
    std::fs::rename(temporary, file)
}

fn remove_file(file: &Path) {
    if let Err(error) = std::fs::remove_file(file)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        log::warn!("cannot remove the note of what was on: {error}");
    }
}

/// Kept beside the note: the mode was ended with every radio left off, which
/// the radios alone would show as the mode still on.
fn left_file(file: &Path) -> PathBuf {
    file.with_extension("left-off")
}

/// The deciding part, apart from where the radios are read from.
struct Switch {
    file: Option<PathBuf>,
    network: Rc<dyn Bus>,
    bluetooth: Rc<dyn Bus>,
    /// The radios as last seen.
    seen: RefCell<Radios>,
    /// What was pressed, and when.
    pressed: RefCell<Option<(bool, Instant)>>,
    /// What the last press sent, and when: the radios follow one by one.
    asked: RefCell<Option<(Vec<Change>, Instant)>>,
    /// When each Bluetooth adapter came.
    came: RefCell<BTreeMap<String, Instant>>,
    /// Switches off again what BlueZ switched on: for one process alone.
    keeps: bool,
    error: RefCell<Option<String>>,
    /// Stands in for the file where there is nowhere to keep one.
    left: Cell<bool>,
    changed: Box<dyn Fn()>,
}

impl Switch {
    fn left(&self) -> bool {
        match &self.file {
            Some(file) => left_file(file).exists(),
            None => self.left.get(),
        }
    }

    fn set_left(&self, left: bool) {
        self.left.set(left);
        let Some(file) = self.file.as_deref().map(left_file) else {
            return;
        };
        if !left {
            remove_file(&file);
            return;
        }
        let written = file
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&file, ""));
        if let Err(error) = written {
            log::warn!("cannot note that the radios were left off: {error}");
        }
    }

    fn observe(self: &Rc<Self>, radios: Radios, now: Instant) {
        let settling = self
            .pressed
            .borrow()
            .is_some_and(|(_, at)| now.duration_since(at) < SETTLING);
        let before = self.seen.replace(radios.clone());
        // A radio is on again: that the others were left off is over with.
        if radios.all().next().is_some() && !radios.airplane() && self.left() {
            self.set_left(false);
        }
        let mut came = self.came.borrow_mut();
        came.retain(|address, _| radios.bluetooth.contains_key(address));
        for address in radios.bluetooth.keys() {
            came.entry(address.clone()).or_insert(now);
        }
        let new = |address: &str| {
            came.get(address)
                .is_some_and(|at| now.duration_since(*at) < NEW)
        };
        let Some(file) = self.file.as_deref().filter(|_| !settling) else {
            return;
        };
        if ended(&before, &radios, new) {
            remove_file(file);
            return;
        }
        if !self.keeps {
            return;
        }
        let woken = woken(&before, &radios, new);
        if !woken.is_empty() && read_file(file).is_some() {
            for change in woken {
                self.send(change);
            }
        }
    }

    fn state(&self, now: Instant) -> State {
        let seen = self.seen.borrow();
        let mut pressed = self.pressed.borrow_mut();
        let on = match *pressed {
            Some((wanted, at))
                if now.duration_since(at) < SETTLING && wanted != seen.airplane() =>
            {
                wanted
            }
            _ => {
                *pressed = None;
                seen.airplane() && !self.left()
            }
        };
        State {
            available: seen.all().next().is_some(),
            on,
            blocked: on && seen.blocked(),
            left_off: seen.airplane() && self.left(),
            error: self.error.borrow().clone(),
        }
    }

    fn set(self: &Rc<Self>, on: bool, now: Instant) {
        let mut radios = self.seen.borrow().clone();
        if let Some((changes, at)) = &*self.asked.borrow()
            && now.duration_since(*at) < SETTLING
        {
            radios.expect(changes);
        }
        self.error.replace(None);
        self.set_left(false);
        let changes = if on {
            let (saved, changes) = enter(&radios);
            // Kept before anything is switched: after, it cannot be told.
            if !changes.is_empty()
                && let Some(file) = &self.file
                && let Err(error) = write_file(file, &saved)
            {
                log::warn!("cannot keep what was on: {error}");
            }
            changes
        } else {
            let saved = self.file.as_deref().and_then(read_file);
            if let Some(file) = &self.file {
                remove_file(file);
            }
            leave(&radios, saved.as_ref()).unwrap_or_else(|| {
                // Nothing to say if something else has ended it already.
                self.set_left(radios.airplane());
                Vec::new()
            })
        };
        self.pressed.replace(Some((on, now)));
        self.asked.replace(Some((changes.clone(), now)));
        for change in changes {
            self.send(change);
        }
        (self.changed)();
    }

    fn send(self: &Rc<Self>, change: Change) {
        let (bus, path, interface, property, value) = match change {
            Change::Wifi(on) => (&self.network, NM_PATH.to_owned(), NM, "WirelessEnabled", on),
            Change::Wwan(on) => (&self.network, NM_PATH.to_owned(), NM, "WwanEnabled", on),
            Change::Bluetooth(path, on) => (&self.bluetooth, path, ADAPTER, "Powered", on),
        };
        let weak = Rc::downgrade(self);
        bus.call(
            &path,
            PROPERTIES,
            "Set",
            Some((interface, property, value.to_variant()).to_variant()),
            Box::new(move |result| {
                if let (Err(failure), Some(switch)) = (result, weak.upgrade()) {
                    switch.failed(&failure);
                }
            }),
        );
    }

    fn failed(&self, failure: &Failure) {
        log::warn!("cannot switch a radio: {}", failure.message);
        self.pressed.replace(None);
        self.error.replace(Some(failure.message.clone()));
        (self.changed)();
    }
}

/// The radios, from what the two daemons publish.
fn radios(network: Option<&Objects>, bluetooth: Option<&Objects>) -> Radios {
    let mut found = Radios::default();
    if let Some(objects) = network {
        let flag = |name| objects.property::<bool>(NM_PATH, NM, name);
        let devices: Vec<u32> = objects
            .with("org.freedesktop.NetworkManager.Device")
            .filter_map(|(_, device)| device.get("DeviceType")?.get::<u32>())
            .collect();
        let radio = |enabled, hardware| {
            Some(Radio {
                on: flag(enabled)?,
                blocked: !flag(hardware).unwrap_or(true),
            })
        };
        if devices.contains(&2) {
            found.wifi = radio("WirelessEnabled", "WirelessHardwareEnabled");
        }
        if devices.contains(&MODEM) {
            found.wwan = radio("WwanEnabled", "WwanHardwareEnabled");
        }
    }
    if let Some(objects) = bluetooth {
        for (path, adapter) in objects.with(ADAPTER) {
            let text = |name: &str| adapter.get(name).and_then(glib::Variant::str);
            let address = text("Address").unwrap_or(path).to_owned();
            let radio = Radio {
                on: adapter
                    .get("Powered")
                    .and_then(glib::Variant::get::<bool>)
                    .unwrap_or_default(),
                blocked: text("PowerState") == Some("off-blocked"),
            };
            found.bluetooth.insert(
                address,
                Adapter {
                    path: path.to_owned(),
                    radio,
                },
            );
        }
    }
    found
}

/// What the switch shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    /// There is a radio.
    pub available: bool,
    pub on: bool,
    /// On, and a hardware switch or the firmware holds it so.
    pub blocked: bool,
    /// The mode was ended without knowing what had been on, and every radio
    /// is still off: [`LEFT_OFF`] is to be said.
    pub left_off: bool,
    /// Why the last press did not do all it should.
    pub error: Option<String>,
}

struct Inner {
    store: Store<State>,
    switch: Rc<Switch>,
    network: OnceCell<Mirror>,
    bluetooth: OnceCell<Mirror>,
    /// The shell and the settings application tell each other through it.
    _left: Option<gio::FileMonitor>,
}

#[derive(Clone)]
pub struct Airplane(Rc<Inner>);

impl Airplane {
    /// What was on is kept in `state_dir`. The shell, which always runs, also
    /// `keeps` the mode where BlueZ would end it by itself.
    pub fn new(state_dir: Option<&Path>, keeps: bool) -> Self {
        let store = Store::<State>::new();
        let notify = store.notifier();
        let switch = Rc::new(Switch {
            file: state_dir.map(|dir| dir.join("airplane.json")),
            network: Rc::new(bus::System(NM)),
            bluetooth: Rc::new(bus::System(BLUEZ)),
            seen: RefCell::default(),
            pressed: RefCell::default(),
            asked: RefCell::default(),
            came: RefCell::default(),
            keeps,
            error: RefCell::default(),
            left: Cell::new(false),
            changed: Box::new(notify),
        });
        let left = switch.file.as_deref().map(left_file).and_then(|file| {
            gio::File::for_path(file)
                .monitor_file(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE)
                .map_err(|error| log::warn!("cannot watch the airplane mode files: {error}"))
                .ok()
        });
        if let Some(monitor) = &left {
            let changed = store.notifier();
            monitor.connect_changed(move |_, _, _, _| changed());
        }
        let inner = Rc::new(Inner {
            store: store.clone(),
            switch,
            network: OnceCell::new(),
            bluetooth: OnceCell::new(),
            _left: left,
        });
        let weak = Rc::downgrade(&inner);
        store.set_reader(move || weak.upgrade().map(|inner| read(&inner)).unwrap_or_default());
        let changed = store.notifier();
        let network = Mirror::new(NM, "/org/freedesktop", changed.clone());
        // The cells are still empty.
        let _ = inner.network.set(network);
        let _ = inner.bluetooth.set(Mirror::new(BLUEZ, "/", changed));
        Self(inner)
    }

    pub fn state(&self) -> State {
        self.0.store.get()
    }

    pub fn subscribe(&self, callback: impl Fn(&State) + 'static) -> Subscription {
        self.0.store.subscribe(callback)
    }

    pub fn set(&self, on: bool) {
        self.0.switch.set(on, Instant::now());
        self.0.store.refresh();
        self.0.store.refresh_after(SETTLING);
    }
}

fn read(inner: &Inner) -> State {
    let now = Instant::now();
    let network = inner.network.get();
    let bluetooth = inner.bluetooth.get();
    let found = match (network, bluetooth) {
        (Some(network), Some(bluetooth)) => {
            // Either daemon may be missing.
            let with = |network: Option<&Objects>| {
                bluetooth
                    .read(|bluetooth| radios(network, Some(bluetooth)))
                    .unwrap_or_else(|| radios(network, None))
            };
            network
                .read(|network| with(Some(network)))
                .unwrap_or_else(|| with(None))
        }
        _ => Radios::default(),
    };
    inner.switch.observe(found, now);
    inner.switch.state(now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bus::fake::{Fake, refused};
    use crate::objects::tests::managed;

    fn radio(on: bool) -> Radio {
        Radio { on, blocked: false }
    }

    fn radios_of(wifi: Option<bool>, wwan: Option<bool>, bluetooth: &[(&str, bool)]) -> Radios {
        Radios {
            wifi: wifi.map(radio),
            wwan: wwan.map(radio),
            bluetooth: bluetooth
                .iter()
                .map(|&(address, on)| {
                    let adapter = Adapter {
                        path: format!("/org/bluez/{address}"),
                        radio: radio(on),
                    };
                    (address.to_owned(), adapter)
                })
                .collect(),
        }
    }

    struct Setup {
        dir: PathBuf,
        network: Rc<Fake>,
        bluetooth: Rc<Fake>,
        switch: Rc<Switch>,
    }

    impl Drop for Setup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn setup(name: &str) -> Setup {
        let dir =
            std::env::temp_dir().join(format!("halfling-airplane-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let network = Rc::new(Fake::default());
        let bluetooth = Rc::new(Fake::default());
        let switch = switch_in(&dir, &network, &bluetooth);
        Setup {
            dir,
            network,
            bluetooth,
            switch,
        }
    }

    fn switch_in(dir: &Path, network: &Rc<Fake>, bluetooth: &Rc<Fake>) -> Rc<Switch> {
        Rc::new(Switch {
            file: Some(dir.join("airplane.json")),
            network: network.clone(),
            bluetooth: bluetooth.clone(),
            seen: RefCell::default(),
            pressed: RefCell::default(),
            asked: RefCell::default(),
            came: RefCell::default(),
            keeps: true,
            error: RefCell::default(),
            left: Cell::new(false),
            changed: Box::new(|| {}),
        })
    }

    /// What was sent: the property and the value.
    fn sent(fake: &Fake) -> Vec<String> {
        fake.0
            .borrow()
            .iter()
            .map(|call| {
                let arguments = call.arguments.as_ref().unwrap();
                format!(
                    "{}={}",
                    arguments.child_value(1).str().unwrap(),
                    arguments
                        .child_value(2)
                        .as_variant()
                        .unwrap()
                        .get::<bool>()
                        .unwrap()
                )
            })
            .collect()
    }

    #[test]
    fn on_again_before_the_radios_have_followed_forgets_none() {
        let s = setup("hasty");
        let now = Instant::now();
        s.switch.observe(
            radios_of(Some(true), None, &[("A", true), ("B", false)]),
            now,
        );
        s.switch.set(true, now);
        let off = radios_of(Some(false), None, &[("A", false), ("B", false)]);
        s.switch.observe(off.clone(), now);
        s.switch.set(false, now);
        // Wi-Fi is back, Bluetooth not yet.
        s.switch.observe(
            radios_of(Some(true), None, &[("A", false), ("B", false)]),
            now,
        );
        s.switch.state(now);
        s.switch.set(true, now);
        let saved = read_file(&s.dir.join("airplane.json")).unwrap();
        assert!(saved.wifi);
        assert_eq!(saved.bluetooth, ["A"]);
        assert_eq!(
            sent(&s.bluetooth),
            ["Powered=false", "Powered=true", "Powered=false"]
        );
    }

    #[test]
    fn bluetooth_that_starts_by_itself_goes_off_again_only_in_airplane_mode() {
        let s = setup("boot");
        let now = Instant::now();
        let all = radios_of(Some(false), None, &[("A", true)]);
        // No note: Bluetooth on and Wi-Fi off is what was wanted.
        s.switch.observe(all.clone(), now);
        assert!(sent(&s.bluetooth).is_empty());

        let file = s.dir.join("airplane.json");
        write_file(&file, &Saved::default()).unwrap();
        let mode = std::os::unix::fs::PermissionsExt::mode(
            &std::fs::metadata(&file).unwrap().permissions(),
        );
        assert_eq!(mode & 0o777, 0o600);
        let after = switch_in(&s.dir, &s.network, &s.bluetooth);
        after.observe(all, now);
        assert_eq!(sent(&s.bluetooth), ["Powered=false"]);
        assert!(file.exists());
        // Back after a sleep, off at first.
        let off = radios_of(Some(false), None, &[("A", false)]);
        let on = radios_of(Some(false), None, &[("A", true)]);
        after.observe(radios_of(Some(false), None, &[]), now);
        after.observe(off.clone(), now);
        after.observe(on.clone(), now);
        assert_eq!(sent(&s.bluetooth), ["Powered=false"; 2]);
        assert!(file.exists());
        // There for a while and switched on by somebody: that ends it.
        after.observe(off, now);
        after.observe(on, now + NEW);
        assert_eq!(sent(&s.bluetooth).len(), 2);
        assert!(!file.exists());

        // Wi-Fi is on: not airplane mode.
        write_file(&file, &Saved::default()).unwrap();
        let after = switch_in(&s.dir, &s.network, &s.bluetooth);
        after.observe(radios_of(Some(true), None, &[("A", true)]), now);
        assert_eq!(sent(&s.bluetooth).len(), 2);
    }

    #[test]
    fn what_was_on_comes_back_and_nothing_else() {
        let s = setup("restore");
        let now = Instant::now();
        s.switch.observe(
            radios_of(Some(true), Some(false), &[("A", true), ("B", false)]),
            now,
        );
        s.switch.set(true, now);
        assert_eq!(sent(&s.network), ["WirelessEnabled=false"]);
        assert_eq!(sent(&s.bluetooth), ["Powered=false"]);
        // Shown as pressed while the radios follow.
        assert!(s.switch.state(now).on);
        let off = radios_of(Some(false), Some(false), &[("A", false), ("B", false)]);
        s.switch.observe(off.clone(), now);
        assert!(s.switch.state(now).on);

        // Another run of the program reads the note.
        let network = Rc::new(Fake::default());
        let bluetooth = Rc::new(Fake::default());
        let again = switch_in(&s.dir, &network, &bluetooth);
        again.observe(off, now);
        again.set(false, now);
        assert_eq!(sent(&network), ["WirelessEnabled=true"]);
        assert_eq!(sent(&bluetooth), ["Powered=true"]);
        assert_eq!(bluetooth.0.borrow()[0].path, "/org/bluez/A");
        assert!(!s.dir.join("airplane.json").exists());
    }

    #[test]
    fn a_radio_switched_on_elsewhere_ends_it_and_forgets_the_note() {
        let s = setup("outside");
        let start = Instant::now();
        let later = start + SETTLING * 2;
        s.switch
            .observe(radios_of(Some(true), None, &[("A", true)]), start);
        s.switch.set(true, start);
        // One radio after the other goes off: not an end.
        s.switch
            .observe(radios_of(Some(false), None, &[("A", true)]), start);
        assert!(s.dir.join("airplane.json").exists());
        s.switch
            .observe(radios_of(Some(false), None, &[("A", false)]), later);
        assert!(s.switch.state(later).on);
        s.switch
            .observe(radios_of(Some(true), None, &[("A", false)]), later);
        assert!(!s.switch.state(later).on);
        assert!(!s.dir.join("airplane.json").exists());
    }

    #[test]
    fn a_radio_that_only_appears_keeps_the_note() {
        let s = setup("appears");
        let now = Instant::now();
        write_file(
            &s.dir.join("airplane.json"),
            &Saved {
                wifi: true,
                ..Saved::default()
            },
        )
        .unwrap();
        // BlueZ answers first, NetworkManager's Wi-Fi a moment later.
        s.switch
            .observe(radios_of(None, None, &[("A", false)]), now);
        s.switch
            .observe(radios_of(Some(true), None, &[("A", false)]), now);
        assert!(s.dir.join("airplane.json").exists());
    }

    #[test]
    fn radios_that_changed_underneath_are_taken_as_they_are() {
        let s = setup("changed");
        let now = Instant::now();
        s.switch
            .observe(radios_of(Some(false), None, &[("A", true)]), now);
        s.switch.set(true, now);
        // The adapter was unplugged, and another is there.
        s.switch.pressed.replace(None);
        s.switch
            .observe(radios_of(Some(false), None, &[("C", false)]), now);
        s.switch.set(false, now);
        // Nothing noted is left: nothing comes on.
        assert!(sent(&s.network).is_empty());
        assert_eq!(sent(&s.bluetooth), ["Powered=false"]);
        let state = s.switch.state(now + SETTLING);
        assert!(!state.on && state.left_off);
    }

    /// Airplane mode ended with `note` in the file, or without a file.
    fn ended_with(name: &str, note: Option<&str>) -> (Setup, Instant) {
        let s = setup(name);
        let now = Instant::now();
        let off = radios_of(Some(false), Some(false), &[("A", false)]);
        s.switch.observe(off, now);
        if let Some(note) = note {
            std::fs::create_dir_all(&s.dir).unwrap();
            std::fs::write(s.dir.join("airplane.json"), note).unwrap();
        }
        assert!(s.switch.state(now).on);
        s.switch.set(false, now);
        assert!(!s.switch.state(now).on);
        assert!(!s.dir.join("airplane.json").exists());
        (s, now + SETTLING)
    }

    #[test]
    fn without_a_usable_note_every_radio_is_left_off() {
        for (name, note) in [
            ("missing", None),
            ("empty", Some("")),
            ("bare", Some("{}")),
            ("garbage", Some("\u{1}not json")),
            ("cut", Some("{\"wifi\":tr")),
        ] {
            let (s, later) = ended_with(name, note);
            assert!(sent(&s.network).is_empty(), "{name}");
            assert!(sent(&s.bluetooth).is_empty(), "{name}");
            // Ended, though nothing transmits, and for another run too.
            let state = s.switch.state(later);
            assert!(!state.on && state.left_off, "{name}");
            let off = radios_of(Some(false), Some(false), &[("A", false)]);
            let other = switch_in(&s.dir, &s.network, &s.bluetooth);
            other.observe(off.clone(), later);
            assert!(!other.state(later).on && other.state(later).left_off);

            // One is turned on by hand: nothing more to say.
            let one = radios_of(Some(true), Some(false), &[("A", false)]);
            s.switch.observe(one, later);
            assert!(!s.switch.state(later).left_off, "{name}");
            // And with that off again, this is airplane mode as ever.
            s.switch.observe(off, later);
            assert!(s.switch.state(later).on, "{name}");
        }
    }

    #[test]
    fn a_valid_note_is_followed_and_nothing_is_said() {
        let (s, later) = ended_with("valid", Some("{\"wifi\":true,\"bluetooth\":[\"A\"]}"));
        assert_eq!(sent(&s.network), ["WirelessEnabled=true"]);
        assert_eq!(sent(&s.bluetooth), ["Powered=true"]);
        assert!(!s.switch.state(later).left_off);
    }

    #[test]
    fn pressing_it_on_again_takes_back_that_the_radios_were_left_off() {
        let (s, later) = ended_with("again", None);
        s.switch.set(true, later);
        let state = s.switch.state(later);
        assert!(state.on && !state.left_off);
    }

    #[test]
    fn a_hardware_switch_shows_and_a_refusal_is_said() {
        let s = setup("blocked");
        let now = Instant::now();
        let mut radios = radios_of(Some(true), None, &[]);
        radios.wifi = Some(Radio {
            on: true,
            blocked: true,
        });
        s.switch.observe(radios, now);
        let state = s.switch.state(now);
        assert!(state.on && state.blocked && state.available);
        s.switch.observe(radios_of(Some(false), None, &[]), now);
        std::fs::create_dir_all(&s.dir).unwrap();
        std::fs::write(s.dir.join("airplane.json"), "{\"wifi\":true}").unwrap();
        s.switch.set(false, now);
        s.network.answer("Set", refused("x.NotAllowed"));
        let state = s.switch.state(now);
        assert!(state.on);
        assert_eq!(state.error.as_deref(), Some("refused"));
        assert!(!Radios::default().airplane());
    }

    #[test]
    fn the_radios_are_read_from_both_daemons() {
        let network = managed(
            "{objectpath '/org/freedesktop/NetworkManager': \
                 {'org.freedesktop.NetworkManager': {'WirelessEnabled': <true>, \
                  'WirelessHardwareEnabled': <false>, 'WwanEnabled': <true>}}, \
              objectpath '/d/w': {'org.freedesktop.NetworkManager.Device': \
                  {'DeviceType': <uint32 2>}}}",
        );
        let bluetooth = managed(
            "{objectpath '/org/bluez/hci0': {'org.bluez.Adapter1': \
                 {'Address': <'AA'>, 'Powered': <false>, 'PowerState': <'off-blocked'>}}}",
        );
        let found = radios(Some(&network), Some(&bluetooth));
        assert_eq!(
            found.wifi,
            Some(Radio {
                on: true,
                blocked: true
            })
        );
        // No modem, so no mobile broadband to switch.
        assert_eq!(found.wwan, None);
        assert!(found.bluetooth["AA"].radio.blocked);
        assert!(found.airplane() && found.blocked());
    }
}
