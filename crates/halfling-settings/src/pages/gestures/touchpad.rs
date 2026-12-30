//! The Touchpad group: niri's own touchpad settings, which need no patches.
//! Every one can be left to niri, and a `touchpad` section in `user.kdl`
//! replaces them all.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::glib;
use halfling_config::Config;
use halfling_config::edit::{self, Edit, Scalar};
use halfling_config::niri::Touchpad;
use halfling_niri::gestures::user_touchpad;

use crate::store::Store;

/// A slider writes once, this long after it stops.
const SETTLE: Duration = Duration::from_millis(300);

/// A value in the file and what the list calls it.
type Choices = &'static [(&'static str, &'static str)];

const SWITCH: Choices = &[
    ("default", "niri's Default"),
    ("true", "On"),
    ("false", "Off"),
];

const CHOICES: &[(&str, &str, &str, Choices)] = &[
    ("tap", "Tap to Click", "", SWITCH),
    (
        "natural_scroll",
        "Natural Scrolling",
        "Content follows the fingers",
        SWITCH,
    ),
    (
        "click_method",
        "Click Method",
        "",
        &[
            ("default", "niri's Default"),
            ("button-areas", "Bottom Corners"),
            ("clickfinger", "Number of Fingers"),
        ],
    ),
    ("dwt", "Off While Typing", "", SWITCH),
    ("dwtp", "Off While Using the Pointing Stick", "", SWITCH),
    ("drag", "Tap and Drag", "", SWITCH),
    (
        "drag_lock",
        "Drag Lock",
        "A drag survives lifting the finger briefly",
        SWITCH,
    ),
    (
        "accel_profile",
        "Acceleration",
        "",
        &[
            ("default", "niri's Default"),
            ("adaptive", "Adaptive"),
            ("flat", "Flat"),
        ],
    ),
    (
        "scroll_method",
        "Scroll Method",
        "",
        &[
            ("default", "niri's Default"),
            ("two-finger", "Two Fingers"),
            ("edge", "Edge"),
            ("no-scroll", "No Scrolling"),
        ],
    ),
    (
        "tap_button_map",
        "Two and Three Finger Tap",
        "",
        &[
            ("default", "niri's Default"),
            ("left-right-middle", "Right, Middle"),
            ("left-middle-right", "Middle, Right"),
        ],
    ),
    ("left_handed", "Left Handed", "Swaps the buttons", SWITCH),
    (
        "disabled_on_external_mouse",
        "Off With a Mouse Plugged In",
        "",
        SWITCH,
    ),
    (
        "middle_emulation",
        "Both Buttons for Middle Click",
        "",
        SWITCH,
    ),
];

/// Key, title, range, and where an unset slider rests.
const SCALES: &[(&str, &str, f64, f64, f64)] = &[
    ("accel_speed", "Pointer Speed", -1.0, 1.0, 0.0),
    ("scroll_factor", "Scroll Speed", 0.1, 3.0, 1.0),
];

/// The value of `key` as a choice list spells it, or as a number.
fn current(touchpad: &Touchpad, key: &str) -> Option<String> {
    let table = toml::Value::try_from(touchpad).ok()?;
    match table.get(key)? {
        toml::Value::String(text) => Some(text.clone()),
        value => Some(value.to_string()),
    }
}

fn scalar(choice: &str) -> Scalar {
    match choice {
        "true" => Scalar::Bool(true),
        "false" => Scalar::Bool(false),
        text => Scalar::Text(text.into()),
    }
}

struct Scale {
    scale: gtk::Scale,
    reset: gtk::Button,
    state: gtk::Label,
    /// The value is still changing, and is written once it stops.
    waiting: Rc<RefCell<Option<glib::SourceId>>>,
}

pub struct Group {
    pub widget: adw::PreferencesGroup,
    store: Rc<Store>,
    written: Rc<dyn Fn()>,
    combos: Vec<adw::ComboRow>,
    scales: Vec<Scale>,
    overridden: adw::ActionRow,
    syncing: Cell<bool>,
}

impl Group {
    pub fn new(store: &Rc<Store>, written: Rc<dyn Fn()>) -> Rc<Self> {
        let widget = adw::PreferencesGroup::new();
        widget.set_title("Touchpad");

        let overridden = adw::ActionRow::new();
        overridden.set_use_markup(false);
        overridden.set_title("Set in user.kdl");
        overridden.add_css_class("property");
        widget.add(&overridden);

        let scales: Vec<_> = SCALES
            .iter()
            .map(|&(_, title, min, max, rest)| {
                let line = gtk::Box::new(gtk::Orientation::Vertical, 4);
                line.set_margin_top(8);
                line.set_margin_bottom(8);
                line.set_margin_start(12);
                line.set_margin_end(12);
                let head = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                let name = gtk::Label::new(Some(title));
                name.set_xalign(0.0);
                name.set_hexpand(true);
                name.set_wrap(true);
                let state = gtk::Label::new(None);
                state.add_css_class("dim-label");
                let reset = gtk::Button::with_label("niri's Default");
                reset.add_css_class("flat");
                reset.set_height_request(36);
                reset.update_property(&[gtk::accessible::Property::Label(&format!(
                    "Use niri's default for {title}"
                ))]);
                head.append(&name);
                head.append(&state);
                head.append(&reset);
                let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, min, max, 0.05);
                crate::bind::let_scroll_past(&scale);
                scale.set_draw_value(false);
                scale.add_mark(rest, gtk::PositionType::Bottom, None);
                scale.set_height_request(44);
                scale.update_property(&[gtk::accessible::Property::Label(title)]);
                line.append(&head);
                line.append(&scale);
                let row = adw::PreferencesRow::new();
                row.set_title(title);
                row.set_activatable(false);
                row.set_child(Some(&line));
                widget.add(&row);
                Scale {
                    scale,
                    reset,
                    state,
                    waiting: Rc::default(),
                }
            })
            .collect();

