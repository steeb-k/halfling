//! Batteries, power modes, what happens when nobody is there, and what the
//! power button and the lid do.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use halfling_config::edit::{Edit, Scalar};
use halfling_config::{Config, PowerAction, PowerMode};
use halfling_services::power::{Battery, Charge, Kind as Device, Logind, Power, Snapshot};

use super::View;
use super::idle::{self, Source, Timers};
use super::rows::{Line, Lines, said};
use crate::store::Store;

/// What a key can do; the lid has all but "ask".
const ACTIONS: &[(&str, &str)] = &[
    ("ask", "Ask"),
    ("nothing", "Do nothing"),
    ("lock", "Lock"),
    ("suspend", "Suspend"),
    ("hibernate", "Hibernate"),
    ("hybrid-sleep", "Hybrid sleep"),
    ("suspend-then-hibernate", "Suspend, then hibernate"),
];

/// A key or the lid, and what the system does with it until a choice is made.
struct Control {
    key: &'static str,
    title: &'static str,
    lid: bool,
    get: fn(&Config) -> PowerAction,
    /// logind's word for what it does.
    system: fn(&Logind) -> &str,
}

const CONTROLS: &[Control] = &[
    Control {
        key: "button",
        title: "Power button",
        lid: false,
        get: |config| config.power.button,
        // niri suspends on the power button itself.
        system: |_| "suspend",
    },
    Control {
        key: "suspend_key",
        title: "Suspend key",
        lid: false,
        get: |config| config.power.suspend_key,
        system: |logind| &logind.suspend_key,
    },
    Control {
        key: "lid",
        title: "Lid closed on battery",
        lid: true,
        get: |config| config.power.lid,
        system: |logind| &logind.lid,
    },
    Control {
        key: "lid_on_power",
        title: "Lid closed on power",
        lid: true,
        get: |config| config.power.lid_on_power,
        // Only this one is ever left unsaid: it is then as on battery.
        system: |logind| {
            if logind.lid_on_power.is_empty() {
                &logind.lid
            } else {
                &logind.lid_on_power
            }
        },
    },
    Control {
        key: "lid_external_display",
        title: "Lid closed with another display",
        lid: true,
        get: |config| config.power.lid_external_display,
        system: |logind| &logind.lid_docked,
    },
];

/// Every key of the page's own, and the waits of the idle groups.
pub fn keys() -> Vec<Vec<&'static str>> {
    let mut keys: Vec<_> = CONTROLS
        .iter()
        .map(|control| vec!["power", control.key])
        .collect();
    keys.extend(MODES.iter().map(|mode| vec!["power", mode.key]));
    keys.extend(idle::keys());
    keys
}

/// Whether the computer can do it.
fn can(logind: &Logind, action: &str) -> bool {
    match action {
        "suspend" => logind.can_suspend,
        "hibernate" => logind.can_hibernate,
        "hybrid-sleep" => logind.can_hybrid_sleep,
        "suspend-then-hibernate" => logind.can_suspend_then_hibernate,
        _ => true,
    }
}

