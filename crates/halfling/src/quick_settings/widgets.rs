//! The panel's own widgets: tiles that switch things or open lists, and slider
//! rows.

use std::cell::Cell;
use std::rc::Rc;

use gtk::accessible::{Property, State};
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;

use super::lists::List;
use super::model::Pill;
use super::{PanelMsg, TARGET, send};
use crate::app::Msg;

pub fn icon_button(icon: &str, name: &str) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon);
    button.add_css_class("circular");
    button.set_size_request(TARGET, TARGET);
    button.set_tooltip_text(Some(name));
    button.update_property(&[Property::Label(name)]);
    button
}

/// An inset icon that is lit while the thing is on, then a name and the state.
/// Where there is a list to open, the icon is the switch and the rest of the
/// tile opens the list; else the whole tile is one button.
pub struct Tile {
    pub widget: gtk::Widget,
    /// What switches it.
    main: gtk::Button,
    /// What opens the list, and the arrow drawn on it.
    opener: Option<(gtk::Button, gtk::Image)>,
    icon: gtk::Image,
    /// What is lit: the icon, or the button it is on.
    plate: gtk::Widget,
    title: gtk::Label,
    subtitle: gtk::Label,
}

/// The name over the state, and the box they are in.
fn words() -> (gtk::Box, gtk::Label, gtk::Label) {
    let line = || {
        let label = gtk::Label::new(None);
        label.set_xalign(0.0);
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        label.set_max_width_chars(11);
        label
    };
    let (title, subtitle) = (line(), line());
    subtitle.add_css_class("caption");
    subtitle.add_css_class("dim-label");
    let words = gtk::Box::new(gtk::Orientation::Vertical, 0);
    words.set_valign(gtk::Align::Center);
    words.set_hexpand(true);
    words.append(&title);
    words.append(&subtitle);
    (words, title, subtitle)
}

impl Tile {
    fn whole(main: gtk::Button) -> Self {
        let icon = gtk::Image::new();
        icon.set_size_request(TARGET, TARGET);
        icon.add_css_class("qs-plate");
        let (words, title, subtitle) = words();
        let content = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        content.append(&icon);
        content.append(&words);
        main.set_child(Some(&content));
        main.add_css_class("qs-tile");
        Self {
            widget: main.clone().upcast(),
            main,
            opener: None,
            plate: icon.clone().upcast(),
            icon,
            title,
            subtitle,
        }
    }

    pub fn toggle() -> Self {
        Self::whole(gtk::ToggleButton::new().upcast())
    }

    pub fn button() -> Self {
        Self::whole(gtk::Button::new())
    }

    /// A button that only opens a list.
    pub fn opener() -> Self {
        let mut tile = Self::button();
        let arrow = gtk::Image::new();
        if let Some(content) = tile.main.child().and_downcast::<gtk::Box>() {
            // In line with those of the split tiles.
            arrow.set_margin_end(4);
            content.append(&arrow);
        }
        tile.opener = Some((tile.main.clone(), arrow));
        tile.show_open(false);
        tile
    }

    /// The icon as a switch, beside a button for `list`.
    pub fn split(list: List) -> Self {
        let icon = gtk::Image::new();
        let switch = gtk::ToggleButton::new();
        switch.set_child(Some(&icon));
        switch.set_size_request(TARGET, TARGET);
        switch.set_valign(gtk::Align::Center);
        switch.add_css_class("qs-plate");
        let (words, title, subtitle) = words();
        let arrow = gtk::Image::new();
        let content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        content.append(&words);
        content.append(&arrow);
        let body = gtk::Button::new();
        body.set_child(Some(&content));
        body.set_height_request(TARGET);
        body.set_hexpand(true);
        body.add_css_class("flat");
        body.add_css_class("qs-body");
        body.update_property(&[Property::Label(list.title())]);
        let both = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        both.add_css_class("qs-tile");
        both.append(&switch);
        both.append(&body);
        let tile = Self {
            widget: both.upcast(),
            main: switch.clone().upcast(),
            opener: Some((body, arrow)),
            icon,
            plate: switch.upcast(),
            title,
            subtitle,
        };
        tile.show_open(false);
        tile
    }

