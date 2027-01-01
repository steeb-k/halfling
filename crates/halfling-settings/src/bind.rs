//! Config keys bound to libadwaita rows. A row shows the merged value, writes
//! the user file when changed, says why when the writer refuses, and marks a
//! value that comes from the system file or that `user.kdl` overrides.
//!
//! A new setting is one [`Setting`] in a page's list.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use halfling_config::edit::{Edit, Scalar};
use halfling_config::niri::Toggle;
use halfling_config::{Accent, Config, Origin};
use halfling_niri::UserKdl;

use crate::settle::Settle;
use crate::store::Store;
use crate::swatches::Swatches;

/// The values a choice row offers.
#[derive(Clone, Copy)]
pub enum Options {
    /// The value in the file, and what the list calls it.
    Fixed(&'static [(&'static str, &'static str)]),
    /// The installed font families.
    Fonts,
    /// The installed cursor themes.
    CursorThemes,
    /// The time zones there are; none is the system's.
    TimeZones,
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
    /// On, off, or what niri does.
    Toggle {
        get: fn(&Config) -> Toggle,
    },
    Number {
        min: u32,
        max: u32,
        /// How much one press of a button changes it.
        step: u32,
        get: fn(&Config) -> u32,
    },
    Signed {
        min: i32,
        max: i32,
        step: u32,
        get: fn(&Config) -> i32,
    },
    /// A number that can be left unsaid.
    Optional {
        min: f64,
        max: f64,
        step: f64,
        digits: u32,
        /// Where the control rests while unsaid: niri's own value.
        rest: f64,
        get: fn(&Config) -> Option<f64>,
    },
    Text {
        get: fn(&Config) -> String,
    },
    /// A program and its arguments, typed as one line with quotes.
    Words {
        get: fn(&Config) -> Vec<String>,
    },
    /// Text that names a color, with some to pick from.
    Color {
        get: fn(&Config) -> String,
    },
    /// The accent: swatches, and one's own from a chooser.
    Accent {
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
    /// The effective value; `None` if nothing is said.
    pub fn value(&self, config: &Config) -> Option<Scalar> {
        Some(match self.kind {
            Kind::Switch { get } => Scalar::Bool(get(config)),
            Kind::Choice { get, .. }
            | Kind::Text { get }
            | Kind::Color { get }
            | Kind::Accent { get } => Scalar::Text(get(config)),
            Kind::Words { get } => {
                Scalar::List(get(config).into_iter().map(Scalar::Text).collect())
            }
            Kind::Toggle { get } => match get(config) {
                Toggle::Default => Scalar::Text("default".into()),
                Toggle::On => Scalar::Bool(true),
                Toggle::Off => Scalar::Bool(false),
            },
            Kind::Number { get, .. } => Scalar::Int(get(config).into()),
            Kind::Signed { get, .. } => Scalar::Int(get(config).into()),
            Kind::Optional { get, digits, .. } => number(get(config)?, digits),
        })
    }
}

fn number(value: f64, digits: u32) -> Scalar {
    if digits == 0 {
        Scalar::Int(value.round() as i64)
    } else {
        let scale = 10f64.powi(digits as i32);
        Scalar::Float((value * scale).round() / scale)
    }
}

/// Where in niri's config what `key` sets is written, so that `user.kdl`
/// setting it too can be said. A section niri replaces whole stands for all
/// its keys.
pub fn kdl_paths(key: &[&str]) -> Vec<Vec<String>> {
    let kdl = |part: &str| part.replace('_', "-");
    let one = |path: &[&str]| vec![path.iter().map(|part| kdl(part)).collect::<Vec<_>>()];
    let either = |path: &[&str]| {
        ["on", "off"]
            .map(|last| {
                let mut path: Vec<_> = path.iter().map(|part| kdl(part)).collect();
                path.push(last.to_owned());
                path
            })
            .to_vec()
    };
    match key {
        [
            "niri",
            "input",
            "keyboard",
            "layout" | "variant" | "options" | "model",
        ] => one(&["input", "keyboard", "xkb"]),
        ["niri", "input", "keyboard", name] => one(&["input", "keyboard", name]),
        ["niri", "input", section @ ("touchpad" | "mouse"), ..] => one(&["input", section]),
        ["niri", "input", name] => one(&["input", name]),
        [
            "niri",
            "layout",
            section @ ("focus_ring" | "border" | "shadow"),
            "enabled",
        ] => either(&["layout", section]),
        ["niri", "layout", "shadow", "offset_x" | "offset_y"] => {
            one(&["layout", "shadow", "offset"])
        }
        ["niri", "layout", "struts", ..] => one(&["layout", "struts"]),
        ["niri", "layout", section, name] => one(&["layout", section, name]),
        ["niri", "layout", name] => one(&["layout", name]),
        ["niri", "animations", "enabled"] => either(&["animations"]),
        ["niri", "animations", name] => one(&["animations", name]),
        ["niri", "overview", name] => one(&["overview", name]),
        ["niri", "cursor", "theme"] => one(&["cursor", "xcursor_theme"]),
        ["niri", "cursor", "size"] => one(&["cursor", "xcursor_size"]),
        ["niri", "cursor", name] => one(&["cursor", name]),
        ["niri", "misc", "hotkey_overlay_at_startup"] => {
            one(&["hotkey_overlay", "skip_at_startup"])
        }
        ["niri", "misc", "hot_corners"] => one(&["gestures", "hot_corners"]),
        ["niri", "window", "prefer_no_csd"] => one(&["prefer_no_csd"]),
        ["niri", "window", "maximize_keeps_border"] => one(&["maximize-request-fills-column"]),
        ["niri", "window", "remember_size"] => one(&["remember-window-sizes"]),
        // Written into niri's one blur strength.
        ["terminal", "blur_strength"] => ["passes", "offset"]
            .map(|name| vec!["blur".to_owned(), name.to_owned()])
            .to_vec(),
        _ => Vec::new(),
    }
}

/// What `user.kdl` says in place of `key`, if anything.
pub fn overridden(user: &UserKdl, key: &[&str]) -> Option<String> {
    kdl_paths(key).iter().find_map(|path| {
        let path: Vec<&str> = path.iter().map(String::as_str).collect();
        user.says(&path).map(str::to_owned)
    })
}

/// What a screen reader calls `widget`.
pub fn named(widget: &impl IsA<gtk::Accessible>, name: &str) {
    // A button with a text is named after that unless told otherwise.
    widget.reset_relation(gtk::AccessibleRelation::LabelledBy);
    widget.update_property(&[gtk::accessible::Property::Label(name)]);
}

/// The accent colors, and black and white.
pub const SWATCHES: &[(&str, &str)] = &[
    ("#f5a524", "Amber"),
    ("#3584e4", "Blue"),
    ("#2190a4", "Teal"),
    ("#3a944a", "Green"),
    ("#c88800", "Yellow"),
    ("#ed5b00", "Orange"),
    ("#e62d42", "Red"),
    ("#d56199", "Pink"),
    ("#9141ac", "Purple"),
    ("#6f8396", "Slate"),
    ("#77767b", "Gray"),
    ("#ffffff", "White"),
    ("#000000", "Black"),
];

/// What the swatches look like, for the window's style sheet.
pub fn swatch_css() -> String {
    SWATCHES
        .iter()
        .map(|(color, name)| {
            format!(
                "button.swatch-{} {{ background: {color}; border: 1px solid alpha(currentColor, 0.3); }}\n",
                name.to_ascii_lowercase()
            )
        })
        .collect()
}

/// A button that offers the swatches; `chosen` gets the one taken.
fn palette(title: &str, chosen: impl Fn(&str) + 'static) -> gtk::MenuButton {
    let grid = gtk::Grid::new();
    grid.set_row_spacing(6);
    grid.set_column_spacing(6);
    let popover = gtk::Popover::new();
    let chosen = Rc::new(chosen);
    for (at, &(color, name)) in SWATCHES.iter().enumerate() {
        let button = gtk::Button::new();
        button.set_size_request(44, 44);
        button.add_css_class(&format!("swatch-{}", name.to_ascii_lowercase()));
        button.update_property(&[gtk::accessible::Property::Label(name)]);
        let (chosen, popover) = (chosen.clone(), popover.downgrade());
        button.connect_clicked(move |_| {
            if let Some(popover) = popover.upgrade() {
                popover.popdown();
            }
            chosen(color);
        });
        grid.attach(&button, (at % 4) as i32, (at / 4) as i32, 1, 1);
    }
    popover.set_child(Some(&grid));
    let button = gtk::MenuButton::new();
    button.set_icon_name("color-select-symbolic");
    button.set_popover(Some(&popover));
    button.set_valign(gtk::Align::Center);
    button.add_css_class("flat");
    let label = format!("Pick a color for {title}");
    button.update_property(&[gtk::accessible::Property::Label(&label)]);
    button
}

enum Widget {
    Switch(adw::SwitchRow),
    Choice {
        row: adw::ComboRow,
        /// The value behind each entry of the list.
        values: Rc<Vec<String>>,
    },
    Number(adw::SpinRow),
    Optional {
        row: adw::SpinRow,
        reset: gtk::Button,
    },
    Text(adw::EntryRow),
    Accent(AccentRow),
}

/// A row with its title above the swatches, which take the width.
struct AccentRow {
    row: adw::PreferencesRow,
    suffixes: gtk::Box,
    subtitle: gtk::Label,
    swatches: Swatches,
}

impl AccentRow {
    fn new(title: &str) -> Self {
        let heading = gtk::Label::new(Some(title));
        heading.set_xalign(0.0);
        heading.set_hexpand(true);
        heading.set_wrap(true);
        let suffixes = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        suffixes.append(&heading);
        let subtitle = gtk::Label::new(None);
        subtitle.set_xalign(0.0);
        subtitle.set_wrap(true);
        subtitle.add_css_class("caption");
        subtitle.add_css_class("dim-label");
        let swatches = Swatches::new(title);
        // Room for the rings around a swatch.
        swatches.widget.set_margin_top(6);
        swatches.widget.set_margin_bottom(6);
        swatches.widget.set_margin_start(6);
        swatches.widget.set_margin_end(6);
        let column = gtk::Box::new(gtk::Orientation::Vertical, 6);
        column.set_margin_top(12);
        column.set_margin_bottom(6);
        column.set_margin_start(12);
        column.set_margin_end(12);
        column.append(&suffixes);
        column.append(&subtitle);
        column.append(&swatches.widget);
        let row = adw::PreferencesRow::new();
        row.set_activatable(false);
        // The swatches take the keyboard, not the row around them.
        row.set_focusable(false);
        row.set_child(Some(&column));
        Self {
            row,
            suffixes,
            subtitle,
            swatches,
        }
    }
}

impl Widget {
    fn row(&self) -> &adw::PreferencesRow {
        match self {
            Self::Switch(row) => row.upcast_ref(),
            Self::Choice { row, .. } => row.upcast_ref(),
            Self::Number(row) | Self::Optional { row, .. } => row.upcast_ref(),
            Self::Text(row) => row.upcast_ref(),
            Self::Accent(accent) => &accent.row,
        }
    }

    fn add_suffix(&self, suffix: &impl IsA<gtk::Widget>) {
        match self {
            Self::Switch(row) => row.add_suffix(suffix),
            Self::Choice { row, .. } => row.add_suffix(suffix),
            Self::Number(row) | Self::Optional { row, .. } => row.add_suffix(suffix),
            Self::Text(row) => row.add_suffix(suffix),
            Self::Accent(accent) => accent.suffixes.append(suffix),
        }
    }

    fn set_subtitle(&self, subtitle: &str) {
        // An entry has no room for one.
        if let Self::Text(row) = self {
            return row.set_tooltip_text(Some(subtitle));
        }
        if let Self::Accent(accent) = self {
            accent.subtitle.set_visible(!subtitle.is_empty());
            return accent.subtitle.set_text(subtitle);
        }
        let subtitle = gtk::glib::markup_escape_text(subtitle);
        match self {
            Self::Switch(row) => row.set_subtitle(&subtitle),
            Self::Choice { row, .. } => row.set_subtitle(&subtitle),
            Self::Number(row) | Self::Optional { row, .. } => row.set_subtitle(&subtitle),
            Self::Text(_) | Self::Accent(_) => {}
        }
    }

    fn show(&self, value: Option<&Scalar>, rest: f64) {
        match (self, value) {
            (Self::Switch(row), Some(Scalar::Bool(on))) => row.set_active(*on),
            (Self::Choice { row, values }, Some(value)) => {
                let value = match value {
                    Scalar::Text(text) => text.clone(),
                    Scalar::Bool(on) => on.to_string(),
                    _ => return,
                };
                if let Some(at) = values.iter().position(|known| *known == value) {
                    row.set_selected(at as u32);
                }
            }
            (Self::Number(row), Some(Scalar::Int(number))) => row.set_value(*number as f64),
            (Self::Optional { row, .. }, value) => row.set_value(match value {
                Some(Scalar::Int(number)) => *number as f64,
                Some(Scalar::Float(number)) => *number,
                _ => rest,
            }),
            (Self::Text(row), Some(Scalar::List(words))) => {
                let words: Vec<String> = words
                    .iter()
                    .filter_map(|word| match word {
                        Scalar::Text(word) => Some(word.clone()),
                        _ => None,
                    })
                    .collect();
                let line = halfling_config::shortcuts::join(&words);
                if row.text() != line {
                    row.set_show_apply_button(false);
                    row.set_text(&line);
                    row.set_show_apply_button(true);
                }
            }
            // Set while it has the focus, it would offer to be applied again.
            (Self::Text(row), Some(Scalar::Text(text))) if row.text() != *text => {
                row.set_show_apply_button(false);
                row.set_text(text);
                row.set_show_apply_button(true);
            }
            (Self::Accent(accent), Some(Scalar::Text(text))) => {
                if let Ok(value) = Accent::parse(text) {
                    accent.swatches.show(value);
                }
            }
            _ => {}
        }
    }
}

struct Bound {
    setting: Setting,
    widget: Widget,
    system: gtk::Label,
    user: gtk::Label,
    /// What the row was last given: outer `None` before the first time.
    shown: RefCell<Option<Option<Scalar>>>,
    settle: Settle,
    /// Why this cannot be had here, said in place of the subtitle.
    unavailable: RefCell<Option<&'static str>>,
}

/// A group of bound rows.
pub struct Group {
    pub widget: adw::PreferencesGroup,
    store: Rc<Store>,
    rows: RefCell<Vec<Rc<Bound>>>,
    /// Rows are being brought up to date; that is not the user changing them.
    syncing: Cell<bool>,
    /// The description, while a refusal stands in its place.
    said: RefCell<Option<Option<gtk::glib::GString>>>,
    /// Whether the last refusal was over a config file with an error.
    broken: Cell<bool>,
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
            said: RefCell::default(),
            broken: Cell::default(),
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
            Kind::Switch { .. } => Widget::Switch(adw::SwitchRow::new()),
            Kind::Choice { options, get } => {
                let current = get(&self.store.loaded().config);
                let (values, labels) = choices(options, &self.widget, current);
                let row = combo_row(&labels);
                if !matches!(options, Options::Fixed(_)) {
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
            Kind::Toggle { .. } => Widget::Choice {
                row: combo_row(&["niri's default", "On", "Off"]),
                values: Rc::new(["default", "true", "false"].map(str::to_owned).to_vec()),
            },
            Kind::Number { min, max, step, .. } => {
                Widget::Number(stepped(min.into(), max.into(), step.into(), 0))
            }
            Kind::Signed { min, max, step, .. } => {
                Widget::Number(stepped(min.into(), max.into(), step.into(), 0))
            }
            Kind::Optional {
                min,
                max,
                step,
                digits,
                ..
            } => {
                let row = stepped(min, max, step, digits);
                let reset = gtk::Button::with_label("Default");
                reset.set_valign(gtk::Align::Center);
                reset.add_css_class("flat");
                let label = format!("Use niri's default for {}", setting.title);
                named(&reset, &label);
                Widget::Optional { row, reset }
            }
            Kind::Text { .. } | Kind::Color { .. } | Kind::Words { .. } => {
                let row = adw::EntryRow::new();
                row.set_show_apply_button(true);
                Widget::Text(row)
            }
            Kind::Accent { .. } => Widget::Accent(AccentRow::new(setting.title)),
        };
        widget.row().set_title(setting.title);
        widget.set_subtitle(setting.subtitle);

        let note = |text: &str, tip: &str| {
            let label = gtk::Label::new(Some(text));
            label.add_css_class("dim-label");
            label.add_css_class("caption");
            label.set_tooltip_text(Some(tip));
            label.set_visible(false);
            label
        };
        let system = note(
            "System",
            &format!("Set by {}", self.store.paths().system.display()),
        );
        let user = note("user.kdl", "Set in user.kdl, which wins");
        widget.add_suffix(&system);
        widget.add_suffix(&user);
        if let Widget::Optional { reset, .. } = &widget {
            widget.add_suffix(reset);
        }
        self.widget.add(widget.row());
        let row = widget.row().clone();

        let bound = Rc::new(Bound {
            setting,
            widget,
            system,
            user,
            shown: RefCell::default(),
            settle: Settle::default(),
            unavailable: RefCell::default(),
        });
        self.connect(&bound);
        self.rows.borrow_mut().push(bound);
        self.refresh();
        row
    }

    /// Shows `key`'s row as not to be had here, and says why.
    pub fn unavailable(&self, key: &[&str], why: &'static str) {
        let bound = self
            .rows
            .borrow()
            .iter()
            .find(|bound| bound.setting.key == key)
            .cloned();
        if let Some(bound) = bound {
            bound.unavailable.replace(Some(why));
            self.refresh();
        }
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
            self.write(&bound, Some(value));
        }
    }

    fn connect(self: &Rc<Self>, bound: &Rc<Bound>) {
        let (group, row) = (Rc::downgrade(self), Rc::downgrade(bound));
        let changed = Rc::new(move |value: Option<Scalar>| {
            if let (Some(group), Some(bound)) = (group.upgrade(), row.upgrade())
                && !group.syncing.get()
            {
                group.write(&bound, value);
            }
        });
        // A spin button held down writes once, after it stops.
        let spin = |row: &adw::SpinRow, digits: u32| {
            let (group, settle) = (Rc::downgrade(self), bound.settle.clone());
            let changed = changed.clone();
            row.connect_value_notify(move |row| {
                if group.upgrade().is_none_or(|group| group.syncing.get()) {
                    return;
                }
                let (changed, value) = (changed.clone(), number(row.value(), digits));
                settle.put(move || changed(Some(value)));
            });
        };
        let color = matches!(bound.setting.kind, Kind::Color { .. });
        match &bound.widget {
            Widget::Accent(accent) => accent.swatches.connect_chosen(move |text| {
                changed(Some(Scalar::Text(text.to_owned())));
            }),
            Widget::Switch(row) => {
                row.connect_active_notify(move |row| changed(Some(Scalar::Bool(row.is_active()))));
            }
            Widget::Choice { row, values } => {
                let values = values.clone();
                let toggle = matches!(bound.setting.kind, Kind::Toggle { .. });
                row.connect_selected_notify(move |row| {
                    if let Some(value) = values.get(row.selected() as usize) {
                        changed(Some(match value.as_str() {
                            "true" if toggle => Scalar::Bool(true),
                            "false" if toggle => Scalar::Bool(false),
                            text => Scalar::Text(text.to_owned()),
                        }));
                    }
                });
            }
            Widget::Number(row) => spin(row, 0),
            Widget::Optional { row, reset } => {
                let digits = match bound.setting.kind {
                    Kind::Optional { digits, .. } => digits,
                    _ => 0,
                };
                spin(row, digits);
                let settle = bound.settle.clone();
                reset.connect_clicked(move |_| {
                    settle.cancel();
                    changed(None);
                });
            }
            Widget::Text(row) => {
                if color {
                    let changed = changed.clone();
                    let button = palette(bound.setting.title, move |color| {
                        changed(Some(Scalar::Text(color.to_owned())));
                    });
                    row.add_suffix(&button);
                }
                if matches!(bound.setting.kind, Kind::Words { .. }) {
                    let group = Rc::downgrade(self);
                    row.connect_apply(move |row| {
                        match halfling_config::shortcuts::words(&row.text()) {
                            Ok(words) => changed(Some(Scalar::List(
                                words.into_iter().map(Scalar::Text).collect(),
                            ))),
                            Err(message) => {
                                if let Some(group) = group.upgrade() {
                                    group.refuse(&message);
                                }
                            }
                        }
                    });
                } else {
                    row.connect_apply(move |row| {
                        changed(Some(Scalar::Text(row.text().into())));
                    });
                }
            }
        }
    }

    /// Says why nothing was written, in place of the description.
    fn refuse(&self, message: &str) {
        self.said
            .borrow_mut()
            .get_or_insert_with(|| self.widget.description());
        self.widget
            .set_description(Some(&gtk::glib::markup_escape_text(message)));
    }

    fn write(&self, bound: &Bound, value: Option<Scalar>) {
        if bound.shown.borrow().as_ref() == Some(&value) {
            return;
        }
        let key = bound.setting.key.iter().copied();
        let edit = match value {
            Some(value) => Edit::set(key, value),
            None => Edit::unset(key),
        };
        match self.store.change(&[edit]) {
            Ok(()) => {
                self.unsay();
                (self.written)();
            }
            Err(message) => {
                self.broken.set(!self.store.loaded().errors.is_empty());
                self.refuse(&format!(
                    "{} was not changed: {message}",
                    bound.setting.title
                ));
                // Back to what still applies.
                bound.shown.replace(None);
            }
        }
        self.refresh();
    }

    /// Puts the group's own description back after a refusal.
    fn unsay(&self) {
        self.broken.set(false);
        if let Some(said) = self.said.take() {
            self.widget.set_description(said.as_deref());
        }
    }

    /// Brings the rows up to the store's values.
    pub fn refresh(&self) {
        if self.broken.get() && self.store.loaded().errors.is_empty() {
            self.unsay();
        }
        let rows = self.rows.borrow().clone();
        self.syncing.set(true);
        for bound in rows {
            let setting = &bound.setting;
            let value = setting.value(&self.store.loaded().config);
            let rest = match setting.kind {
                Kind::Optional { rest, .. } => rest,
                _ => 0.0,
            };
            // Only when it is news, so that typing is not overwritten; and not
            // while a newer value is on its way.
            if bound.shown.borrow().as_ref() != Some(&value) && !bound.settle.is_waiting() {
                bound.widget.show(value.as_ref(), rest);
                bound.shown.replace(Some(value.clone()));
            }
            let theirs = overridden(&self.store.user_kdl(), setting.key);
            let subtitle = match (&theirs, &setting.kind) {
                (Some(line), _) => format!("Set in user.kdl, which wins: {line}"),
                (None, Kind::Optional { .. }) if value.is_none() => {
                    let not_set = "Not set: niri decides";
                    if setting.subtitle.is_empty() {
                        not_set.to_owned()
                    } else {
                        format!("{}. {not_set}", setting.subtitle)
                    }
                }
                (None, _) => setting.subtitle.to_owned(),
            };
            let unavailable = *bound.unavailable.borrow();
            bound
                .widget
                .set_subtitle(unavailable.unwrap_or(subtitle.as_str()));
            if let Widget::Optional { reset, .. } = &bound.widget {
                reset.set_visible(value.is_some() && theirs.is_none());
            }
            bound
                .widget
                .row()
                .set_sensitive(theirs.is_none() && unavailable.is_none());
            bound.user.set_visible(theirs.is_some());
            let from_system = self.store.origin(setting.key) == Origin::System;
            bound.system.set_visible(from_system && theirs.is_none());
            let description = if theirs.is_some() {
                "Set in user.kdl"
            } else if from_system {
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

fn combo_row<S: AsRef<str>>(labels: &[S]) -> adw::ComboRow {
    let row = adw::ComboRow::new();
    let labels: Vec<&str> = labels.iter().map(AsRef::as_ref).collect();
    row.set_model(Some(&gtk::StringList::new(&labels)));
    row
}

fn stepped(min: f64, max: f64, step: f64, digits: u32) -> adw::SpinRow {
    let row = spin_row(min, max);
    row.adjustment().set_step_increment(step);
    row.adjustment().set_page_increment(step * 10.0);
    row.set_digits(digits);
    row
}

/// A row for a number. libadwaita gives spin rows a role that leaves them
/// and all in them out of the accessibility tree; as a list item, like other
/// rows, it is there.
pub fn spin_row(min: f64, max: f64) -> adw::SpinRow {
    let row = adw::SpinRow::builder()
        .accessible_role(gtk::AccessibleRole::ListItem)
        .adjustment(&gtk::Adjustment::new(min, min, max, 1.0, 10.0, 0.0))
        .climb_rate(1.0)
        .numeric(true)
        .build();
    row.connect_input(|row| unless_written(&row.text(), row.value()));
    let_scroll_past(&row);
    row
}

/// What a field for a number that says `value` is read as, when not as what is
/// written there. Typing a letter over the number leaves nothing, which GTK
/// reads as 0: "never", for some.
pub fn unless_written(text: &str, value: f64) -> Option<Result<f64, ()>> {
    let written = text.chars().any(|c| c.is_ascii_digit());
    (!written).then_some(Ok(value))
}

/// Has scrolling over a slider or a spin button scroll the page, not change the
/// number.
pub fn let_scroll_past(widget: &impl IsA<gtk::Widget>) {
    let widget = widget.upcast_ref::<gtk::Widget>();
    if widget.is::<gtk::Scale>() || widget.is::<gtk::SpinButton>() {
        let controllers = widget.observe_controllers();
        let scrolling: Vec<_> = (0..controllers.n_items())
            .filter_map(|at| controllers.item(at))
            .filter_map(|c| c.downcast::<gtk::EventControllerScroll>().ok())
            .collect();
        for controller in scrolling {
            widget.remove_controller(&controller);
        }
    }
    let children = std::iter::successors(widget.first_child(), WidgetExt::next_sibling);
    for child in children {
        let_scroll_past(&child);
    }
}

/// The names of the folders that hold a cursor theme.
fn cursor_themes() -> Vec<String> {
    let data = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|dirs| !dirs.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let mut dirs: Vec<std::path::PathBuf> = data
        .split(':')
        .map(|dir| std::path::Path::new(dir).join("icons"))
        .collect();
    if let Some(home) = std::env::var_os("HOME") {
        let home = std::path::Path::new(&home);
        dirs.push(home.join(".icons"));
        dirs.push(home.join(".local/share/icons"));
    }
    dirs.iter()
        .filter_map(|dir| std::fs::read_dir(dir).ok())
        .flatten()
        .flatten()
        .filter(|theme| theme.path().join("cursors").is_dir())
        .filter_map(|theme| theme.file_name().into_string().ok())
        .collect()
}

/// The values of a choice row and their names. The current value is always
/// among them.
fn choices(
    options: Options,
    widget: &impl IsA<gtk::Widget>,
    current: String,
) -> (Vec<String>, Vec<String>) {
    let named = |mut names: Vec<String>| {
        names.push(current.clone());
        names.sort_by_key(|name| name.to_lowercase());
        names.dedup();
        (names.clone(), names)
    };
    match options {
        Options::Fixed(list) => list
            .iter()
            .map(|(value, label)| ((*value).to_owned(), (*label).to_owned()))
            .unzip(),
        Options::Fonts => named(
            widget
                .pango_context()
                .list_families()
                .iter()
                .map(|family| family.name().to_string())
                .collect(),
        ),
        Options::CursorThemes => named(cursor_themes()),
        Options::TimeZones => {
            let mut values = vec![String::new()];
            values.extend(halfling_services::zone::names());
            if !values.contains(&current) {
                values.push(current);
            }
            let label = |zone: &String| match zone.as_str() {
                "" => "The system\u{2019}s".to_owned(),
                zone => zone.replace('_', " "),
            };
            let labels = values.iter().map(label).collect();
            (values, labels)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use halfling_config::Paths;

    use super::*;
    use crate::pages;

    #[test]
    fn a_number_field_with_no_number_in_it_keeps_its_value() {
        for text in ["", " ", "-", "."] {
            assert_eq!(unless_written(text, 4.0), Some(Ok(4.0)), "{text:?}");
        }
        for text in ["0", "12", "-3", "1.5"] {
            assert_eq!(unless_written(text, 4.0), None, "{text:?}");
        }
    }

    #[test]
    fn a_key_is_looked_for_where_it_is_rendered() {
        let user = |path: &str| {
            let dir = std::env::temp_dir().join(format!("halfling-kdl-{}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            let mut text = String::new();
            let parts: Vec<_> = path.split('/').collect();
            for part in &parts {
                text.push_str(part);
                text.push_str(" {\n");
            }
            text.push_str(&"}\n".repeat(parts.len()));
            fs::write(dir.join("user.kdl"), text).unwrap();
            let user = UserKdl::read(&dir);
            fs::remove_dir_all(&dir).unwrap();
            user
        };
        let said = |path: &str, key: &[&str]| overridden(&user(path), key).is_some();
        assert!(said(
            "input/keyboard/xkb",
            &["niri", "input", "keyboard", "layout"]
        ));
        assert!(said(
            "input/mouse",
            &["niri", "input", "mouse", "natural_scroll"]
        ));
        assert!(said(
            "layout/focus-ring/off",
            &["niri", "layout", "focus_ring", "enabled"]
        ));
        assert!(said("cursor/xcursor-size", &["niri", "cursor", "size"]));
        assert!(!said("layout/border/width", &["niri", "layout", "gaps"]));
        assert!(!said("layout/gaps", &["appearance", "font"]));
    }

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
            .chain(pages::clock::SETTINGS)
            .chain(pages::clock::UNITS)
            .chain(pages::notifications::SETTINGS)
            .chain(pages::launcher::SETTINGS)
            .chain(pages::clipboard::SETTINGS)
            .chain(pages::capture::SETTINGS)
            .chain(pages::idle::SETTINGS)
            .chain(pages::wallpaper::SETTINGS)
            .chain(pages::windows::settings())
            .chain(pages::keyboard::settings())
            .chain(pages::mouse::settings())
            .chain(pages::sound::settings())
            .chain(pages::lock::settings())
            .chain(pages::shortcuts::SETTINGS)
            .chain(pages::about::SETTINGS)
            .chain(pages::terminal::settings());
        for setting in all {
            let samples: Vec<Scalar> = match setting.kind {
                Kind::Switch { .. } => vec![Scalar::Bool(false), Scalar::Bool(true)],
                Kind::Number { min, max, .. } => {
                    vec![Scalar::Int(min.into()), Scalar::Int(max.into())]
                }
                Kind::Signed { min, max, .. } => {
                    vec![Scalar::Int(min.into()), Scalar::Int(max.into())]
                }
                Kind::Optional {
                    min, max, digits, ..
                } => vec![number(min, digits), number(max, digits)],
                Kind::Toggle { .. } => vec![
                    Scalar::Bool(false),
                    Scalar::Bool(true),
                    Scalar::Text("default".into()),
                ],
                Kind::Choice {
                    options: Options::Fixed(list),
                    ..
                } => list
                    .iter()
                    .map(|(value, _)| Scalar::Text((*value).to_owned()))
                    .collect(),
                Kind::Choice {
                    options: Options::TimeZones,
                    ..
                } => vec![
                    Scalar::Text("UTC".into()),
                    Scalar::Text("Europe/Berlin".into()),
                ],
                Kind::Choice { .. } => vec![Scalar::Text("Some Family".into())],
                Kind::Color { .. } => vec![Scalar::Text("#102030".into())],
                Kind::Accent { .. } => {
                    vec![Scalar::Text("teal".into()), Scalar::Text("#102030".into())]
                }
                Kind::Words { .. } => vec![Scalar::List(vec![
                    Scalar::Text("tmux".into()),
                    Scalar::Text("a b".into()),
                ])],
                Kind::Text { .. } => {
                    let text = match setting.key {
                        // Only a place will do for a directory.
                        ["capture", "directory" | "video_directory"] => "/srv/shots",
                        ["wallpaper", ..] => "/srv/a.png",
                        [.., "options"] => "caps:escape",
                        [.., "model"] => "pc105",
                        ["terminal", "output"] => "eDP-1",
                        _ => "%H",
                    };
                    vec![Scalar::Text(text.into())]
                }
            };
            for sample in samples {
                store
                    .write(setting.key, sample.clone())
                    .unwrap_or_else(|error| panic!("{}: {error}", setting.title));
                assert_eq!(
                    setting.value(&store.loaded().config),
                    Some(sample),
                    "{}",
                    setting.title
                );
                assert_eq!(store.origin(setting.key), Origin::User);
            }
            // Unsaid again.
            if matches!(setting.kind, Kind::Optional { .. }) {
                store
                    .change(&[Edit::unset(setting.key.iter().copied())])
                    .unwrap();
                assert_eq!(
                    setting.value(&store.loaded().config),
                    None,
                    "{}",
                    setting.title
                );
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
