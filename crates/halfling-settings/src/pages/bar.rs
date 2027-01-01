//! The bar.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use halfling_config::edit::{Edit, Scalar};
use halfling_config::{Config, Module, Position};

use super::View;
use crate::bind::{Group, Kind, Options, Setting};
use crate::store::Store;

pub const SETTINGS: &[Setting] = &[
    Setting {
        key: &["bar", "enabled"],
        title: "Show the bar",
        subtitle: "",
        kind: Kind::Switch {
            get: |config| config.bar.enabled,
        },
    },
    Setting {
        key: &["bar", "position"],
        title: "Position",
        subtitle: "",
        kind: Kind::Choice {
            options: Options::Fixed(&[
                ("top", "Top"),
                ("bottom", "Bottom"),
                ("left", "Left"),
                ("right", "Right"),
            ]),
            get: position,
        },
    },
    Setting {
        key: &["bar", "size"],
        title: "Size",
        subtitle: "Thickness in logical pixels",
        kind: Kind::Number {
            // The range the config accepts.
            min: 16,
            max: 256,
            step: 1,
            get: |config| config.bar.size,
        },
    },
];

pub const CLOCK: &[Setting] = &[
    Setting {
        key: &["bar", "clock", "format"],
        title: "Clock format",
        subtitle: "strftime, on a horizontal bar",
        kind: Kind::Text {
            get: |config| config.bar.clock.format.clone(),
        },
    },
    Setting {
        key: &["bar", "clock", "format_vertical"],
        title: "Clock format on a side bar",
        subtitle: "strftime; %n starts a new line",
        kind: Kind::Text {
            get: |config| config.bar.clock.format_vertical.clone(),
        },
    },
];

/// The three parts of the bar.
pub const PARTS: &[(&[&str], &str, &str)] = &[
    (&["bar", "start"], "Start", "Left, or the top of a side bar"),
    (&["bar", "center"], "Middle", ""),
    (&["bar", "end"], "End", "Right, or the bottom of a side bar"),
];

const MODULES: [(Module, &str, &str); 7] = [
    (Module::Workspaces, "workspaces", "Workspaces"),
    (Module::WindowTitle, "window-title", "Window title"),
    (Module::Clock, "clock", "Clock and notifications"),
    (Module::Status, "status", "Network, sound and battery"),
    (Module::Tray, "tray", "Tray icons"),
    (
        Module::Notifications,
        "notifications",
        "Notifications, without a clock",
    ),
    (Module::Launcher, "launcher", "Launcher button"),
];

fn position(config: &Config) -> String {
    match config.bar.position {
        Position::Top => "top",
        Position::Bottom => "bottom",
        Position::Left => "left",
        Position::Right => "right",
    }
    .into()
}

fn part(config: &Config, at: usize) -> Vec<Module> {
    match at {
        0 => config.bar.start.clone(),
        1 => config.bar.center.clone(),
        _ => config.bar.end.clone(),
    }
}

fn label(module: Module) -> &'static str {
    MODULES
        .iter()
        .find(|(known, ..)| *known == module)
        .map_or("?", |(.., label)| label)
}

struct Modules {
    store: Rc<Store>,
    written: Rc<dyn Fn()>,
    groups: Vec<adw::PreferencesGroup>,
    rows: RefCell<Vec<(adw::PreferencesGroup, gtk::Widget)>>,
    shown: RefCell<Option<[Vec<Module>; 3]>>,
}

impl Modules {
    fn write(self: &Rc<Self>, at: usize, modules: &[Module]) {
        let names = modules
            .iter()
            .filter_map(|module| MODULES.iter().find(|(known, ..)| known == module))
            .map(|(_, name, _)| Scalar::Text((*name).into()))
            .collect();
        let edit = Edit::set(PARTS[at].0.iter().copied(), Scalar::List(names));
        match self.store.change(&[edit]) {
            Ok(()) => {
                let said = PARTS[at].2;
                self.groups[at].set_description((!said.is_empty()).then_some(said));
                (self.written)();
            }
            Err(error) => {
                self.groups[at].set_description(Some(&gtk::glib::markup_escape_text(&error)))
            }
        }
        // Not from inside the button that was pressed.
        let weak = Rc::downgrade(self);
        gtk::glib::idle_add_local_once(move || {
            if let Some(modules) = weak.upgrade() {
                modules.fill();
            }
        });
    }

