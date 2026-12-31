//! The panel's own widgets: switches in GNOME's pill shape and slider rows.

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

/// An icon, a name and the state, in a toggle or a button. Beside it, or in it
/// where there is nothing to toggle, there may be an arrow that opens a list.
pub struct PillButton {
    pub widget: gtk::Widget,
    main: gtk::Button,
    /// What opens the list, and the arrow drawn on it.
    opener: Option<(gtk::Button, gtk::Image)>,
    icon: gtk::Image,
    title: gtk::Label,
    subtitle: gtk::Label,
}

impl PillButton {
    fn new(main: gtk::Button) -> Self {
        let icon = gtk::Image::new();
        let line = |class: Option<&str>| {
            let label = gtk::Label::new(None);
            label.set_xalign(0.0);
            label.set_ellipsize(gtk::pango::EllipsizeMode::End);
            label.set_max_width_chars(11);
            if let Some(class) = class {
                label.add_css_class(class);
            }
            label
        };
        let title = line(None);
        let subtitle = line(Some("caption"));
        let words = gtk::Box::new(gtk::Orientation::Vertical, 0);
        words.set_valign(gtk::Align::Center);
        words.set_hexpand(true);
        words.append(&title);
        words.append(&subtitle);
        let content = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        content.append(&icon);
        content.append(&words);
        main.set_child(Some(&content));
        main.add_css_class("qs-pill");
        Self {
            widget: main.clone().upcast(),
            main,
            opener: None,
            icon,
            title,
            subtitle,
        }
    }

    pub fn toggle() -> Self {
        Self::new(gtk::ToggleButton::new().upcast())
    }

    pub fn button() -> Self {
        Self::new(gtk::Button::new())
    }

    /// A toggle with a button of its own for `list`.
    pub fn split(list: List) -> Self {
        let mut pill = Self::toggle();
        let image = gtk::Image::new();
        let arrow = gtk::Button::new();
        arrow.set_child(Some(&image));
        arrow.set_size_request(TARGET, TARGET);
        arrow.set_tooltip_text(Some(list.title()));
        arrow.update_property(&[Property::Label(list.title())]);
        arrow.add_css_class("qs-arrow");
        pill.main.add_css_class("qs-split");
        pill.main.set_hexpand(true);
        let both = gtk::Box::new(gtk::Orientation::Horizontal, 1);
        both.append(&pill.main);
        both.append(&arrow);
        pill.widget = both.upcast();
        pill.opener = Some((arrow, image));
        pill.show_open(false);
        pill
    }

    /// A button that only opens a list.
    pub fn opener() -> Self {
        let mut pill = Self::button();
        let image = gtk::Image::new();
        if let Some(content) = pill.main.child().and_downcast::<gtk::Box>() {
            content.append(&image);
        }
        pill.opener = Some((pill.main.clone(), image));
        pill.show_open(false);
        pill
    }

    pub fn show(&self, pill: &Pill) {
        self.icon.set_icon_name(Some(&pill.icon));
        self.title.set_label(pill.title);
        self.subtitle.set_label(&pill.subtitle);
        if let Some(toggle) = self.main.downcast_ref::<gtk::ToggleButton>() {
            // Always, as a click that came to nothing has flipped it.
            toggle.set_active(pill.on);
        }
        // libadwaita's accent, for whatever is on.
        let arrow = self.opener.as_ref().map(|(button, _)| button);
        for button in std::iter::once(&self.main).chain(arrow) {
            if pill.on {
                button.add_css_class("suggested-action");
            } else {
                button.remove_css_class("suggested-action");
            }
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

    /// Forgets a hold whose release will not be seen.
    pub fn reset(&self) {
        self.held.set(false);
    }
}
