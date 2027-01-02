//! Config keys bound to libadwaita rows. A row shows the merged value, writes
//! the user file when changed, says why when the writer refuses, and marks a
//! value that comes from the system file or that `user.kdl` overrides.
//!
//! A new setting is one [`Setting`] in a page's list.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use halfling_config::edit::{Edit, Scalar};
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

/// One value of a [`Kind::Computed`] list, and what it is called.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    /// What is written to the file: text or a number.
    pub value: Scalar,
    pub label: String,
}

#[allow(dead_code)]
impl Choice {
    pub fn text(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            value: Scalar::Text(value.into()),
            label: label.into(),
        }
    }

    pub fn number(value: i64, label: impl Into<String>) -> Self {
        Self {
            value: Scalar::Int(value),
            label: label.into(),
        }
    }
}

/// How a row looks and what it reads and writes. Every kind has its value
/// read by `get` from the merged config, so that a row always shows the value
/// in effect; there is no "not set" state to show.
// Some kinds wait for the pages that will use them.
#[allow(dead_code)]
#[derive(Clone, Copy)]
pub enum Kind {
    /// An on/off switch.
    Switch {
        get: fn(&Config) -> bool,
    },
    /// One of a few values, in a dropdown.
    Choice {
        options: Options,
        get: fn(&Config) -> String,
    },
    /// A whole number in a spin row, from `min` to `max`.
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
    /// A number with decimals in a spin row. `digits` decimals are shown and
    /// written; the value is always said, so the row always shows it.
    Decimal {
        min: f64,
        max: f64,
        step: f64,
        digits: u32,
        get: fn(&Config) -> f64,
    },
    /// A number that can be left unsaid. Only for settings that have not been
    /// given a value of ours yet; prefer [`Kind::Decimal`]. Unsaid, the row
    /// shows `rest`, and a button puts it back.
    Optional {
        min: f64,
        max: f64,
        step: f64,
        digits: u32,
        /// What the row shows while nothing is said.
        rest: f64,
        get: fn(&Config) -> Option<f64>,
    },
    /// A slider with its value written beside it, from `min` to `max`. Write
    /// `digits: 0` for a setting that is a whole number. `unit` follows the
    /// number in the label (`"%"`, `" ms"`; empty for none).
    ///
    /// ```ignore
    /// kind: Kind::Slider { min: 0.0, max: 100.0, step: 5.0, digits: 0, unit: "%",
    ///                      get: |c| f64::from(c.audio.max) },
    /// ```
    Slider {
        min: f64,
        max: f64,
        step: f64,
        digits: u32,
        unit: &'static str,
        get: fn(&Config) -> f64,
    },
    /// A slider that stops at a few named marks only, such as Slow, Normal
    /// and Fast. Each mark is a label and the value it writes (`digits` as for
    /// [`Kind::Slider`]); the marks are in order. A value between two marks
    /// shows at the nearer one.
    ///
    /// ```ignore
    /// kind: Kind::Marks { marks: &[("Slow", 1.0), ("Normal", 2.0), ("Fast", 4.0)],
    ///                     digits: 0, get: |c| f64::from(c.x) },
    /// ```
    Marks {
        marks: &'static [(&'static str, f64)],
        digits: u32,
        get: fn(&Config) -> f64,
    },
    /// A folder: its name, and a button that opens a chooser. Writes the
    /// path as text; empty is no folder.
    Folder {
        get: fn(&Config) -> String,
    },
    /// A picture: its file name, and a button that opens a chooser that
    /// shows pictures. Writes the path as text; empty is no picture.
    Picture {
        get: fn(&Config) -> String,
    },
    /// A color, chosen in the system's color dialog. Writes `#rrggbb`. An
    /// empty or unreadable value shows as black until a color is chosen.
    ColorPicker {
        get: fn(&Config) -> String,
    },
    /// A dropdown whose choices are worked out when the row is built, such
    /// as the installed applications of a kind, or the sizes a screen has.
    /// `choices` gives the values and their names; `get` gives the value in
    /// effect, which is added to the list if it is not there. Values are text
    /// or whole numbers, as [`Choice`] says.
    Computed {
        choices: fn() -> Vec<Choice>,
        get: fn(&Config) -> Scalar,
    },
    /// A whole number that is shown in another unit than it is stored in:
    /// `factor` stored units make one shown unit, so that seconds stored and
    /// minutes shown are `factor: 60.0`, and bytes stored and MB shown are
    /// `factor: 1_000_000.0`. `min`, `max`, `step` and `digits` are in the
    /// shown unit; `unit` is named beside the number (`"min"`). What is
    /// written is rounded to a whole stored number.
    ///
    /// ```ignore
    /// kind: Kind::Scaled { min: 1.0, max: 60.0, step: 1.0, digits: 0, factor: 60.0,
    ///                      unit: "min", get: |c| u64::from(c.idle.seconds) },
    /// ```
    Scaled {
        min: f64,
        max: f64,
        step: f64,
        digits: u32,
        factor: f64,
        unit: &'static str,
        get: fn(&Config) -> u64,
    },
    Text {
        get: fn(&Config) -> String,
    },
    /// A program and its arguments, typed as one line with quotes.
    Words {
        get: fn(&Config) -> Vec<String>,
    },
    /// Text that names a color, with some to pick from. Prefer
    /// [`Kind::ColorPicker`].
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
            | Kind::Folder { get }
            | Kind::Picture { get }
            | Kind::ColorPicker { get }
            | Kind::Accent { get } => Scalar::Text(get(config)),
            Kind::Words { get } => {
                Scalar::List(get(config).into_iter().map(Scalar::Text).collect())
            }
            Kind::Number { get, .. } => Scalar::Int(get(config).into()),
            Kind::Signed { get, .. } => Scalar::Int(get(config).into()),
            Kind::Decimal { get, digits, .. }
            | Kind::Slider { get, digits, .. }
            | Kind::Marks { get, digits, .. } => number(get(config), digits),
            Kind::Computed { get, .. } => get(config),
            Kind::Scaled { get, .. } => Scalar::Int(i64::try_from(get(config)).unwrap_or(i64::MAX)),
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
    /// A spin row in a unit other than the stored one.
    Scaled {
        row: adw::SpinRow,
        factor: f64,
    },
    Optional {
        row: adw::SpinRow,
        reset: gtk::Button,
    },
    Slider {
        row: adw::ActionRow,
        scale: gtk::Scale,
        /// The named stops of a [`Kind::Marks`], else `None`.
        marks: Option<&'static [(&'static str, f64)]>,
    },
    /// A folder or a picture: its name, and the button that chooses one.
    Picker {
        row: adw::ActionRow,
        name: gtk::Label,
        button: gtk::Button,
    },
    Hue {
        row: adw::ActionRow,
        button: gtk::ColorDialogButton,
    },
    Computed {
        row: adw::ComboRow,
        values: Rc<Vec<Scalar>>,
    },
    Text(adw::EntryRow),
    Accent(AccentRow),
}

