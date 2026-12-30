//! Batteries, power modes, and what the power button and the lid do.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use halfling_config::Config;
use halfling_services::power::{Battery, Charge, Kind as Device, Logind, Power, Snapshot};

use super::View;
use super::rows::{self, Line, Lines, said};
use crate::bind::{Group, Kind, Options, Setting};
use crate::store::Store;

/// What a key can do; the lid has all but "ask".
const KEY_ACTIONS: &[(&str, &str)] = &[
    ("system", "As the system has it"),
    ("ask", "Ask"),
    ("nothing", "Do nothing"),
    ("lock", "Lock"),
    ("suspend", "Suspend"),
    ("hibernate", "Hibernate"),
    ("hybrid-sleep", "Hybrid sleep"),
    ("suspend-then-hibernate", "Suspend, then hibernate"),
];
const LID_ACTIONS: &[(&str, &str)] = &[
    ("system", "As the system has it"),
    ("nothing", "Do nothing"),
    ("lock", "Lock"),
    ("suspend", "Suspend"),
    ("hibernate", "Hibernate"),
    ("hybrid-sleep", "Hybrid sleep"),
    ("suspend-then-hibernate", "Suspend, then hibernate"),
];

macro_rules! action {
    ($field:ident, $key:literal, $title:literal, $options:ident) => {
        Setting {
            key: &["power", $key],
            title: $title,
            subtitle: "",
            kind: Kind::Choice {
                options: Options::Fixed($options),
                get: |config: &Config| config.power.$field.key().into(),
            },
        }
    };
}

pub const SETTINGS: &[Setting] = &[
    action!(button, "button", "Power button", KEY_ACTIONS),
    action!(suspend_key, "suspend_key", "Suspend key", KEY_ACTIONS),
    action!(lid, "lid", "Lid closed on battery", LID_ACTIONS),
    action!(
        lid_on_power,
        "lid_on_power",
        "Lid closed on power",
        LID_ACTIONS
    ),
    action!(
        lid_external_display,
        "lid_external_display",
        "Lid closed with another display",
        LID_ACTIONS
    ),
];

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

/// `setting` offering only what can be done here, and what is already chosen.
/// The lists live as long as the process; the page is built once.
fn offered(setting: Setting, logind: &Logind, config: &Config) -> Setting {
    let Kind::Choice {
        options: Options::Fixed(all),
        get,
    } = setting.kind
    else {
        return setting;
    };
    let chosen = get(config);
    let some: Vec<_> = all
        .iter()
        .copied()
        .filter(|(value, _)| can(logind, value) || *value == chosen)
        .collect();
    Setting {
        kind: Kind::Choice {
            options: Options::Fixed(some.leak()),
            get,
        },
        ..setting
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

/// What logind's own setting is called here.
fn system(setting: &str) -> &str {
    match setting {
        // Only the lid on power is ever left unsaid.
        "" => "as on battery",
        "ignore" => "nothing",
        "poweroff" => "power off",
        other => other,
    }
}

struct Page {
    batteries: Lines,
    profile: adw::ComboRow,
    offered: RefCell<Vec<String>>,
    holds: Lines,
    system: Lines,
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
        self.profile.set_subtitle(&if !profiles.available {
            "Not available: power-profiles-daemon is not running".to_owned()
        } else if profiles.degraded.is_empty() {
            String::new()
        } else {
            format!(
                "Performance is held back: {}",
                profiles.degraded.replace('-', " ")
            )
        });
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

        let logind = &snapshot.logind;
        self.system.show(if !logind.available {
            vec![said("logind", "Not answering")]
        } else {
            let mut lines = vec![
                said(
                    "Power button",
                    format!(
                        "suspend, by niri; {} where niri is told to leave it alone",
                        system(&logind.power_key)
                    ),
                ),
                said("Suspend key", system(&logind.suspend_key)),
                said("Lid closed on battery", system(&logind.lid)),
                said("Lid closed on power", system(&logind.lid_on_power)),
                said("Lid closed when docked", system(&logind.lid_docked)),
            ];
            if snapshot.lid_closed.is_none() {
                lines.retain(|l| !l.title.starts_with("Lid"));
            }
            lines
        });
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
    widget.add(&profile_group);
    let holds = Lines::new(&widget, "Held by programs", false, |_, _| {});

    let idle = adw::PreferencesGroup::new();
    let row = adw::ActionRow::new();
    row.set_title("Screen off, locking and sleeping when idle");
    let go = rows::button("Open", "Open Idle and sleep");
    go.connect_clicked(|button| {
        if button
            .activate_action("win.show-page", Some(&"idle".to_variant()))
            .is_err()
        {
            log::warn!("no way to the Idle page");
        }
    });
    row.add_suffix(&go);
    idle.add(&row);
    widget.add(&idle);

    // Added once logind has said what the computer can do.
    let actions: Rc<RefCell<Option<Rc<Group>>>> = Rc::default();
    let system = Lines::new(&widget, "The system's own settings", true, |_, _| {});
    system.group.set_description(Some(
        "What logind does where the choices below say \"As the system has it\". It is set up \
         outside halfling.",
    ));

    let page = Rc::new(Page {
        batteries,
        profile,
        offered: RefCell::default(),
        holds,
        system,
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

    let lids: RefCell<Vec<adw::PreferencesRow>> = RefCell::default();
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
            // UPower may tell of the lid before or after logind answers.
            for row in lids.borrow().iter() {
                row.set_visible(snapshot.lid_closed.is_some());
            }
            let logind = &snapshot.logind;
            if actions.borrow().is_some() || !logind.available {
                return;
            }
            let Some(widget) = widget.upgrade() else {
                return;
            };
            let group = Group::new(&store, "Buttons and lid", written.clone());
            group.widget.set_description(Some(
                "Choices other than the system's are carried out by halfling's shell. While it \
                 is not running, the system's own settings apply.",
            ));
            let config = store.loaded().config.clone();
            for setting in SETTINGS {
                let row = group.add(offered(*setting, logind, &config));
                if setting.key[1].starts_with("lid") {
                    row.set_visible(snapshot.lid_closed.is_some());
                    lids.borrow_mut().push(row);
                }
            }
            widget.add(&group.widget);
            actions.replace(Some(group));
        }
    };
    shown(&service.state());
    let subscription = service.subscribe(shown);

    let mut view = View::new(&widget);
    let group = actions.clone();
    view.also_apply(move || {
        if let Some(group) = group.borrow().as_ref() {
            group.refresh();
        }
    });
    view.keep((page, service, subscription));
    view
}