        let combos: Vec<_> = CHOICES
            .iter()
            .map(|&(_, title, subtitle, choices)| {
                let row = adw::ComboRow::new();
                row.set_title(title);
                row.set_subtitle(subtitle);
                let labels: Vec<&str> = choices.iter().map(|(_, label)| *label).collect();
                row.set_model(Some(&gtk::StringList::new(&labels)));
                widget.add(&row);
                row
            })
            .collect();

        let group = Rc::new(Self {
            widget,
            store: store.clone(),
            written,
            combos,
            scales,
            overridden,
            syncing: Cell::default(),
        });
        group.refresh();
        group.connect();
        group
    }

    fn connect(self: &Rc<Self>) {
        for (row, &(key, _, _, choices)) in self.combos.iter().zip(CHOICES) {
            let weak = Rc::downgrade(self);
            row.connect_selected_notify(move |row| {
                if let Some(group) = weak.upgrade()
                    && !group.syncing.get()
                    && let Some((value, _)) = choices.get(row.selected() as usize)
                {
                    group.write(key, Some(scalar(value)));
                }
            });
        }
        for (part, &(key, ..)) in self.scales.iter().zip(SCALES) {
            let weak = Rc::downgrade(self);
            let waiting = part.waiting.clone();
            part.scale.connect_value_changed(move |scale| {
                let Some(group) = weak.upgrade() else { return };
                if group.syncing.get() {
                    return;
                }
                if let Some(source) = waiting.borrow_mut().take() {
                    source.remove();
                }
                let value = (scale.value() * 100.0).round() / 100.0;
                let (weak, waited) = (weak.clone(), waiting.clone());
                let source = glib::timeout_add_local_once(SETTLE, move || {
                    waited.borrow_mut().take();
                    if let Some(group) = weak.upgrade() {
                        group.write(key, Some(Scalar::Float(value)));
                    }
                });
                waiting.replace(Some(source));
            });
            let weak = Rc::downgrade(self);
            let waiting = part.waiting.clone();
            part.reset.connect_clicked(move |_| {
                if let Some(group) = weak.upgrade() {
                    if let Some(source) = waiting.borrow_mut().take() {
                        source.remove();
                    }
                    group.write(key, None);
                }
            });
        }
    }

    fn write(&self, key: &str, value: Option<Scalar>) {
        let path = ["niri", "input", "touchpad", key];
        let change = match value {
            Some(value) => Edit::set(path, value),
            None => Edit::unset(path),
        };
        match edit::apply(self.store.paths(), &[change]) {
            Ok(_) => {
                self.widget.set_description(None);
                self.store.refresh();
                (self.written)();
            }
            Err(error) => self
                .widget
                .set_description(Some(&glib::markup_escape_text(&error.to_string()))),
        }
        self.refresh();
    }

    pub fn refresh(&self) {
        let config: Config = self.store.loaded().config.clone();
        let touchpad = &config.niri.input.touchpad;
        let user = self.store.paths().niri.as_deref().and_then(user_touchpad);
        self.syncing.set(true);
        for (row, &(key, _, _, choices)) in self.combos.iter().zip(CHOICES) {
            let value = current(touchpad, key);
            let at = choices
                .iter()
                .position(|(known, _)| Some(*known) == value.as_deref());
            row.set_selected(at.unwrap_or(0) as u32);
            row.set_sensitive(user.is_none());
        }
        for (part, &(key, _, _, _, rest)) in self.scales.iter().zip(SCALES) {
            let value = current(touchpad, key).and_then(|text| text.parse::<f64>().ok());
            // Not while it is being dragged.
            if part.waiting.borrow().is_none() {
                part.scale.set_value(value.unwrap_or(rest));
            }
            part.state.set_label(&match value {
                Some(value) => format!("{value:.2}"),
                None => "niri's default".into(),
            });
            part.reset.set_visible(value.is_some() && user.is_none());
            part.scale.set_sensitive(user.is_none());
        }
        self.syncing.set(false);
        self.overridden.set_visible(user.is_some());
        if let Some(lines) = user {
            let lines = if lines.is_empty() {
                "An empty section".to_owned()
            } else {
                lines.join("\n")
            };
            self.overridden.set_subtitle(&format!(
                "Its touchpad section replaces everything below.\n{lines}"
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_choice_is_one_the_config_takes() {
        for &(key, _, _, choices) in CHOICES {
            for &(value, _) in choices {
                let value = match scalar(value) {
                    Scalar::Bool(on) => toml::Value::Boolean(on),
                    Scalar::Text(text) => toml::Value::String(text),
                    other => panic!("{other:?}"),
                };
                let mut table = toml::Table::new();
                table.insert(key.into(), value.clone());
                let touchpad: Touchpad = toml::Value::Table(table)
                    .try_into()
                    .unwrap_or_else(|error| panic!("{key} = {value}: {error}"));
                let back = current(&touchpad, key).unwrap();
                assert_eq!(
                    scalar(&back),
                    scalar(
                        &value
                            .as_str()
                            .map_or_else(|| value.to_string(), str::to_owned)
                    )
                );
            }
        }
    }

    #[test]
    fn the_sliders_stay_within_what_the_config_takes() {
        for &(key, _, min, max, rest) in SCALES {
            for value in [min, max, rest] {
                let mut table = toml::Table::new();
                table.insert(key.into(), value.into());
                let touchpad: Result<Touchpad, _> = toml::Value::Table(table).try_into();
                assert!(touchpad.is_ok(), "{key} = {value}");
            }
        }
    }
}