/// The text beside a slider: the value with its decimals and unit.
fn slider_text(value: f64, digits: u32, unit: &str) -> String {
    format!("{value:.*}{unit}", digits as usize)
}

/// The mark whose value is nearest `value`.
fn nearest_mark(marks: &[(&str, f64)], value: f64) -> usize {
    marks
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| (a.1 - value).abs().total_cmp(&(b.1 - value).abs()))
        .map_or(0, |(at, _)| at)
}

/// A whole stored number for `shown` of a unit that is `factor` stored ones.
fn stored(shown: f64, factor: f64) -> Scalar {
    Scalar::Int((shown * factor).round() as i64)
}

/// What a stored number is in a unit that is `factor` stored ones.
fn shown(stored: i64, factor: f64) -> f64 {
    stored as f64 / factor
}

/// `#rrggbb` for a color.
fn hex(color: &gtk::gdk::RGBA) -> String {
    let part = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!(
        "#{:02x}{:02x}{:02x}",
        part(color.red()),
        part(color.green()),
        part(color.blue())
    )
}

/// What a value that is not in a list of choices is called there.
fn scalar_label(value: &Scalar) -> String {
    match value {
        Scalar::Text(text) => text.clone(),
        Scalar::Int(number) => number.to_string(),
        Scalar::Float(number) => number.to_string(),
        Scalar::Bool(on) => on.to_string(),
        Scalar::List(_) => String::new(),
    }
}

