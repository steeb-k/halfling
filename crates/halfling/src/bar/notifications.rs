//! A bell that shows unread notifications and Do Not Disturb, and opens the
//! panel they are listed in. It is part of the clock where there is one.

use gtk::accessible::Property;
use gtk::prelude::*;

use super::{BarModule, Context, Topic, Update};
use crate::app::Msg;

/// What the button and the Do Not Disturb switch need to know.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Indicator {
    pub unread: usize,
    pub do_not_disturb: bool,
    /// halfling is the notification server.
    pub available: bool,
}

fn icon(indicator: &Indicator) -> &'static str {
    if indicator.do_not_disturb {
        "notifications-disabled-symbolic"
    } else {
        "preferences-system-notifications-symbolic"
    }
}

/// The same in words, for the tooltip and screen readers.
fn describe(indicator: &Indicator) -> String {
    if !indicator.available {
        return "Another notification server is running".into();
    }
    let unread = match indicator.unread {
        0 => "No unread notifications".into(),
        1 => "1 unread notification".into(),
        n => format!("{n} unread notifications"),
    };
    if indicator.do_not_disturb {
        format!("{unread}. Do Not Disturb is on")
    } else {
        unread
    }
}

/// The icon, with a dot while something is unread.
struct Bell {
    root: gtk::Overlay,
    image: gtk::Image,
    dot: gtk::Box,
}

impl Bell {
    fn new() -> Self {
        let image = gtk::Image::new();
        let dot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        dot.add_css_class("unread-dot");
        dot.set_halign(gtk::Align::End);
        dot.set_valign(gtk::Align::Start);
        dot.set_can_target(false);
        dot.set_visible(false);
        let root = gtk::Overlay::new();
        root.set_halign(gtk::Align::Center);
        root.set_valign(gtk::Align::Center);
        root.set_child(Some(&image));
        root.add_overlay(&dot);
        Self { root, image, dot }
    }
}

/// The button that opens the panel with the list, and the bell on it.
pub struct BellButton {
    pub button: gtk::Button,
    bell: Bell,
}

impl BellButton {
    /// With `before` in front of the bell, if anything.
    pub fn new(context: &Context, before: Option<&gtk::Label>) -> Self {
        let bell = Bell::new();
        let content = gtk::Box::new(context.orientation(), 8);
        if let Some(before) = before {
            content.append(before);
        }
        content.append(&bell.root);
        let button = gtk::Button::new();
        button.set_child(Some(&content));
        button.add_css_class("flat");
        button.add_css_class("status");
        button.set_halign(gtk::Align::Center);
        button.set_valign(gtk::Align::Center);
        // As for the status button: the press is told apart from the click.
        let press = gtk::GestureClick::new();
        press.set_propagation_phase(gtk::PropagationPhase::Capture);
        let shell = context.shell.clone();
        press.connect_pressed(move |_, _, _, _| {
            let _ = shell.send(Msg::NotificationsPressed);
        });
        button.add_controller(press);
        let shell = context.shell.clone();
        button.connect_clicked(move |_| {
            let _ = shell.send(Msg::NotificationsClicked);
        });
        let this = Self { button, bell };
        this.show(&Indicator::default());
        this
    }

    pub fn show(&self, indicator: &Indicator) {
        self.bell.image.set_icon_name(Some(icon(indicator)));
        self.bell.dot.set_visible(indicator.unread > 0);
        let words = describe(indicator);
        self.button.set_tooltip_text(Some(&words));
        self.button
            .update_property(&[Property::Description(&words)]);
    }
}

/// The bell alone, for a bar without a clock.
pub struct Notifications(BellButton);

impl Notifications {
    pub fn new(context: &Context) -> Self {
        let bell = BellButton::new(context, None);
        bell.button
            .update_property(&[Property::Label("Notifications")]);
        Self(bell)
    }
}

impl BarModule for Notifications {
    fn widget(&self) -> gtk::Widget {
        self.0.button.clone().upcast()
    }

    fn topics(&self) -> &'static [Topic] {
        &[Topic::Notifications]
    }

    fn update(&mut self, update: &Update) {
        if let Update::Notifications(indicator) = update {
            self.0.show(indicator);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_button_says_what_it_shows() {
        let mut indicator = Indicator {
            unread: 2,
            do_not_disturb: false,
            available: true,
        };
        assert_eq!(describe(&indicator), "2 unread notifications");
        indicator.do_not_disturb = true;
        assert_eq!(icon(&indicator), "notifications-disabled-symbolic");
        assert!(describe(&indicator).ends_with("Do Not Disturb is on"));
        indicator.available = false;
        assert!(describe(&indicator).starts_with("Another"));
    }
}
