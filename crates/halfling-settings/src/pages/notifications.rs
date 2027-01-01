//! Notifications.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use halfling_config::edit::{Edit, Scalar};
use halfling_config::{Config, PopupPosition};
use halfling_services::apps;

use super::View;
use super::rows::{Line, Lines};
use crate::bind::{Group, Kind, Options, Setting};
use crate::shell;
use crate::store::Store;

pub const SETTINGS: &[Setting] = &[
    Setting {
        key: &["notifications", "position"],
        title: "Position",
        subtitle: "Where popups appear",
        kind: Kind::Choice {
            options: Options::Fixed(&[
                ("top-right", "Top right"),
                ("top-left", "Top left"),
                ("top-center", "Top center"),
                ("bottom-right", "Bottom right"),
                ("bottom-left", "Bottom left"),
                ("bottom-center", "Bottom center"),
            ]),
            get: position,
        },
    },
    Setting {
        key: &["notifications", "timeout_ms"],
        title: "Timeout",
        subtitle: "Milliseconds, when the sender does not say",
        kind: Kind::Number {
            // The ranges the config accepts.
            min: 500,
            max: 600_000,
            step: 500,
            get: |config| config.notifications.timeout_ms,
        },
    },
    Setting {
        key: &["notifications", "max_visible"],
        title: "Popups at once",
        subtitle: "The rest wait their turn",
        kind: Kind::Number {
            min: 1,
            max: 10,
            step: 1,
            get: |config| config.notifications.max_visible,
        },
    },
    Setting {
        key: &["notifications", "history_max"],
        title: "History size",
        subtitle: "Notifications kept in the list",
        kind: Kind::Number {
            min: 0,
            max: 500,
            step: 5,
            get: |config| config.notifications.history_max,
        },
    },
];

fn position(config: &Config) -> String {
    match config.notifications.position {
        PopupPosition::TopRight => "top-right",
        PopupPosition::TopLeft => "top-left",
        PopupPosition::TopCenter => "top-center",
        PopupPosition::BottomRight => "bottom-right",
        PopupPosition::BottomLeft => "bottom-left",
        PopupPosition::BottomCenter => "bottom-center",
    }
    .into()
}

const APPS: [&str; 2] = ["notifications", "hide_content_apps"];

pub const HIDE: &[Setting] = &[Setting {
    key: &["notifications", "hide_content"],
    title: "Hide messages of every app",
    subtitle: "Notifications say \u{201c}New message\u{201d}, not who wrote or what",
    kind: Kind::Switch {
        get: |config| config.notifications.hide_content,
    },
}];

pub fn keys() -> Vec<Vec<&'static str>> {
    let mut keys = super::listed(SETTINGS.iter().chain(HIDE));
    keys.push(APPS.to_vec());
    keys
}

/// An application as the list has it.
#[derive(Debug, Clone, PartialEq)]
struct Choice {
    /// Its desktop file's name without `.desktop`.
    id: String,
    name: String,
}

/// The applications whose messages are hidden, and a row to add one.
struct Hidden {
    store: Rc<Store>,
    written: Rc<dyn Fn()>,
    lines: Lines,
    add: adw::ComboRow,
    installed: RefCell<Vec<Choice>>,
    /// Those that can be added, after the row's first entry.
    offered: RefCell<Vec<Choice>>,
    /// What is chosen is by this code.
    filling: Cell<bool>,
}