/// What the system does, as one of the page's actions, or in words of its own
/// for what the page cannot choose.
enum System {
    Action(&'static str),
    Other(&'static str),
}

/// As halfling carries it out where it is left to the system: what logind
/// would do, and nothing for what it does not know.
fn system_action(setting: &str) -> System {
    match setting {
        "suspend" | "sleep" => System::Action("suspend"),
        "hibernate" => System::Action("hibernate"),
        "hybrid-sleep" => System::Action("hybrid-sleep"),
        "suspend-then-hibernate" => System::Action("suspend-then-hibernate"),
        "lock" => System::Action("lock"),
        "poweroff" | "halt" => System::Other("Power off"),
        "reboot" | "kexec" => System::Other("Restart"),
        _ => System::Action("nothing"),
    }
}

/// The entries of a control's list as (value, label), and the one that is
/// selected. Nobody is asked with the lid closed.
fn entries(control: &Control, logind: &Logind, config: &Config) -> (Vec<(String, String)>, usize) {
    let chosen = (control.get)(config);
    let (selected, other) = if chosen == PowerAction::System {
        match system_action((control.system)(logind)) {
            System::Action(action) => (action, None),
            System::Other(label) => ("system", Some(label)),
        }
    } else {
        (chosen.key(), None)
    };
    let mut list: Vec<(String, String)> = ACTIONS
        .iter()
        .filter(|(value, _)| !(control.lid && *value == "ask"))
        .filter(|(value, _)| can(logind, value) || *value == selected)
        .map(|(value, label)| ((*value).to_owned(), (*label).to_owned()))
        .collect();
    // What the system does, when none of the others is it.
    if let Some(label) = other {
        list.push(("system".to_owned(), label.to_owned()));
    }
    let at = list.iter().position(|(value, _)| value == selected);
    (list, at.unwrap_or(0))
}

struct ControlRow {
    control: &'static Control,
    row: adw::ComboRow,
    values: RefCell<Vec<(String, String)>>,
}

/// The buttons and lid: one list each, of what can be done.
struct Actions {
    group: adw::PreferencesGroup,
    rows: Vec<ControlRow>,
    logind: RefCell<Logind>,
    store: Rc<Store>,
    written: Rc<dyn Fn()>,
    syncing: Cell<bool>,
}

impl Actions {
    fn new(store: &Rc<Store>, written: Rc<dyn Fn()>, logind: &Logind) -> Rc<Self> {
        let group = adw::PreferencesGroup::new();
        group.set_title("Buttons and lid");
        let rows = CONTROLS
            .iter()
            .map(|control| {
                let row = adw::ComboRow::new();
                row.set_title(control.title);
                group.add(&row);
                ControlRow {
                    control,
                    row,
                    values: RefCell::default(),
                }
            })
            .collect();
        let actions = Rc::new(Self {
            group,
            rows,
            logind: RefCell::new(logind.clone()),
            store: store.clone(),
            written,
            syncing: Cell::default(),
        });
        actions.refresh();
        for (at, row) in actions.rows.iter().enumerate() {
            let weak = Rc::downgrade(&actions);
            row.row.connect_selected_notify(move |row| {
                if let Some(actions) = weak.upgrade()
                    && !actions.syncing.get()
                {
                    actions.chosen(at, row.selected() as usize);
                }
            });
        }
        actions
    }

    fn set_logind(&self, logind: &Logind) {
        if *self.logind.borrow() != *logind {
            self.logind.replace(logind.clone());
            self.refresh();
        }
    }

    fn set_lid(&self, present: bool) {
        for row in self.rows.iter().filter(|row| row.control.lid) {
            row.row.set_visible(present);
        }
    }

    /// Shows what the config says, or what the system does where it says
    /// nothing.
    fn refresh(&self) {
        let config = self.store.loaded().config.clone();
        let logind = self.logind.borrow();
        self.syncing.set(true);
        for row in &self.rows {
            let (list, selected) = entries(row.control, &logind, &config);
            if *row.values.borrow() != list {
                let labels: Vec<_> = list.iter().map(|(_, label)| label.as_str()).collect();
                row.row.set_model(Some(&gtk::StringList::new(&labels)));
                row.values.replace(list);
            }
            row.row.set_selected(selected as u32);
        }
        self.syncing.set(false);
    }

    fn chosen(&self, at: usize, entry: usize) {
        let row = &self.rows[at];
        let Some(value) = row
            .values
            .borrow()
            .get(entry)
            .map(|(value, _)| value.clone())
        else {
            return;
        };
        let edit = Edit::set(["power", row.control.key], Scalar::Text(value));
        match self.store.change(&[edit]) {
            Ok(()) => {
                self.group.set_description(None);
                (self.written)();
            }
            Err(message) => {
                self.group
                    .set_description(Some(&gtk::glib::markup_escape_text(&format!(
                        "{} was not changed: {message}",
                        row.control.title
                    ))));
            }
        }
        self.refresh();
    }
}

fn duration(seconds: u64) -> String {
    let minutes = seconds / 60;
    if minutes >= 60 {
        format!("{} h {} min", minutes / 60, minutes % 60)
    } else {
        format!("{minutes} min")
    }
}

fn battery_line(battery: &Battery) -> Line {
    let (icon, kind) = match battery.kind {
        Device::Internal => ("battery-symbolic", "Battery"),
        Device::Mouse => ("input-mouse-symbolic", "Mouse"),
        Device::Keyboard => ("input-keyboard-symbolic", "Keyboard"),
        Device::Headset => ("audio-headphones-symbolic", "Headset"),
        Device::Phone => ("phone-symbolic", "Phone"),
        Device::Ups => ("battery-symbolic", "UPS"),
        Device::Other => ("battery-symbolic", "Device"),
    };
    let mut about = vec![format!("{}%", battery.level)];
    match battery.charge {
        Charge::Charging => about.push("Charging".into()),
        Charge::Discharging => about.push("On battery".into()),
        Charge::Full => about.push("Full".into()),
        Charge::Waiting => about.push("Plugged in, not charging".into()),
        Charge::Unknown => {}
    }
    if let Some(s) = battery.seconds_to_empty {
        about.push(format!("{} left", duration(s)));
    }
    if let Some(s) = battery.seconds_to_full {
        about.push(format!("full in {}", duration(s)));
    }
    if battery.kind == Device::Internal {
        if let Some(health) = battery.health {
            about.push(format!("Health {health}%"));
        }
        if let Some(cycles) = battery.cycles {
            about.push(format!("{cycles} charge cycles"));
        }
    }
    let mut buttons = Vec::new();
    if let Some(limit) = &battery.limit {
        match (limit.enabled, limit.end) {
            (true, Some(end)) => about.push(format!("Charging stops at {end}%")),
            (true, None) => about.push("Charge limit on".into()),
            (false, _) => {}
        }
        buttons.push(if limit.enabled {
            ("unlimit", "Charge fully")
        } else {
            ("limit", "Limit charge")
        });
    }
    Line {
        key: battery.path.clone(),
        icon,
        title: if battery.model.is_empty() {
            kind.into()
        } else {
            battery.model.clone()
        },
        subtitle: about.join(" · "),
        buttons,
    }
}

fn mode(name: &str) -> &str {
    match name {
        "power-saver" => "Power saver",
        "balanced" => "Balanced",
        "performance" => "Performance",
        other => other,
    }
}

fn mode_name(mode_choice: PowerMode) -> &'static str {
    match mode_choice {
        PowerMode::PowerSaver => "Power saver",
        PowerMode::Balanced => "Balanced",
        PowerMode::Performance => "Performance",
    }
}

/// A power mode chosen for a power source.
struct ModeSetting {
    key: &'static str,
    title: &'static str,
    get: fn(&Config) -> PowerMode,
}

const MODES: &[ModeSetting] = &[
    ModeSetting {
        key: "battery_mode",
        title: "On battery",
        get: |config| config.power.battery_mode,
    },
    ModeSetting {
        key: "plugged_in_mode",
        title: "Plugged in",
        get: |config| config.power.plugged_in_mode,
    },
];

/// The modes a row lists and the one it shows: what the daemon offers, and
/// the stored one too when the daemon lacks it. With no daemon, all of them.
fn mode_choices(offered: &[String], stored: PowerMode) -> (Vec<PowerMode>, usize) {
    let mut list: Vec<_> = PowerMode::ALL
        .into_iter()
        .filter(|mode| offered.is_empty() || offered.iter().any(|name| name == mode.key()))
        .collect();
    if !list.contains(&stored) {
        list.push(stored);
    }
    let at = list.iter().position(|mode| *mode == stored).unwrap_or(0);
    (list, at)
}

/// Said under a row whose stored mode the daemon does not offer.
fn mode_note(offered: &[String], stored: PowerMode) -> String {
    if offered.is_empty() || offered.iter().any(|name| name == stored.key()) {
        return String::new();
    }
    match stored.pick(offered) {
        Some(used) => format!("Not available here, so {} is used", mode_name(used)),
        None => "Not available here".to_owned(),
    }
}

struct ModeRow {
    setting: &'static ModeSetting,
    row: adw::ComboRow,
    modes: RefCell<Vec<PowerMode>>,
}

/// The two rows that choose the power mode for each power source.
struct Modes {
    rows: Vec<ModeRow>,
    offered: RefCell<Vec<String>>,
    store: Rc<Store>,
    written: Rc<dyn Fn()>,
    group: adw::PreferencesGroup,
    syncing: Cell<bool>,
}

impl Modes {
    fn new(store: &Rc<Store>, written: Rc<dyn Fn()>, group: &adw::PreferencesGroup) -> Rc<Self> {
        let rows = MODES
            .iter()
            .map(|setting| {
                let row = adw::ComboRow::new();
                row.set_title(setting.title);
                row.set_visible(false);
                group.add(&row);
                ModeRow {
                    setting,
                    row,
                    modes: RefCell::default(),
                }
            })
            .collect();
        let modes = Rc::new(Self {
            rows,
            offered: RefCell::default(),
            store: store.clone(),
            written,
            group: group.clone(),
            syncing: Cell::default(),
        });
        modes.refresh();
        for (at, row) in modes.rows.iter().enumerate() {
            let weak = Rc::downgrade(&modes);
            row.row.connect_selected_notify(move |row| {
                if let Some(modes) = weak.upgrade()
                    && !modes.syncing.get()
                {
                    modes.chosen(at, row.selected() as usize);
                }
            });
        }
        modes
    }

