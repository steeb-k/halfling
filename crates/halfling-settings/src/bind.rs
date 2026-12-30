//! Config keys bound to libadwaita rows. A row shows the merged value, writes
//! the user file when changed, says why when the writer refuses, and marks a
//! value that comes from the system file.
//!
//! A new setting is one [`Setting`] in a page's list.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::glib;
use halfling_config::edit::Scalar;
use halfling_config::{Config, Origin};

use crate::store::Store;

/// A spin button held down writes once, this long after it stops.
const SETTLE: Duration = Duration::from_millis(400);

/// The values a choice row offers.
#[derive(Clone, Copy)]
pub enum Options {
    /// The value in the file, and what the list calls it.
    Fixed(&'static [(&'static str, &'static str)]),
    /// The installed font families.
    Fonts,
}

#[derive(Clone, Copy)]
pub enum Kind {
    Switch {
        get: fn(&Config) -> bool,
    },
    Choice {
        options: Options,
        get: fn(&Config) -> String,
    },
    Number {
        min: u32,
        max: u32,
        /// How much one press of a button changes it.
        step: u32,
        get: fn(&Config) -> u32,
    },
    Text {
        get: fn(&Config) -> String,
    },
}

/// One key of the config and how to show it.
#[derive(Clone, Copy)]
pub struct Setting {
    pub key: &'static [&'static str],
    pub title: &'static str,
    pub subtitle: &'static str,
    pub kind: Kind,
}

impl Setting {
    /// The effective value.
    pub fn value(&self, config: &Config) -> Scalar {
        match self.kind {
            Kind::Switch { get } => Scalar::Bool(get(config)),
            Kind::Choice { get, .. } | Kind::Text { get } => Scalar::Text(get(config)),
            Kind::Number { get, .. } => Scalar::Int(get(config).into()),
        }
    }
}

enum Widget {
    Switch(adw::SwitchRow),
    Choice {
        row: adw::ComboRow,
        /// The value behind each entry of the list.
        values: Rc<Vec<String>>,
    },
    Number(adw::SpinRow),
    Text(adw::EntryRow),
}

impl Widget {
    fn row(&self) -> &adw::PreferencesRow {
        match self {
            Self::Switch(row) => row.upcast_ref(),
            Self::Choice { row, .. } => row.upcast_ref(),
            Self::Number(row) => row.upcast_ref(),
            Self::Text(row) => row.upcast_ref(),
        }
    }

    fn add_suffix(&self, suffix: &gtk::Label) {
        match self {
            Self::Switch(row) => row.add_suffix(suffix),
            Self::Choice { row, .. } => row.add_suffix(suffix),
            Self::Number(row) => row.add_suffix(suffix),
            Self::Text(row) => row.add_suffix(suffix),
        }
    }

    fn show(&self, value: &Scalar) {
        match (self, value) {
            (Self::Switch(row), Scalar::Bool(on)) => row.set_active(*on),
            (Self::Choice { row, values }, Scalar::Text(value)) => {
                if let Some(at) = values.iter().position(|known| known == value) {
                    row.set_selected(at as u32);
                }
            }
            (Self::Number(row), Scalar::Int(number)) => row.set_value(*number as f64),
            (Self::Text(row), Scalar::Text(text)) => row.set_text(text),
            _ => {}
        }
    }
}

struct Bound {
    setting: Setting,
    widget: Widget,
    system: gtk::Label,
    /// What the row was last given.
    shown: RefCell<Option<Scalar>>,
}

/// A group of bound rows.
pub struct Group {
    pub widget: adw::PreferencesGroup,
    store: Rc<Store>,
    rows: RefCell<Vec<Rc<Bound>>>,
    /// Rows are being brought up to date; that is not the user changing them.
    syncing: Cell<bool>,
    /// The other groups show the same files.
    written: Rc<dyn Fn()>,
}

impl Group {
    pub fn new(store: &Rc<Store>, title: &str, written: Rc<dyn Fn()>) -> Rc<Self> {
        let widget = adw::PreferencesGroup::new();
        widget.set_title(title);
        Rc::new(Self {
            widget,
            store: store.clone(),
            rows: RefCell::default(),
            syncing: Cell::default(),
            written,
        })
    }

    pub fn add_all(self: &Rc<Self>, settings: &[Setting]) {
        for setting in settings {
            self.add(*setting);
        }
    }