    pub fn show(&self, pill: &Pill) {
        self.icon.set_icon_name(Some(&pill.icon));
        self.title.set_label(pill.title);
        self.subtitle.set_label(&pill.subtitle);
        if let Some(toggle) = self.main.downcast_ref::<gtk::ToggleButton>() {
            // Always, as a click that came to nothing has flipped it.
            toggle.set_active(pill.on);
        }
        if pill.on {
            self.plate.add_css_class("on");
        } else {
            self.plate.remove_css_class("on");
        }
        self.main.update_property(&[
            Property::Label(pill.title),
            Property::Description(&pill.subtitle),
        ]);
    }

    /// Whether its list is open.
    pub fn show_open(&self, open: bool) {
        if let Some((button, image)) = &self.opener {
            image.set_icon_name(Some(if open {
                "pan-up-symbolic"
            } else {
                "pan-down-symbolic"
            }));
            button.update_state(&[State::Expanded(Some(open))]);
        }
    }

    /// Sends what the switch was turned to.
    pub fn on_toggle(&self, shell: &relm4::Sender<Msg>, message: fn(bool) -> PanelMsg) {
        if let Some(toggle) = self.main.downcast_ref::<gtk::ToggleButton>() {
            let shell = shell.clone();
            toggle.connect_clicked(move |toggle| send(&shell, message(toggle.is_active())));
        }
    }

    pub fn on_click(&self, shell: &relm4::Sender<Msg>, message: PanelMsg) {
        let shell = shell.clone();
        self.main
            .connect_clicked(move |_| send(&shell, message.clone()));
    }

    pub fn on_open(&self, shell: &relm4::Sender<Msg>, list: List) {
        if let Some((button, _)) = &self.opener {
            let shell = shell.clone();
            button.connect_clicked(move |_| send(&shell, PanelMsg::List(list)));
        }
    }
}

/// An icon or button followed by a slider. The scale is in percent.
pub struct SliderRow {
    pub row: gtk::Box,
    scale: gtk::Scale,
    /// A pointer or finger is on the slider.
    held: Rc<Cell<bool>>,
}

impl SliderRow {
    pub fn new(
        leading: &impl IsA<gtk::Widget>,
        name: &str,
        shell: &relm4::Sender<Msg>,
        message: fn(f64) -> PanelMsg,
    ) -> Self {
        let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 100.0, 5.0);
        scale.set_draw_value(false);
        scale.set_hexpand(true);
        scale.set_height_request(TARGET);
        scale.update_property(&[Property::Label(name)]);

        // Only what the user does, never what `set` does.
        let to_shell = shell.clone();
        scale.connect_change_value(move |scale, _, value| {
            let adjustment = scale.adjustment();
            let value = value.clamp(adjustment.lower(), adjustment.upper());
            send(&to_shell, message(value.round()));
            glib::Propagation::Proceed
        });

        // Watched as raw events: the scale's own gesture claims the sequence,
        // and a click gesture beside it would not see the release.
        let held = Rc::new(Cell::new(false));
        let events = gtk::EventControllerLegacy::new();
        events.set_propagation_phase(gtk::PropagationPhase::Capture);
        let holding = held.clone();
        let to_shell = shell.clone();
        events.connect_event(move |_, event| {
            use gdk::EventType as Type;
            match event.event_type() {
                Type::ButtonPress | Type::TouchBegin => holding.set(true),
                Type::ButtonRelease | Type::TouchEnd | Type::TouchCancel | Type::GrabBroken
                    if holding.replace(false) =>
                {
                    send(&to_shell, PanelMsg::Sync);
                }
                _ => {}
            }
            glib::Propagation::Proceed
        });
        scale.add_controller(events);

        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row.append(leading);
        row.append(&scale);
        Self { row, scale, held }
    }

    /// Shows a state, unless the slider is being held.
    pub fn set(&self, lower: f64, upper: f64, value: f64) {
        if self.held.get() {
            return;
        }
        self.scale.set_range(lower, upper);
        self.scale.set_value(value);
    }

    /// Colors the slider red, for a value that is a warning.
    pub fn set_loud(&self, loud: bool) {
        if loud {
            self.scale.add_css_class("loud");
        } else {
            self.scale.remove_css_class("loud");
        }
    }

    /// Shows a state even under the finger: for what goes in steps, and has
    /// each of them as soon as it is asked for.
    pub fn snap(&self, lower: f64, upper: f64, value: f64) {
        self.scale.set_range(lower, upper);
        self.scale.set_value(value);
    }

    /// Forgets a hold whose release will not be seen.
    pub fn reset(&self) {
        self.held.set(false);
    }
}