/// A row with a slider. With `marks`, the slider runs over their positions.
fn slider_row(
    title: &str,
    (min, max, step): (f64, f64, f64),
    digits: u32,
    unit: &'static str,
    marks: Option<&'static [(&'static str, f64)]>,
) -> Widget {
    let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, min, max, step);
    scale.set_draw_value(false);
    scale.set_valign(gtk::Align::Center);
    scale.set_width_request(200);
    scale.update_property(&[gtk::accessible::Property::Label(title)]);
    let_scroll_past(&scale);
    let row = adw::ActionRow::new();
    row.set_use_markup(false);
    // Clicking the row is no reason to move the slider.
    row.set_activatable(false);
    match marks {
        Some(marks) => {
            scale.set_round_digits(0);
            scale.set_has_origin(false);
            for (at, (label, _)) in marks.iter().enumerate() {
                scale.add_mark(at as f64, gtk::PositionType::Bottom, Some(label));
            }
            let spoken = move |scale: &gtk::Scale| {
                let text = marks
                    .get(scale.value().round() as usize)
                    .map_or("", |m| m.0);
                scale.update_property(&[gtk::accessible::Property::ValueText(text)]);
            };
            spoken(&scale);
            scale.connect_value_changed(spoken);
        }
        None => {
            let label = gtk::Label::new(None);
            label.add_css_class("dim-label");
            label.add_css_class("numeric");
            label.set_width_chars(5);
            label.set_xalign(1.0);
            label.set_valign(gtk::Align::Center);
            row.add_suffix(&label);
            let text = move |scale: &gtk::Scale| {
                let text = slider_text(scale.value(), digits, unit);
                label.set_text(&text);
                scale.update_property(&[gtk::accessible::Property::ValueText(&text)]);
            };
            text(&scale);
            scale.connect_value_changed(text);
        }
    }
    row.add_suffix(&scale);
    Widget::Slider { row, scale, marks }
}

/// A row that names a file or folder and has a button to choose another.
fn picker_row(title: &str) -> Widget {
    let row = adw::ActionRow::new();
    row.set_use_markup(false);
    row.set_activatable(false);
    let name = gtk::Label::new(None);
    name.add_css_class("dim-label");
    name.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    name.set_max_width_chars(28);
    name.set_valign(gtk::Align::Center);
    row.add_suffix(&name);
    let button = gtk::Button::with_label("Choose\u{2026}");
    button.set_valign(gtk::Align::Center);
    named(&button, &format!("Choose {title}"));
    row.add_suffix(&button);
    Widget::Picker { row, name, button }
}