    /// Shown on computers with a battery only.
    fn show(&self, battery: bool, available: bool, offered: &[String]) {
        for row in &self.rows {
            row.row.set_visible(battery);
            row.row.set_sensitive(available);
        }
        if *self.offered.borrow() != offered {
            self.offered.replace(offered.to_vec());
        }
        self.refresh();
    }

    fn refresh(&self) {
        let config = self.store.loaded().config.clone();
        let offered = self.offered.borrow();
        self.syncing.set(true);
        for row in &self.rows {
            let stored = (row.setting.get)(&config);
            let (list, at) = mode_choices(&offered, stored);
            if *row.modes.borrow() != list {
                let labels: Vec<_> = list.iter().map(|mode| mode_name(*mode)).collect();
                row.row.set_model(Some(&gtk::StringList::new(&labels)));
                row.modes.replace(list);
            }
            row.row.set_selected(at as u32);
            row.row.set_subtitle(&mode_note(&offered, stored));
        }
        self.syncing.set(false);
    }

    fn chosen(&self, at: usize, entry: usize) {
        let row = &self.rows[at];
        let Some(chosen) = row.modes.borrow().get(entry).copied() else {
            return;
        };
        let edit = Edit::set(
            ["power", row.setting.key],
            Scalar::Text(chosen.key().into()),
        );
        match self.store.change(&[edit]) {
            Ok(()) => {
                self.group.set_description(None);
                (self.written)();
            }
            Err(message) => {
                self.group
                    .set_description(Some(&gtk::glib::markup_escape_text(&format!(
                        "{} was not changed: {message}",
                        row.setting.title
                    ))));
            }
        }
        self.refresh();
    }
}

struct Page {
    batteries: Lines,
    profile: adw::ComboRow,
    profile_group: adw::PreferencesGroup,
    modes: Rc<Modes>,
    offered: RefCell<Vec<String>>,
    holds: Lines,
    on_battery: Rc<Timers>,
    plugged_in: Rc<Timers>,
    syncing: Cell<bool>,
}

impl Page {
    fn show(&self, snapshot: &Snapshot) {
        let mut batteries: Vec<Line> = snapshot.batteries.iter().map(battery_line).collect();
        if !snapshot.upower {
            batteries = vec![said("Batteries", "UPower is not running")];
        } else if batteries.is_empty() {
            batteries = vec![said("Batteries", "This computer reports none")];
        }
        self.batteries.show(batteries);

        // Without a battery there is one set of waits, whatever it runs on.
        let battery = snapshot.has_battery();
        self.on_battery.group.set_title("On battery");
        self.on_battery.group.set_visible(battery);
        self.plugged_in
            .group
            .set_title(if battery { "Plugged in" } else { "When idle" });

        let profiles = &snapshot.profiles;
        self.syncing.set(true);
        self.profile.set_sensitive(profiles.available);
        if *self.offered.borrow() != profiles.offered {
            let names: Vec<_> = profiles.offered.iter().map(|p| mode(p)).collect();
            self.profile.set_model(Some(&gtk::StringList::new(&names)));
            self.offered.replace(profiles.offered.clone());
        }
        let at = profiles.offered.iter().position(|p| *p == profiles.active);
        self.profile
            .set_selected(at.map_or(gtk::INVALID_LIST_POSITION, |at| at as u32));
        let note = if !profiles.available {
            "Not available: power-profiles-daemon is not running".to_owned()
        } else if profiles.degraded.is_empty() {
            String::new()
        } else {
            format!(
                "Performance is held back: {}",
                profiles.degraded.replace('-', " ")
            )
        };
        // With a battery, the two rows below decide the mode.
        self.profile.set_visible(!battery);
        self.profile.set_subtitle(if battery { "" } else { &note });
        self.profile_group
            .set_description((battery && !note.is_empty()).then_some(note.as_str()));
        self.modes
            .show(battery, profiles.available, &profiles.offered);
        self.syncing.set(false);
        self.holds.show(
            profiles
                .holds
                .iter()
                .map(|hold| {
                    said(
                        &format!("{} asks for {}", hold.application, mode(&hold.profile)),
                        hold.reason.clone(),
                    )
                })
                .collect(),
        );
    }
}

pub fn build(store: &Rc<Store>, written: Rc<dyn Fn()>) -> View {
    let widget = adw::PreferencesPage::new();
    let service = Power::new();
    let weak: Rc<RefCell<Option<Power>>> = Rc::new(RefCell::new(Some(service.clone())));
    let batteries = Lines::new(&widget, "Batteries", true, move |path, id| {
        if let Some(service) = weak.borrow().as_ref() {
            service.set_charge_limit(path, id == "limit");
        }
    });
    let profile_group = adw::PreferencesGroup::new();
    profile_group.set_title("Power mode");
    let profile = adw::ComboRow::new();
    profile.set_title("Mode");
    profile_group.add(&profile);
    let modes = Modes::new(store, written.clone(), &profile_group);
    widget.add(&profile_group);
    let holds = Lines::new(&widget, "Held by programs", false, |_, _| {});

    let on_battery = Timers::new(store, written.clone(), Source::Battery);
    let plugged_in = Timers::new(store, written.clone(), Source::PluggedIn);
    on_battery.group.set_visible(false);
    plugged_in.group.set_title("When idle");
    widget.add(&on_battery.group);
    widget.add(&plugged_in.group);

    // Added once logind has said what the computer can do.
    let actions: Rc<RefCell<Option<Rc<Actions>>>> = Rc::default();

    let page = Rc::new(Page {
        batteries,
        profile,
        profile_group,
        modes: modes.clone(),
        offered: RefCell::default(),
        holds,
        on_battery: on_battery.clone(),
        plugged_in: plugged_in.clone(),
        syncing: Cell::default(),
    });
    let (held, power) = (Rc::downgrade(&page), service.clone());
    page.profile.connect_selected_notify(move |row| {
        let Some(page) = held.upgrade() else { return };
        if !page.syncing.get()
            && let Some(name) = page.offered.borrow().get(row.selected() as usize)
        {
            power.set_profile(name);
        }
    });

    let shown = {
        let (page, actions, store, written, widget) = (
            page.clone(),
            actions.clone(),
            store.clone(),
            written.clone(),
            widget.downgrade(),
        );
        move |snapshot: &Snapshot| {
            page.show(snapshot);
            let logind = &snapshot.logind;
            if !logind.available {
                return;
            }
            let existing = actions.borrow().clone();
            let present = snapshot.lid_closed.is_some();
            if let Some(existing) = existing {
                existing.set_logind(logind);
                // UPower may tell of the lid before or after logind answers.
                existing.set_lid(present);
                return;
            }
            let Some(widget) = widget.upgrade() else {
                return;
            };
            let made = Actions::new(&store, written.clone(), logind);
            made.set_lid(present);
            widget.add(&made.group);
            actions.replace(Some(made));
        }
    };
    shown(&service.state());
    let subscription = service.subscribe(shown);

    let mut view = View::new(&widget);
    let also = actions.clone();
    view.also_apply(move || {
        on_battery.refresh();
        plugged_in.refresh();
        modes.refresh();
        if let Some(actions) = also.borrow().as_ref() {
            actions.refresh();
        }
    });
    view.keep((page, service, subscription, actions));
    view
}

#[cfg(test)]
mod tests {
    use super::*;