impl Hidden {
    fn new(
        store: &Rc<Store>,
        page: &adw::PreferencesPage,
        above: &adw::PreferencesGroup,
        written: Rc<dyn Fn()>,
    ) -> Rc<Self> {
        let add = adw::ComboRow::new();
        add.set_title("Hide messages of an app");
        add.set_enable_search(true);
        add.set_expression(Some(gtk::PropertyExpression::new(
            gtk::StringObject::static_type(),
            gtk::Expression::NONE,
            "string",
        )));
        above.add(&add);
        let hidden = Rc::new_cyclic(|weak: &std::rc::Weak<Self>| {
            let pressed = weak.clone();
            Self {
                store: store.clone(),
                written,
                lines: Lines::new(page, "Hidden apps", false, move |id, _| {
                    if let Some(hidden) = pressed.upgrade() {
                        let mut apps = hidden.apps();
                        apps.retain(|app| app != id);
                        hidden.write(apps);
                    }
                }),
                add,
                installed: RefCell::default(),
                offered: RefCell::default(),
                filling: Cell::new(false),
            }
        });
        let weak = Rc::downgrade(&hidden);
        hidden.add.connect_selected_notify(move |add| {
            let Some(hidden) = weak.upgrade() else { return };
            if hidden.filling.get() {
                return;
            }
            let at = (add.selected() as usize).checked_sub(1);
            let chosen = at.and_then(|at| hidden.offered.borrow().get(at).cloned());
            if let Some(chosen) = chosen {
                let mut apps = hidden.apps();
                apps.push(chosen.id);
                // The list is made anew: not from inside its own signal.
                gtk::glib::idle_add_local_once(move || hidden.write(apps));
            }
        });
        hidden.show();
        let weak = Rc::downgrade(&hidden);
        shell::background(
            || {
                apps::scan(&apps::Environment::from_env())
                    .into_iter()
                    .map(|app| Choice {
                        id: app.id.trim_end_matches(".desktop").to_owned(),
                        name: app.name,
                    })
                    .collect::<Vec<_>>()
            },
            move |mut found| {
                if let Some(hidden) = weak.upgrade() {
                    found.sort_by_key(|app| app.name.to_lowercase());
                    hidden.installed.replace(found);
                    hidden.show();
                }
            },
        );
        hidden
    }

    fn apps(&self) -> Vec<String> {
        let loaded = self.store.loaded();
        loaded.config.notifications.hide_content_apps.clone()
    }

    fn write(&self, apps: Vec<String>) {
        let list = Scalar::List(apps.into_iter().map(Scalar::Text).collect());
        match self.store.change(&[Edit::set(APPS, list)]) {
            Ok(()) => (self.written)(),
            Err(error) => log::warn!("cannot change the hidden apps: {error}"),
        }
        self.show();
    }

    fn show(&self) {
        let apps = self.apps();
        let installed = self.installed.borrow();
        let line = |id: &String| {
            let name = installed.iter().find(|app| app.id.eq_ignore_ascii_case(id));
            Line {
                key: id.clone(),
                title: name.map_or_else(|| id.clone(), |app| app.name.clone()),
                buttons: vec![("remove", "Remove")],
                ..Line::default()
            }
        };
        self.lines.show(apps.iter().map(line).collect());
        let offered = offered(&installed, &apps);
        let first = self.add.model().is_none();
        if first || *self.offered.borrow() != offered {
            let names: Vec<&str> = std::iter::once("Choose\u{2026}")
                .chain(offered.iter().map(|app| app.name.as_str()))
                .collect();
            self.filling.set(true);
            self.add.set_model(Some(&gtk::StringList::new(&names)));
            self.add.set_selected(0);
            self.filling.set(false);
            self.offered.replace(offered);
        }
    }
}

fn offered(installed: &[Choice], hidden: &[String]) -> Vec<Choice> {
    let is = |app: &Choice| hidden.iter().any(|id| id.eq_ignore_ascii_case(&app.id));
    installed.iter().filter(|app| !is(app)).cloned().collect()
}

pub fn build(store: &Rc<Store>, written: Rc<dyn Fn()>) -> View {
    let group = Group::new(store, "", written.clone());
    group.add_all(SETTINGS);
    let page = adw::PreferencesPage::new();
    page.add(&group.widget);
    let hide = Group::new(store, "Private messages", written.clone());
    hide.add_all(HIDE);
    page.add(&hide.widget);
    let hidden = Hidden::new(store, &page, &hide.widget, written);
    let mut view = View::groups(&page, vec![group, hide]);
    view.also_apply(move || hidden.show());
    view
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_hidden_is_not_offered_again() {
        let app = |id: &str| Choice {
            id: id.into(),
            name: id.to_uppercase(),
        };
        let installed = [app("element-desktop"), app("firefox")];
        assert_eq!(
            offered(&installed, &["Element-Desktop".into()]),
            [app("firefox")]
        );
    }
}