/// A row with a button that opens the color chooser.
fn hue_row(title: &str) -> Widget {
    let dialog = gtk::ColorDialog::new();
    dialog.set_title(title);
    dialog.set_with_alpha(false);
    let button = gtk::ColorDialogButton::new(Some(dialog));
    button.set_valign(gtk::Align::Center);
    named(&button, title);
    let row = adw::ActionRow::new();
    row.set_use_markup(false);
    row.set_activatable(false);
    row.add_suffix(&button);
    Widget::Hue { row, button }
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
            Self::Choice { row, .. } | Self::Computed { row, .. } => row.upcast_ref(),
            Self::Number(row) | Self::Optional { row, .. } | Self::Scaled { row, .. } => {
                row.upcast_ref()
            }
            Self::Slider { row, .. } | Self::Picker { row, .. } | Self::Hue { row, .. } => {
                row.upcast_ref()
            }
            Self::Text(row) => row.upcast_ref(),
            Self::Accent(accent) => &accent.row,
        }
    }

    fn add_suffix(&self, suffix: &impl IsA<gtk::Widget>) {
        match self {
            Self::Switch(row) => row.add_suffix(suffix),
            Self::Choice { row, .. } | Self::Computed { row, .. } => row.add_suffix(suffix),
            Self::Number(row) | Self::Optional { row, .. } | Self::Scaled { row, .. } => {
                row.add_suffix(suffix)
            }
            Self::Slider { row, .. } | Self::Picker { row, .. } | Self::Hue { row, .. } => {
                row.add_suffix(suffix)
            }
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
            Self::Choice { row, .. } | Self::Computed { row, .. } => row.set_subtitle(&subtitle),
            Self::Number(row) | Self::Optional { row, .. } | Self::Scaled { row, .. } => {
                row.set_subtitle(&subtitle)
            }
            Self::Slider { row, .. } | Self::Picker { row, .. } | Self::Hue { row, .. } => {
                row.set_subtitle(&subtitle)
            }
            Self::Text(_) | Self::Accent(_) => {}
        }
    }

    fn show(&self, value: Option<&Scalar>, rest: f64) {
        let number = |value: Option<&Scalar>| match value {
            Some(Scalar::Int(number)) => Some(*number as f64),
            Some(Scalar::Float(number)) => Some(*number),
            _ => None,
        };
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
            (Self::Computed { row, values }, Some(value)) => {
                if let Some(at) = values.iter().position(|known| known == value) {
                    row.set_selected(at as u32);
                }
            }
            (Self::Number(row), value @ Some(_)) => {
                if let Some(number) = number(value) {
                    row.set_value(number);
                }
            }
            (Self::Scaled { row, factor }, Some(Scalar::Int(stored))) => {
                row.set_value(shown(*stored, *factor));
            }
            (Self::Optional { row, .. }, value) => row.set_value(number(value).unwrap_or(rest)),
            (Self::Slider { scale, marks, .. }, value @ Some(_)) => {
                if let Some(number) = number(value) {
                    scale.set_value(match marks {
                        Some(marks) => nearest_mark(marks, number) as f64,
                        None => number,
                    });
                }
            }
            (Self::Picker { name, button, .. }, Some(Scalar::Text(path))) => {
                let shown = std::path::Path::new(path)
                    .file_name()
                    .map_or(String::new(), |name| name.to_string_lossy().into_owned());
                name.set_text(if path.is_empty() { "None" } else { &shown });
                name.set_tooltip_text((!path.is_empty()).then_some(path.as_str()));
                button.set_tooltip_text((!path.is_empty()).then_some(path.as_str()));
            }
            (Self::Hue { button, .. }, Some(Scalar::Text(text))) => {
                let color = gtk::gdk::RGBA::parse(text)
                    .unwrap_or_else(|_| gtk::gdk::RGBA::new(0.0, 0.0, 0.0, 1.0));
                if hex(&button.rgba()) != hex(&color) {
                    button.set_rgba(&color);
                }
            }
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
            Kind::Number { min, max, step, .. } => {
                Widget::Number(stepped(min.into(), max.into(), step.into(), 0))
            }
            Kind::Signed { min, max, step, .. } => {
                Widget::Number(stepped(min.into(), max.into(), step.into(), 0))
            }
            Kind::Decimal {
                min,
                max,
                step,
                digits,
                ..
            } => Widget::Number(stepped(min, max, step, digits)),
            Kind::Scaled {
                min,
                max,
                step,
                digits,
                factor,
                unit,
                ..
            } => {
                let row = stepped(min, max, step, digits);
                if !unit.is_empty() {
                    let label = gtk::Label::new(Some(unit));
                    label.add_css_class("dim-label");
                    label.set_valign(gtk::Align::Center);
                    row.add_suffix(&label);
                }
                Widget::Scaled { row, factor }
            }
            Kind::Optional {
                min,
                max,
                step,
                digits,
                rest,
                ..
            } => {
                let row = stepped(min, max, step, digits);
                let reset = gtk::Button::with_label("Reset");
                reset.set_valign(gtk::Align::Center);
                reset.add_css_class("flat");
                let label = format!(
                    "Reset {} to {}",
                    setting.title,
                    slider_text(rest, digits, "")
                );
                named(&reset, &label);
                Widget::Optional { row, reset }
            }
            Kind::Slider {
                min,
                max,
                step,
                digits,
                unit,
                ..
            } => slider_row(setting.title, (min, max, step), digits, unit, None),
            Kind::Marks { marks, .. } => slider_row(
                setting.title,
                (0.0, marks.len().saturating_sub(1) as f64, 1.0),
                0,
                "",
                Some(marks),
            ),
            Kind::Folder { .. } | Kind::Picture { .. } => picker_row(setting.title),
            Kind::ColorPicker { .. } => hue_row(setting.title),
            Kind::Computed { choices, get } => {
                let mut list = choices();
                let current = get(&self.store.loaded().config);
                if !list.iter().any(|choice| choice.value == current) {
                    list.push(Choice {
                        label: scalar_label(&current),
                        value: current,
                    });
                }
                let labels: Vec<&str> = list.iter().map(|choice| choice.label.as_str()).collect();
                let row = combo_row(&labels);
                row.set_expression(Some(gtk::PropertyExpression::new(
                    gtk::StringObject::static_type(),
                    gtk::Expression::NONE,
                    "string",
                )));
                row.set_enable_search(true);
                Widget::Computed {
                    row,
                    values: Rc::new(list.into_iter().map(|choice| choice.value).collect()),
                }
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
                row.connect_selected_notify(move |row| {
                    if let Some(value) = values.get(row.selected() as usize) {
                        changed(Some(Scalar::Text(value.clone())));
                    }
                });
            }
            Widget::Computed { row, values } => {
                let values = values.clone();
                row.connect_selected_notify(move |row| {
                    if let Some(value) = values.get(row.selected() as usize) {
                        changed(Some(value.clone()));
                    }
                });
            }
            Widget::Number(row) => {
                let digits = match bound.setting.kind {
                    Kind::Decimal { digits, .. } => digits,
                    _ => 0,
                };
                spin(row, digits);
            }
            Widget::Scaled { row, factor } => {
                let (group, settle) = (Rc::downgrade(self), bound.settle.clone());
                let factor = *factor;
                row.connect_value_notify(move |row| {
                    if group.upgrade().is_none_or(|group| group.syncing.get()) {
                        return;
                    }
                    let (changed, value) = (changed.clone(), stored(row.value(), factor));
                    settle.put(move || changed(Some(value)));
                });
            }
            Widget::Slider { scale, marks, .. } => {
                let (group, settle) = (Rc::downgrade(self), bound.settle.clone());
                let marks = *marks;
                let digits = match bound.setting.kind {
                    Kind::Slider { digits, .. } | Kind::Marks { digits, .. } => digits,
                    _ => 0,
                };
                scale.connect_value_changed(move |scale| {
                    if group.upgrade().is_none_or(|group| group.syncing.get()) {
                        return;
                    }
                    let value = match marks {
                        Some(marks) => marks
                            .get(scale.value().round() as usize)
                            .map_or(0.0, |mark| mark.1),
                        None => scale.value(),
                    };
                    let (changed, value) = (changed.clone(), number(value, digits));
                    settle.put(move || changed(Some(value)));
                });
            }
            Widget::Picker { button, .. } => {
                let picture = matches!(bound.setting.kind, Kind::Picture { .. });
                let title = bound.setting.title;
                let bound = Rc::downgrade(bound);
                button.connect_clicked(move |button| {
                    let dialog = gtk::FileDialog::new();
                    dialog.set_title(&format!("Choose {title}"));
                    dialog.set_accept_label(Some("Choose"));
                    if picture {
                        let filter = gtk::FileFilter::new();
                        filter.set_name(Some("Pictures"));
                        filter.add_mime_type("image/*");
                        let filters = gtk::gio::ListStore::new::<gtk::FileFilter>();
                        filters.append(&filter);
                        dialog.set_filters(Some(&filters));
                        dialog.set_default_filter(Some(&filter));
                    }
                    // Where the last choice is, so that the next starts there.
                    let current = bound
                        .upgrade()
                        .and_then(|bound| match &*bound.shown.borrow() {
                            Some(Some(Scalar::Text(path))) if !path.is_empty() => {
                                Some(path.clone())
                            }
                            _ => None,
                        });
                    if let Some(path) = current {
                        dialog.set_initial_file(Some(&gtk::gio::File::for_path(path)));
                    }
                    let parent = button.root().and_downcast::<gtk::Window>();
                    let changed = changed.clone();
                    let chosen = move |result: Result<gtk::gio::File, _>| {
                        if let Some(path) = result.ok().and_then(|file| file.path()) {
                            changed(Some(Scalar::Text(path.to_string_lossy().into_owned())));
                        }
                    };
                    if picture {
                        dialog.open(parent.as_ref(), gtk::gio::Cancellable::NONE, chosen);
                    } else {
                        dialog.select_folder(parent.as_ref(), gtk::gio::Cancellable::NONE, chosen);
                    }
                });
            }
            Widget::Hue { button, .. } => {
                button.connect_rgba_notify(move |button| {
                    changed(Some(Scalar::Text(hex(&button.rgba()))));
                });
            }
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
            let subtitle = match &theirs {
                Some(line) => format!("Set in user.kdl, which wins: {line}"),
                None => setting.subtitle.to_owned(),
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

    /// One row of each kind that no page has yet, on keys of the right type,
    /// so that they are read back and written like the rest.
    const ROW_KINDS: &[Setting] = &[
        Setting {
            key: &["idle", "battery", "lock_after"],
            title: "A slider",
            subtitle: "",
            kind: Kind::Slider {
                min: 0.0,
                max: 1440.0,
                step: 1.0,
                digits: 0,
                unit: " min",
                get: |c| f64::from(c.idle.battery.lock_after),
            },
        },
        Setting {
            key: &["idle", "battery", "sleep_after"],
            title: "Marks",
            subtitle: "",
            kind: Kind::Marks {
                marks: &[("Never", 0.0), ("Soon", 5.0), ("Later", 60.0)],
                digits: 0,
                get: |c| f64::from(c.idle.battery.sleep_after),
            },
        },
        Setting {
            key: &["idle", "battery", "display_off_after"],
            title: "Scaled",
            subtitle: "",
            kind: Kind::Scaled {
                min: 0.0,
                max: 24.0,
                step: 1.0,
                digits: 0,
                factor: 60.0,
                unit: "h",
                get: |c| u64::from(c.idle.battery.display_off_after),
            },
        },
        Setting {
            key: &["capture", "directory"],
            title: "A folder",
            subtitle: "",
            kind: Kind::Folder {
                get: |c| c.capture.directory.clone(),
            },
        },
        Setting {
            key: &["wallpaper", "path"],
            title: "A picture",
            subtitle: "",
            kind: Kind::Picture {
                get: |c| c.wallpaper.path.clone(),
            },
        },
        Setting {
            key: &["wallpaper", "color"],
            title: "A color",
            subtitle: "",
            kind: Kind::ColorPicker {
                get: |c| c.wallpaper.color.clone(),
            },
        },
        Setting {
            key: &["appearance", "font"],
            title: "Computed text",
            subtitle: "",
            kind: Kind::Computed {
                choices: || vec![Choice::text("A", "The A"), Choice::text("B", "The B")],
                get: |c| Scalar::Text(c.appearance.font.clone()),
            },
        },
        Setting {
            key: &["capture", "frame_rate"],
            title: "Computed numbers",
            subtitle: "",
            kind: Kind::Computed {
                choices: || vec![Choice::number(30, "Smooth"), Choice::number(60, "Smoother")],
                get: |c| Scalar::Int(c.capture.frame_rate.into()),
            },
        },
    ];

    #[test]
    fn a_slider_with_marks_stops_at_the_nearest() {
        let marks = [("Slow", 1.0), ("Normal", 2.0), ("Fast", 4.0)];
        assert_eq!(nearest_mark(&marks, 0.0), 0);
        assert_eq!(nearest_mark(&marks, 2.0), 1);
        assert_eq!(nearest_mark(&marks, 2.9), 1);
        assert_eq!(nearest_mark(&marks, 3.1), 2);
        assert_eq!(nearest_mark(&marks, 99.0), 2);
    }

    #[test]
    fn a_slider_says_its_value_with_its_unit() {
        assert_eq!(slider_text(50.0, 0, "%"), "50%");
        assert_eq!(slider_text(0.5, 2, ""), "0.50");
        assert_eq!(slider_text(1.5, 1, " s"), "1.5 s");
    }

    #[test]
    fn a_stored_unit_is_shown_in_another() {
        assert_eq!(shown(300, 60.0), 5.0);
        assert_eq!(stored(5.0, 60.0), Scalar::Int(300));
        assert_eq!(stored(2.0, 1_000_000.0), Scalar::Int(2_000_000));
        assert_eq!(stored(1.5, 60.0), Scalar::Int(90));
    }

    #[test]
    fn a_color_is_written_as_six_hex_digits() {
        let color = gtk::gdk::RGBA::new(1.0, 0.0, 0.5, 1.0);
        assert_eq!(hex(&color), "#ff0080");
        assert_eq!(hex(&gtk::gdk::RGBA::new(0.0, 0.0, 0.0, 0.3)), "#000000");
    }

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
            .chain(pages::wallpaper::SETTINGS)
            .chain(pages::windows::settings())
            .chain(pages::keyboard::settings())
            .chain(pages::mouse::settings())
            .chain(pages::sound::settings())
            .chain(pages::lock::settings())
            .chain(pages::shortcuts::SETTINGS)
            .chain(pages::about::SETTINGS)
            .chain(pages::terminal::settings())
            .chain(ROW_KINDS);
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
                Kind::Decimal {
                    min, max, digits, ..
                }
                | Kind::Slider {
                    min, max, digits, ..
                } => {
                    vec![number(min, digits), number(max, digits)]
                }
                Kind::Marks { marks, digits, .. } => {
                    marks.iter().map(|mark| number(mark.1, digits)).collect()
                }
                Kind::Scaled {
                    min, max, factor, ..
                } => {
                    vec![stored(min, factor), stored(max, factor)]
                }
                Kind::Folder { .. } => vec![Scalar::Text("/srv/shots".into())],
                Kind::Picture { .. } => vec![Scalar::Text("/srv/a.png".into())],
                Kind::ColorPicker { .. } => vec![Scalar::Text("#102030".into())],
                Kind::Computed { choices, .. } => {
                    choices().into_iter().map(|choice| choice.value).collect()
                }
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
