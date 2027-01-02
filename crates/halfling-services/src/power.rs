//! What the Power page shows and the shell acts on: every battery UPower knows
//! and the lid, power-profiles-daemon's profiles, and what logind can do and
//! does with the power button and the lid.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use glib::Variant;
use glib::variant::{ObjectPath, ToVariant};

use crate::Subscription;
use crate::objects::Objects;
use crate::store::Store;

const UPOWER: &str = "org.freedesktop.UPower";
const UPOWER_PATH: &str = "/org/freedesktop/UPower";
const UPOWER_DEVICE: &str = "org.freedesktop.UPower.Device";
const PROFILES: &str = "org.freedesktop.UPower.PowerProfiles";
const PROFILES_PATH: &str = "/org/freedesktop/UPower/PowerProfiles";
const LOGIND: &str = "org.freedesktop.login1";
const LOGIND_PATH: &str = "/org/freedesktop/login1";
const MANAGER: &str = "org.freedesktop.login1.Manager";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

/// logind's questions, and what they are about.
const CAN: [&str; 4] = [
    "CanSuspend",
    "CanHibernate",
    "CanHybridSleep",
    "CanSuspendThenHibernate",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The computer's own.
    Internal,
    Mouse,
    Keyboard,
    Headset,
    Phone,
    Ups,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Charge {
    Charging,
    Discharging,
    Full,
    /// Plugged in and left as it is.
    Waiting,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChargeLimit {
    pub enabled: bool,
    /// Percent, where UPower says.
    pub start: Option<u32>,
    pub end: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Battery {
    pub path: String,
    pub model: String,
    pub kind: Kind,
    /// Percent.
    pub level: u32,
    pub charge: Charge,
    pub seconds_to_empty: Option<u64>,
    pub seconds_to_full: Option<u64>,
    /// What it holds when full, against what it held new, in percent.
    pub health: Option<u32>,
    pub cycles: Option<u32>,
    pub limit: Option<ChargeLimit>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Hold {
    pub application: String,
    pub profile: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Profiles {
    pub available: bool,
    pub active: String,
    pub offered: Vec<String>,
    /// Why performance is held back, as power-profiles-daemon puts it.
    pub degraded: String,
    pub holds: Vec<Hold>,
}

/// What logind can do, and is set to do by itself.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Logind {
    pub available: bool,
    pub can_suspend: bool,
    pub can_hibernate: bool,
    pub can_hybrid_sleep: bool,
    pub can_suspend_then_hibernate: bool,
    pub power_key: String,
    pub suspend_key: String,
    pub lid: String,
    pub lid_on_power: String,
    pub lid_docked: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub upower: bool,
    pub batteries: Vec<Battery>,
    pub on_battery: bool,
    /// `None` without a lid.
    pub lid_closed: Option<bool>,
    pub profiles: Profiles,
    pub logind: Logind,
}

impl Snapshot {
    /// Whether the computer has a battery of its own, and so runs on it at
    /// times.
    pub fn has_battery(&self) -> bool {
        self.batteries
            .iter()
            .any(|battery| battery.kind == Kind::Internal)
    }
}

fn parse_battery(objects: &Objects, path: &str) -> Option<Battery> {
    let number = |name| objects.property::<u32>(path, UPOWER_DEVICE, name);
    let real = |name| {
        objects
            .property::<f64>(path, UPOWER_DEVICE, name)
            .filter(|n| n.is_finite())
    };
    let flag = |name| objects.property::<bool>(path, UPOWER_DEVICE, name) == Some(true);
    let seconds = |name| {
        objects
            .property::<i64>(path, UPOWER_DEVICE, name)
            .and_then(|n| u64::try_from(n).ok())
            .filter(|&n| n > 0)
    };
    // 0 is unknown and 1 line power.
    let kind = number("Type").filter(|&kind| kind > 1)?;
    if !flag("IsPresent") {
        return None;
    }
    let own = flag("PowerSupply");
    let kind = match kind {
        2 if own => Kind::Internal,
        3 => Kind::Ups,
        5 => Kind::Mouse,
        6 => Kind::Keyboard,
        8 => Kind::Phone,
        17 | 19 => Kind::Headset,
        _ => Kind::Other,
    };
    let design = real("EnergyFullDesign").unwrap_or_default();
    let health = real("Capacity")
        .filter(|&c| kind == Kind::Internal && design > 0.0 && c > 0.0)
        .map(|c| c.min(100.0).round() as u32);
    let limit = flag("ChargeThresholdSupported").then(|| ChargeLimit {
        enabled: flag("ChargeThresholdEnabled"),
        start: number("ChargeStartThreshold").filter(|&n| n <= 100),
        end: number("ChargeEndThreshold").filter(|&n| n <= 100),
    });
    Some(Battery {
        path: path.to_owned(),
        model: objects
            .property(path, UPOWER_DEVICE, "Model")
            .unwrap_or_default(),
        kind,
        level: real("Percentage")?.clamp(0.0, 100.0).round() as u32,
        charge: match number("State") {
            Some(1) => Charge::Charging,
            Some(2 | 6) => Charge::Discharging,
            Some(4) => Charge::Full,
            Some(5) => Charge::Waiting,
            _ => Charge::Unknown,
        },
        seconds_to_empty: seconds("TimeToEmpty"),
        seconds_to_full: seconds("TimeToFull"),
        health,
        cycles: objects
            .property::<i32>(path, UPOWER_DEVICE, "ChargeCycles")
            .and_then(|n| u32::try_from(n).ok())
            .filter(|&n| n > 0),
        limit,
    })
}

fn parse(objects: &Objects, can: &BTreeMap<String, bool>) -> Snapshot {
    let text = |path, interface, name| {
        objects
            .property::<String>(path, interface, name)
            .unwrap_or_default()
    };
    let flag = |name| objects.property::<bool>(UPOWER_PATH, UPOWER, name) == Some(true);
    let mut batteries: Vec<Battery> = objects
        .with(UPOWER_DEVICE)
        .filter_map(|(path, _)| parse_battery(objects, path))
        .collect();
    batteries.sort_by_key(|b| (b.kind != Kind::Internal, b.path.clone()));

    let dictionaries = |name: &str| -> Vec<glib::VariantDict> {
        objects
            .interface(PROFILES_PATH, PROFILES)
            .and_then(|p| p.get(name))
            .map(|list| {
                list.iter()
                    .map(|one| glib::VariantDict::new(Some(&one)))
                    .collect()
            })
            .unwrap_or_default()
    };
    let word = |d: &glib::VariantDict, key| {
        d.lookup_value(key, None)
            .and_then(|v| v.str().map(str::to_owned))
            .unwrap_or_default()
    };
    let active = text(PROFILES_PATH, PROFILES, "ActiveProfile");
    let manager = |name| text(LOGIND_PATH, MANAGER, name);
    let able = |name: &str| can.get(name) == Some(&true);
    Snapshot {
        upower: objects.interface(UPOWER_PATH, UPOWER).is_some(),
        batteries,
        on_battery: flag("OnBattery"),
        lid_closed: flag("LidIsPresent").then(|| flag("LidIsClosed")),
        profiles: Profiles {
            available: !active.is_empty(),
            active,
            offered: dictionaries("Profiles")
                .iter()
                .map(|d| word(d, "Profile"))
                .collect(),
            degraded: text(PROFILES_PATH, PROFILES, "PerformanceDegraded"),
            holds: dictionaries("ActiveProfileHolds")
                .iter()
                .map(|d| Hold {
                    application: word(d, "ApplicationId"),
                    profile: word(d, "Profile"),
                    reason: word(d, "Reason"),
                })
                .collect(),
        },
        logind: Logind {
            // Not before it has said what the computer can do.
            available: objects.interface(LOGIND_PATH, MANAGER).is_some()
                && CAN.iter().all(|question| can.contains_key(*question)),
            can_suspend: able(CAN[0]),
            can_hibernate: able(CAN[1]),
            can_hybrid_sleep: able(CAN[2]),
            can_suspend_then_hibernate: able(CAN[3]),
            power_key: manager("HandlePowerKey"),
            suspend_key: manager("HandleSuspendKey"),
            lid: manager("HandleLidSwitch"),
            lid_on_power: manager("HandleLidSwitchExternalPower"),
            lid_docked: manager("HandleLidSwitchDocked"),
        },
    }
}

struct Inner {
    store: Store<Snapshot>,
    objects: RefCell<Objects>,
    can: RefCell<BTreeMap<String, bool>>,
    bus: RefCell<Option<gio::DBusConnection>>,
    signals: RefCell<Vec<gio::SignalSubscription>>,
}

#[derive(Clone)]
pub struct Power(Rc<Inner>);

fn call(
    bus: &gio::DBusConnection,
    name: &str,
    path: &str,
    interface: &str,
    method: &str,
    arguments: Option<Variant>,
    done: impl FnOnce(Result<Variant, glib::Error>) + 'static,
) {
    bus.call(
        Some(name),
        path,
        interface,
        method,
        arguments.as_ref(),
        None,
        gio::DBusCallFlags::NONE,
        -1,
        gio::Cancellable::NONE,
        done,
    );
}

/// Reads every property of one object.
fn read_object(inner: &Rc<Inner>, name: &'static str, path: String, interface: &'static str) {
    let Some(bus) = inner.bus.borrow().clone() else {
        return;
    };
    let weak = Rc::downgrade(inner);
    let at = path.clone();
    call(
        &bus,
        name,
        &path,
        PROPERTIES,
        "GetAll",
        Some((interface,).to_variant()),
        move |reply| {
            let Some(inner) = weak.upgrade() else { return };
            match reply {
                Ok(reply) if reply.n_children() == 1 => {
                    inner
                        .objects
                        .borrow_mut()
                        .insert(&at, interface, &reply.child_value(0));
                    inner.store.invalidate();
                }
                Ok(_) => {}
                Err(error) => log::debug!("cannot read {at}: {error}"),
            }
        },
    );
}

fn read_upower(inner: &Rc<Inner>) {
    read_object(inner, UPOWER, UPOWER_PATH.into(), UPOWER);
    let Some(bus) = inner.bus.borrow().clone() else {
        return;
    };
    let weak = Rc::downgrade(inner);
    call(
        &bus,
        UPOWER,
        UPOWER_PATH,
        UPOWER,
        "EnumerateDevices",
        None,
        move |reply| {
            let Some(inner) = weak.upgrade() else { return };
            let Some((paths,)) = reply.ok().and_then(|r| r.get::<(Vec<ObjectPath>,)>()) else {
                return;
            };
            for path in paths {
                read_object(&inner, UPOWER, path.as_str().to_owned(), UPOWER_DEVICE);
            }
        },
    );
}

fn read_logind(inner: &Rc<Inner>) {
    read_object(inner, LOGIND, LOGIND_PATH.into(), MANAGER);
    let Some(bus) = inner.bus.borrow().clone() else {
        return;
    };
    for question in CAN {
        let weak = Rc::downgrade(inner);
        call(
            &bus,
            LOGIND,
            LOGIND_PATH,
            MANAGER,
            question,
            None,
            move |reply| {
                let Some(inner) = weak.upgrade() else { return };
                // "challenge" is after a password.
                let can = reply
                    .ok()
                    .and_then(|r| r.get::<(String,)>())
                    .is_some_and(|(a,)| a == "yes" || a == "challenge");
                inner.can.borrow_mut().insert(question.to_owned(), can);
                inner.store.invalidate();
            },
        );
    }
}

/// Reads again when `name` appears, and forgets its objects when it goes.
fn watch(inner: &Rc<Inner>, name: &'static str, read: fn(&Rc<Inner>), prefix: &'static [&str]) {
    let weak = Rc::downgrade(inner);
    let gone = Rc::downgrade(inner);
    let _ = gio::bus_watch_name(
        gio::BusType::System,
        name,
        gio::BusNameWatcherFlags::AUTO_START,
        move |_, _, _| {
            if let Some(inner) = weak.upgrade() {
                read(&inner);
            }
        },
        move |_, _| {
            let Some(inner) = gone.upgrade() else { return };
            let paths: Vec<String> = {
                let objects = inner.objects.borrow();
                prefix
                    .iter()
                    .flat_map(|interface| objects.with(interface).map(|(path, _)| path.to_owned()))
                    .collect()
            };
            for path in paths {
                inner.objects.borrow_mut().remove(&path);
            }
            inner.store.invalidate();
        },
    );
}

fn connected(inner: &Rc<Inner>, bus: gio::DBusConnection) {
    let subscribe = |sender: &str, interface: &str, member: &str| {
        let weak = Rc::downgrade(inner);
        bus.subscribe_to_signal(
            Some(sender),
            Some(interface),
            Some(member),
            None,
            None,
            gio::DBusSignalFlags::NONE,
            move |signal| {
                let Some(inner) = weak.upgrade() else { return };
                let changed = match signal.signal_name {
                    "DeviceAdded" => {
                        if let Some((path,)) = signal.parameters.get::<(ObjectPath,)>() {
                            let path = path.as_str().to_owned();
                            read_object(&inner, UPOWER, path, UPOWER_DEVICE);
                        }
                        false
                    }
                    "DeviceRemoved" => {
                        if let Some((path,)) = signal.parameters.get::<(ObjectPath,)>() {
                            inner.objects.borrow_mut().remove(path.as_str());
                        }
                        true
                    }
                    _ => inner
                        .objects
                        .borrow_mut()
                        .changed(signal.object_path, signal.parameters),
                };
                if changed {
                    inner.store.invalidate();
                }
            },
        )
    };
    let signals = vec![
        subscribe(UPOWER, UPOWER, "DeviceAdded"),
        subscribe(UPOWER, UPOWER, "DeviceRemoved"),
        subscribe(UPOWER, PROPERTIES, "PropertiesChanged"),
        subscribe(PROFILES, PROPERTIES, "PropertiesChanged"),
    ];
    inner.signals.replace(signals);
    inner.bus.replace(Some(bus));
    watch(inner, UPOWER, read_upower, &[UPOWER, UPOWER_DEVICE]);
    watch(
        inner,
        PROFILES,
        |inner| read_object(inner, PROFILES, PROFILES_PATH.into(), PROFILES),
        &[PROFILES],
    );
    watch(inner, LOGIND, read_logind, &[MANAGER]);
}

impl Default for Power {
    fn default() -> Self {
        Self::new()
    }
}

impl Power {
    pub fn new() -> Self {
        let inner = Rc::new(Inner {
            store: Store::new(),
            objects: RefCell::default(),
            can: RefCell::default(),
            bus: RefCell::default(),
            signals: RefCell::default(),
        });
        let weak = Rc::downgrade(&inner);
        inner.store.set_reader(move || {
            weak.upgrade()
                .map(|inner| parse(&inner.objects.borrow(), &inner.can.borrow()))
                .unwrap_or_default()
        });
        let weak = Rc::downgrade(&inner);
        gio::bus_get(
            gio::BusType::System,
            gio::Cancellable::NONE,
            move |bus| match (bus, weak.upgrade()) {
                (Ok(bus), Some(inner)) => connected(&inner, bus),
                (Err(error), _) => log::warn!("no system bus: {error}"),
                _ => {}
            },
        );
        Self(inner)
    }

    pub fn state(&self) -> Snapshot {
        self.0.store.get()
    }

    pub fn subscribe(&self, callback: impl Fn(&Snapshot) + 'static) -> Subscription {
        self.0.store.subscribe(callback)
    }

    /// Stops charging short of full, or no longer does.
    pub fn set_charge_limit(&self, battery: &str, on: bool) {
        let Some(bus) = self.0.bus.borrow().clone() else {
            return;
        };
        let store = self.0.store.clone();
        call(
            &bus,
            UPOWER,
            battery,
            UPOWER_DEVICE,
            "EnableChargeThreshold",
            Some((on,).to_variant()),
            move |result| {
                if let Err(error) = result {
                    log::warn!("cannot set the charge limit: {error}");
                    store.refresh();
                }
            },
        );
    }

    pub fn set_profile(&self, profile: &str) {
        let Some(bus) = self.0.bus.borrow().clone() else {
            return;
        };
        let arguments = (PROFILES, "ActiveProfile", profile.to_variant()).to_variant();
        let store = self.0.store.clone();
        call(
            &bus,
            PROFILES,
            PROFILES_PATH,
            PROPERTIES,
            "Set",
            Some(arguments),
            move |result| {
                if let Err(error) = result {
                    log::warn!("cannot set the power mode: {error}");
                    store.refresh();
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn add(objects: &mut Objects, path: &str, interface: &str, text: &str) {
        let values = Variant::parse(Some(glib::VariantTy::VARDICT), text).unwrap();
        objects.insert(path, interface, &values);
    }

    const LAPTOP: &str = "{'Type': <uint32 2>, 'PowerSupply': <true>, 'IsPresent': <true>, \
        'Percentage': <84.4>, 'State': <uint32 2>, 'TimeToEmpty': <int64 3600>, \
        'Capacity': <91.6>, 'EnergyFullDesign': <50.0>, 'ChargeCycles': <120>, \
        'Model': <'pack'>, 'ChargeThresholdSupported': <true>, \
        'ChargeEndThreshold': <uint32 80>}";

    #[test]
    fn batteries_with_what_upower_has() {
        let mut objects = Objects::default();
        add(
            &mut objects,
            "/b/mouse",
            UPOWER_DEVICE,
            "{'Type': <uint32 5>, 'IsPresent': <true>, 'Percentage': <30.0>, \
              'Capacity': <100.0>, 'ChargeCycles': <-1>}",
        );
        add(&mut objects, "/b/z", UPOWER_DEVICE, LAPTOP);
        add(
            &mut objects,
            "/b/ac",
            UPOWER_DEVICE,
            "{'Type': <uint32 1>, 'IsPresent': <true>, 'Percentage': <0.0>}",
        );
        add(
            &mut objects,
            "/b/nan",
            UPOWER_DEVICE,
            "{'Type': <uint32 2>, 'IsPresent': <true>, 'Percentage': <nan>}",
        );
        let found = parse(&objects, &BTreeMap::new()).batteries;
        assert_eq!(found.len(), 2);
        let pack = &found[0];
        assert_eq!(
            (pack.kind, pack.level, pack.health, pack.cycles),
            (Kind::Internal, 84, Some(92), Some(120))
        );
        assert_eq!(pack.charge, Charge::Discharging);
        assert_eq!(
            pack.limit,
            Some(ChargeLimit {
                enabled: false,
                start: None,
                end: Some(80)
            })
        );
        let mouse = &found[1];
        assert_eq!(
            (mouse.kind, mouse.health, mouse.cycles),
            (Kind::Mouse, None, None)
        );
        objects.remove("/b/z");
        assert_eq!(parse(&objects, &BTreeMap::new()).batteries.len(), 1);
    }

    #[test]
    fn profiles_the_lid_and_logind() {
        let mut objects = Objects::default();
        assert_eq!(parse(&objects, &BTreeMap::new()), Snapshot::default());
        add(
            &mut objects,
            UPOWER_PATH,
            UPOWER,
            "{'LidIsPresent': <true>, 'LidIsClosed': <false>, 'OnBattery': <true>}",
        );
        add(
            &mut objects,
            PROFILES_PATH,
            PROFILES,
            "{'ActiveProfile': <'balanced'>, 'PerformanceDegraded': <'lap-detected'>, \
              'Profiles': <[{'Profile': <'power-saver'>}, {'Profile': <'balanced'>}]>, \
              'ActiveProfileHolds': <[{'ApplicationId': <'game'>, 'Profile': <'balanced'>, \
                'Reason': <'why'>}]>}",
        );
        add(
            &mut objects,
            LOGIND_PATH,
            MANAGER,
            "{'HandlePowerKey': <'poweroff'>}",
        );
        let can = BTreeMap::from([("CanSuspend".to_owned(), true)]);
        let found = parse(&objects, &can);
        assert_eq!(found.lid_closed, Some(false));
        assert!(found.on_battery);
        assert_eq!(found.profiles.offered, ["power-saver", "balanced"]);
        assert_eq!(found.profiles.holds[0].application, "game");
        assert_eq!(found.profiles.degraded, "lap-detected");
        assert!(found.logind.can_suspend && !found.logind.can_hibernate);
        assert_eq!(found.logind.power_key, "poweroff");
    }
}