    /// Adds a row for `setting`, and returns it.
    pub fn add(self: &Rc<Self>, setting: Setting) -> adw::PreferencesRow {
        let widget = match setting.kind {
            Kind::Switch { .. } => {
                let row = adw::SwitchRow::new();
                row.set_subtitle(setting.subtitle);
                Widget::Switch(row)
            }
            Kind::Choice { options, get } => {
                let current = get(&self.store.loaded().config);
                let (values, labels) = choices(options, &self.widget, current);
                let row = adw::ComboRow::new();
                row.set_subtitle(setting.subtitle);
                let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
                row.set_model(Some(&gtk::StringList::new(&labels)));
                if matches!(options, Options::Fonts) {
                    row.set_expression(Some(gtk::PropertyExpression::new(
                        gtk::StringObject::static_type(),
                        gtk::Expression::NONE,
                        "string",
                    )));
                    row.set_enable_search(true);
                }
                Widget::Choice {
                    row,
                    values: Rc::new(values),
                }
            }
            Kind::Number { min, max, step, .. } => {
                let row = spin_row(min.into(), max.into());
                row.adjustment().set_step_increment(step.into());
                row.adjustment().set_page_increment(f64::from(step) * 10.0);
                row.set_subtitle(setting.subtitle);
                Widget::Number(row)
            }
            Kind::Text { .. } => {
                let row = adw::EntryRow::new();
                row.set_show_apply_button(true);
                if !setting.subtitle.is_empty() {
                    row.set_tooltip_text(Some(setting.subtitle));
                }
                Widget::Text(row)
            }
        };
        widget.row().set_title(setting.title);

        let system = gtk::Label::new(Some("System"));
        system.add_css_class("dim-label");
        system.add_css_class("caption");
        system.set_tooltip_text(Some(&format!(
            "Set by {}",
            self.store.paths().system.display()
        )));
        widget.add_suffix(&system);
        self.widget.add(widget.row());
        let row = widget.row().clone();

        let bound = Rc::new(Bound {
            setting,
            widget,
            system,
            shown: RefCell::default(),
        });
        self.connect(&bound);
        self.rows.borrow_mut().push(bound);
        self.refresh();
        row
    }

    /// Writes a value chosen elsewhere than in its row.
    pub fn choose(&self, key: &'static [&'static str], value: Scalar) {
        let bound = self
            .rows
            .borrow()
            .iter()
            .find(|bound| bound.setting.key == key)
            .cloned();
        if let Some(bound) = bound {
            self.write(&bound, value);
        }
    }

    fn connect(self: &Rc<Self>, bound: &Rc<Bound>) {
        let (group, row) = (Rc::downgrade(self), Rc::downgrade(bound));
        let changed = move |value: Scalar| {
            if let (Some(group), Some(bound)) = (group.upgrade(), row.upgrade())
                && !group.syncing.get()
            {
                group.write(&bound, value);
            }
        };
        match &bound.widget {
            Widget::Switch(row) => {
                row.connect_active_notify(move |row| changed(Scalar::Bool(row.is_active())));
            }
            Widget::Choice { row, values } => {
                let values = values.clone();
                row.connect_selected_notify(move |row| {
                    if let Some(value) = values.get(row.selected() as usize) {
                        changed(Scalar::Text(value.clone()));
                    }
                });
            }
            Widget::Number(row) => {
                let changed = Rc::new(changed);
                let waiting: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
                let group = Rc::downgrade(self);
                row.connect_value_notify(move |row| {
                    if group.upgrade().is_none_or(|group| group.syncing.get()) {
                        return;
                    }
                    if let Some(source) = waiting.borrow_mut().take() {
                        source.remove();
                    }
                    let (changed, row, done) = (changed.clone(), row.clone(), waiting.clone());
                    let source = glib::timeout_add_local_once(SETTLE, move || {
                        done.borrow_mut().take();
                        changed(Scalar::Int(row.value().round() as i64));
                    });
                    *waiting.borrow_mut() = Some(source);
                });
            }
            Widget::Text(row) => {
                row.connect_apply(move |row| changed(Scalar::Text(row.text().into())));
            }
        }
    }

    fn write(&self, bound: &Bound, value: Scalar) {
        if bound.shown.borrow().as_ref() == Some(&value) {
            return;
        }
        match self.store.write(bound.setting.key, value) {
            Ok(()) => {
                self.widget.set_description(None);
                (self.written)();
            }
            Err(message) => {
                self.widget.set_description(Some(&format!(
                    "{} was not changed: {}",
                    bound.setting.title,
                    glib::markup_escape_text(&message)
                )));
                // Back to what still applies.
                bound.shown.replace(None);
            }
        }
        self.refresh();
    }

    /// Brings the rows up to the store's values.
    pub fn refresh(&self) {
        let rows = self.rows.borrow().clone();
        self.syncing.set(true);
        for bound in rows {
            let value = bound.setting.value(&self.store.loaded().config);
            // Only when it is news, so that typing is not overwritten.
            if bound.shown.borrow().as_ref() != Some(&value) {
                bound.widget.show(&value);
                bound.shown.replace(Some(value));
            }
            let from_system = self.store.origin(bound.setting.key) == Origin::System;
            bound.system.set_visible(from_system);
            let description = if from_system {
                "Set by the system configuration"
            } else {
                ""
            };
            bound
                .widget
                .row()
                .update_property(&[gtk::accessible::Property::Description(description)]);
        }
        self.syncing.set(false);
    }
}