    fn fill(self: &Rc<Self>) {
        let now = [0, 1, 2].map(|at| part(&self.store.loaded().config, at));
        if self.shown.borrow().as_ref() == Some(&now) {
            return;
        }
        self.shown.replace(Some(now.clone()));
        for (group, row) in self.rows.take() {
            group.remove(&row);
        }
        let mut rows = Vec::new();
        for (at, (group, modules)) in self.groups.iter().zip(&now).enumerate() {
            for (index, module) in modules.iter().enumerate() {
                let row = adw::ActionRow::new();
                row.set_title(label(*module));
                for (icon, verb, to) in [
                    ("go-up-symbolic", "Move up", index.checked_sub(1)),
                    (
                        "go-down-symbolic",
                        "Move down",
                        (index + 1 < modules.len()).then_some(index + 1),
                    ),
                    ("user-trash-symbolic", "Remove", None),
                ] {
                    let remove = verb == "Remove";
                    let button = gtk::Button::from_icon_name(icon);
                    button.set_valign(gtk::Align::Center);
                    button.add_css_class("flat");
                    button.set_sensitive(remove || to.is_some());
                    let name = format!("{verb} {}", label(*module));
                    button.update_property(&[gtk::accessible::Property::Label(&name)]);
                    let weak = Rc::downgrade(self);
                    button.connect_clicked(move |_| {
                        let Some(page) = weak.upgrade() else { return };
                        let mut modules = part(&page.store.loaded().config, at);
                        if index >= modules.len() {
                            return;
                        }
                        match to {
                            Some(to) => modules.swap(index, to),
                            None => {
                                modules.remove(index);
                            }
                        }
                        page.write(at, &modules);
                    });
                    row.add_suffix(&button);
                }
                group.add(&row);
                rows.push((group.clone(), row.upcast::<gtk::Widget>()));
            }
            let add = adw::ComboRow::new();
            add.set_title("Add");
            let mut labels = vec!["Choose what to add"];
            labels.extend(MODULES.iter().map(|(.., label)| *label));
            add.set_model(Some(&gtk::StringList::new(&labels)));
            let weak = Rc::downgrade(self);
            add.connect_selected_notify(move |add| {
                let Some(page) = weak.upgrade() else { return };
                if let Some((module, ..)) = (add.selected() as usize)
                    .checked_sub(1)
                    .and_then(|at| MODULES.get(at))
                {
                    let mut modules = part(&page.store.loaded().config, at);
                    modules.push(*module);
                    page.write(at, &modules);
                }
            });
            group.add(&add);
            rows.push((group.clone(), add.upcast()));
        }
        self.rows.replace(rows);
    }
}

pub fn build(store: &Rc<Store>, written: Rc<dyn Fn()>) -> View {
    let page = adw::PreferencesPage::new();
    let bar = Group::new(store, "", written.clone());
    bar.add_all(SETTINGS);
    page.add(&bar.widget);
    let groups: Vec<_> = PARTS
        .iter()
        .map(|&(_, title, description)| {
            let group = adw::PreferencesGroup::new();
            group.set_title(title);
            group.set_description((!description.is_empty()).then_some(description));
            page.add(&group);
            group
        })
        .collect();
    let modules = Rc::new(Modules {
        store: store.clone(),
        written: written.clone(),
        groups,
        rows: RefCell::default(),
        shown: RefCell::default(),
    });
    modules.fill();
    let clock = Group::new(store, "Clock", written);
    clock.add_all(CLOCK);
    page.add(&clock.widget);
    let mut view = View::groups(&page, vec![bar, clock]);
    view.also_apply(move || modules.fill());
    view
}
