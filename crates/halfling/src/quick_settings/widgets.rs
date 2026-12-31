//! The panel's own widgets: switches in GNOME's pill shape and slider rows.

use std::cell::Cell;
use std::rc::Rc;

use gtk::accessible::Property;
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;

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

/// An icon, a name and the state: a toggle, a button, or (where there is
/// nothing to switch) only a display.
pub struct PillButton {
    pub widget: gtk::Widget,
    icon: gtk::Image,
    title: gtk::Label,
    subtitle: gtk::Label,
}

impl PillButton {
    fn new(widget: impl IsA<gtk::Widget>, set_child: impl FnOnce(&gtk::Box)) -> Self {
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
        set_child(&content);
        widget.add_css_class("qs-pill");
        Self {
            widget: widget.upcast(),
            icon,
            title,
            subtitle,
        }
    }

    pub fn toggle() -> Self {
        let button = gtk::ToggleButton::new();
        Self::new(button.clone(), |child| button.set_child(Some(child)))
    }

    pub fn button() -> Self {
        let button = gtk::Button::new();
        Self::new(button.clone(), |child| button.set_child(Some(child)))
    }

    pub fn fixed() -> Self {
        let frame = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        frame.add_css_class("qs-fixed");
        Self::new(frame.clone(), |child| {
            child.set_hexpand(true);
            frame.append(child);
        })
    }

    pub fn show(&self, pill: &Pill) {
        self.icon.set_icon_name(Some(&pill.icon));
        self.title.set_label(pill.title);
        self.subtitle.set_label(&pill.subtitle);
        if let Some(toggle) = self.widget.downcast_ref::<gtk::ToggleButton>() {
            // Always, as a click that came to nothing has flipped it.
            toggle.set_active(pill.on);
        }
        // libadwaita's accent, for whatever is on.
        if pill.on && self.widget.is::<gtk::Button>() {
            self.widget.add_css_class("suggested-action");
        } else {
            self.widget.remove_css_class("suggested-action");
        }
        if self.widget.is::<gtk::Button>() {
            self.widget.update_property(&[
                Property::Label(pill.title),
                Property::Description(&pill.subtitle),
            ]);
        }
    }

    /// Sends what the switch was turned to.
    pub fn on_toggle(&self, shell: &relm4::Sender<Msg>, message: fn(bool) -> PanelMsg) {
        if let Some(toggle) = self.widget.downcast_ref::<gtk::ToggleButton>() {
            let shell = shell.clone();
            toggle.connect_clicked(move |toggle| send(&shell, message(toggle.is_active())));
        }
    }

    pub fn on_click(&self, shell: &relm4::Sender<Msg>, message: PanelMsg) {
        // A toggle is a button too.
        if let Some(button) = self.widget.downcast_ref::<gtk::Button>() {
            let shell = shell.clone();
            button.connect_clicked(move |_| send(&shell, message));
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