/// A row for a whole number. libadwaita gives spin rows a role that leaves them
/// and all in them out of the accessibility tree; as a list item, like other
/// rows, it is there.
pub fn spin_row(min: f64, max: f64) -> adw::SpinRow {
    adw::SpinRow::builder()
        .accessible_role(gtk::AccessibleRole::ListItem)
        .adjustment(&gtk::Adjustment::new(min, min, max, 1.0, 10.0, 0.0))
        .climb_rate(1.0)
        .numeric(true)
        .build()
}

/// Has scrolling over a slider or a spin button scroll the page, not change the
/// number.
pub fn let_scroll_past(widget: &impl IsA<gtk::Widget>) {
    let controllers = widget.observe_controllers();
    let scrolling: Vec<_> = (0..controllers.n_items())
        .filter_map(|at| controllers.item(at))
        .filter_map(|c| c.downcast::<gtk::EventControllerScroll>().ok())
        .collect();
    for controller in scrolling {
        widget.remove_controller(&controller);
    }
}

/// The values of a choice row and their names. The current value is always
/// among them.
fn choices(
    options: Options,
    widget: &impl IsA<gtk::Widget>,
    current: String,
) -> (Vec<String>, Vec<String>) {
    match options {
        Options::Fixed(list) => list
            .iter()
            .map(|(value, label)| ((*value).to_owned(), (*label).to_owned()))
            .unzip(),
        Options::Fonts => {
            let mut families: Vec<String> = widget
                .pango_context()
                .list_families()
                .iter()
                .map(|family| family.name().to_string())
                .collect();
            families.push(current);
            families.sort_by_key(|name| name.to_lowercase());
            families.dedup();
            (families.clone(), families)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use halfling_config::Paths;

    use super::*;
    use crate::pages;

    /// Each row reads the key it writes.
    #[test]
    fn every_setting_reads_back_what_it_writes() {
        let dir = std::env::temp_dir().join(format!("halfling-bind-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let store = Store::new(Paths {
            system: dir.join("system.toml"),
            user: Some(dir.join("config.toml")),
            style: None,
            niri: None,
            state: None,
        });
        let all = pages::appearance::SETTINGS
            .iter()
            .chain(pages::bar::SETTINGS)
            .chain(pages::bar::CLOCK)
            .chain(pages::notifications::SETTINGS)
            .chain(pages::launcher::SETTINGS)
            .chain(pages::clipboard::SETTINGS)
            .chain(pages::capture::SETTINGS)
            .chain(pages::idle::SETTINGS)
            .chain(pages::idle::ATTEMPTS)
            .chain(pages::wallpaper::SETTINGS);
        for setting in all {
            let samples: Vec<Scalar> = match setting.kind {
                Kind::Switch { .. } => vec![Scalar::Bool(false), Scalar::Bool(true)],
                Kind::Number { min, max, .. } => {
                    vec![Scalar::Int(min.into()), Scalar::Int(max.into())]
                }
                Kind::Choice {
                    options: Options::Fixed(list),
                    ..
                } => list
                    .iter()
                    .map(|(value, _)| Scalar::Text((*value).to_owned()))
                    .collect(),
                Kind::Choice { .. } => vec![Scalar::Text("Some Family".into())],
                // Only a place will do for a directory.
                Kind::Text { .. }
                    if setting.key == ["capture", "directory"]
                        || setting.key == ["capture", "video_directory"] =>
                {
                    vec![Scalar::Text("/srv/shots".into())]
                }
                Kind::Text { .. } if setting.key == ["wallpaper", "color"] => {
                    vec![Scalar::Text("#102030".into())]
                }
                Kind::Text { .. } if setting.key[0] == "wallpaper" => {
                    vec![Scalar::Text("/srv/a.png".into())]
                }
                Kind::Text { .. } => vec![Scalar::Text("%H".into())],
            };
            for sample in samples {
                store
                    .write(setting.key, sample.clone())
                    .unwrap_or_else(|error| panic!("{}: {error}", setting.title));
                assert_eq!(
                    setting.value(&store.loaded().config),
                    sample,
                    "{}",
                    setting.title
                );
                assert_eq!(store.origin(setting.key), Origin::User);
            }
        }

        // A refusal is reported and changes nothing.
        let before = fs::read(dir.join("config.toml")).unwrap();
        let refused = store.write(&["bar", "size"], Scalar::Int(4));
        assert!(refused.unwrap_err().contains("out of range"));
        assert_eq!(fs::read(dir.join("config.toml")).unwrap(), before);
        fs::remove_dir_all(&dir).unwrap();
    }
}
