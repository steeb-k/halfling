//! Notifications.

use std::cell::RefCell;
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
        subtitle: "Apps can ask for longer or shorter",
        kind: Kind::Scaled {
            // The ranges the config accepts.
            min: 0.5,
            max: 600.0,
            step: 0.5,
            digits: 1,
            factor: 1000.0,
            unit: "s",
            get: |config| config.notifications.timeout_ms.into(),
        },
    },
    Setting {
        key: &["notifications", "max_visible"],
        title: "Popups at once",
        subtitle: "The rest wait their turn",
        kind: Kind::Slider {
            min: 1.0,
            max: 10.0,
            step: 1.0,
            digits: 0,
            unit: "",
            get: |config| f64::from(config.notifications.max_visible),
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
    subtitle: "Apps added below are hidden either way",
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

/// The applications whose messages are hidden, and a button to add one.
struct Hidden {
    store: Rc<Store>,
    written: Rc<dyn Fn()>,
    lines: Lines,
    /// What the button's list shows, in order.
    list: gtk::ListBox,
    installed: RefCell<Vec<Choice>>,
    /// Those that can be added, in the order of the list.
    offered: RefCell<Vec<Choice>>,
    add: gtk::MenuButton,
}

impl Hidden {
    fn new(store: &Rc<Store>, group: &adw::PreferencesGroup, written: Rc<dyn Fn()>) -> Rc<Self> {
        let list = gtk::ListBox::new();
        list.set_selection_mode(gtk::SelectionMode::None);
        list.add_css_class("navigation-sidebar");
        let search = gtk::SearchEntry::new();
        crate::bind::named(&search, "Search apps");
        {
            let search = search.clone();
            list.set_filter_func(move |row| {
                let text = search.text().to_lowercase();
                text.is_empty()
                    || row
                        .child()
                        .and_then(|label| label.downcast::<gtk::Label>().ok())
                        .is_some_and(|label| label.text().to_lowercase().contains(&text))
            });
        }
        let scrolled = gtk::ScrolledWindow::new();
        scrolled.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scrolled.set_propagate_natural_height(true);
        scrolled.set_max_content_height(300);
        scrolled.set_min_content_width(260);
        scrolled.set_child(Some(&list));
        let body = gtk::Box::new(gtk::Orientation::Vertical, 6);
        body.set_margin_top(6);
        body.set_margin_bottom(6);
        body.set_margin_start(6);
        body.set_margin_end(6);
        body.append(&search);
        body.append(&scrolled);
        let popover = gtk::Popover::new();
        popover.set_child(Some(&body));
        popover.connect_show({
            let search = search.clone();
            move |_| {
                search.set_text("");
                search.grab_focus();
            }
        });
        let add = gtk::MenuButton::new();
        add.set_label("Add app");
        add.set_valign(gtk::Align::Center);
        add.set_popover(Some(&popover));
        crate::bind::named(&add, "Add app");
        group.set_header_suffix(Some(&add));
        {
            let list = list.clone();
            search.connect_search_changed(move |_| list.invalidate_filter());
        }

        let hidden = Rc::new_cyclic(|weak: &std::rc::Weak<Self>| {
            let pressed = weak.clone();
            Self {
                store: store.clone(),
                written,
                lines: Lines::within(group, true, move |id, _| {
                    if let Some(hidden) = pressed.upgrade() {
                        let mut apps = hidden.apps();
                        apps.retain(|app| app != id);
                        hidden.write(apps);
                    }
                }),
                list,
                installed: RefCell::default(),
                offered: RefCell::default(),
                add,
            }
        });
        let weak = Rc::downgrade(&hidden);
        hidden.list.connect_row_activated(move |_, row| {
            let Some(hidden) = weak.upgrade() else { return };
            let chosen = usize::try_from(row.index())
                .ok()
                .and_then(|at| hidden.offered.borrow().get(at).cloned());
            if let Some(chosen) = chosen {
                let mut apps = hidden.apps();
                apps.push(chosen.id);
                if let Some(popover) = hidden.add.popover() {
                    popover.popdown();
                }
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
        if *self.offered.borrow() != offered {
            self.list.remove_all();
            for app in &offered {
                let label = gtk::Label::new(Some(&app.name));
                label.set_xalign(0.0);
                label.set_margin_top(6);
                label.set_margin_bottom(6);
                label.set_margin_start(6);
                label.set_margin_end(6);
                self.list.append(&label);
            }
            self.add.set_sensitive(!offered.is_empty());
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
    hide.widget.set_description(Some(
        "Hidden messages say \u{201c}New message\u{201d}, with no sender and no text.",
    ));
    let hidden = Hidden::new(store, &hide.widget, written);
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