    fn logind() -> Logind {
        Logind {
            available: true,
            can_suspend: true,
            can_hibernate: false,
            can_hybrid_sleep: false,
            can_suspend_then_hibernate: false,
            power_key: "poweroff".into(),
            suspend_key: "suspend".into(),
            lid: "suspend".into(),
            lid_on_power: String::new(),
            lid_docked: "ignore".into(),
        }
    }

    fn lookup(key: &str) -> &'static Control {
        CONTROLS.iter().find(|control| control.key == key).unwrap()
    }

    #[test]
    fn what_the_system_does_is_shown_where_nothing_is_chosen() {
        let config = Config::default();
        let logind = logind();
        let shown = |key: &str| {
            let (list, at) = entries(lookup(key), &logind, &config);
            list[at].0.clone()
        };
        assert_eq!(shown("button"), "suspend");
        assert_eq!(shown("suspend_key"), "suspend");
        assert_eq!(shown("lid"), "suspend");
        // Not said either: as on battery.
        assert_eq!(shown("lid_on_power"), "suspend");
        assert_eq!(shown("lid_external_display"), "nothing");
    }

    #[test]
    fn no_entry_says_the_system_has_it() {
        let config = Config::default();
        for control in CONTROLS {
            let (list, _) = entries(control, &logind(), &config);
            assert!(
                list.iter()
                    .all(|(_, label)| !label.to_lowercase().contains("system")),
                "{}",
                control.title
            );
        }
    }

    #[test]
    fn a_choice_wins_and_what_cannot_be_done_is_not_offered() {
        let mut config = Config::default();
        config.power.lid = PowerAction::Lock;
        let (list, at) = entries(lookup("lid"), &logind(), &config);
        assert_eq!(list[at].0, "lock");
        assert!(list.iter().all(|(value, _)| value != "hibernate"));
        assert!(
            list.iter().all(|(value, _)| value != "ask"),
            "not for a lid"
        );
        let (list, _) = entries(lookup("button"), &logind(), &config);
        assert!(list.iter().any(|(value, _)| value == "ask"));
    }

    #[test]
    fn what_the_page_cannot_choose_is_still_said() {
        let mut logind = logind();
        logind.suspend_key = "poweroff".into();
        let (list, at) = entries(lookup("suspend_key"), &logind, &Config::default());
        assert_eq!(list[at], ("system".to_owned(), "Power off".to_owned()));
        // Picking it is leaving it to the system again.
        let mut config = Config::default();
        config.power.suspend_key = PowerAction::Nothing;
        let (_, at) = entries(lookup("suspend_key"), &logind, &config);
        assert_eq!(at, 1);
    }

    #[test]
    fn a_mode_the_daemon_lacks_is_still_shown() {
        let two = ["power-saver".to_owned(), "balanced".to_owned()];
        let (list, at) = mode_choices(&two, PowerMode::Balanced);
        assert_eq!(list, [PowerMode::PowerSaver, PowerMode::Balanced]);
        assert_eq!(list[at], PowerMode::Balanced);
        assert_eq!(mode_note(&two, PowerMode::Balanced), "");
        let (list, at) = mode_choices(&two, PowerMode::Performance);
        assert_eq!(list.len(), 3);
        assert_eq!(list[at], PowerMode::Performance);
        assert_eq!(
            mode_note(&two, PowerMode::Performance),
            "Not available here, so Balanced is used"
        );
        // No daemon: everything, and no note.
        let (list, at) = mode_choices(&[], PowerMode::PowerSaver);
        assert_eq!((list.len(), at), (3, 0));
        assert_eq!(mode_note(&[], PowerMode::PowerSaver), "");
    }

    #[test]
    fn every_key_is_one_of_the_configs() {
        let toml::Value::Table(table) = toml::Value::try_from(Config::default()).unwrap() else {
            panic!("a config is a table");
        };
        for key in keys() {
            let mut at = &toml::Value::Table(table.clone());
            for part in &key {
                at = at.get(part).unwrap_or_else(|| panic!("{key:?}"));
            }
        }
        assert_eq!(keys().len(), 15);
    }
}
