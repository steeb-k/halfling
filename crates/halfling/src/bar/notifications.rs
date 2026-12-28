//! A bell that shows unread notifications and Do Not Disturb, and opens the
//! list.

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

pub struct Notifications {
    button: gtk::Button,
    image: gtk::Image,
    /// Shown while something is unread.
    dot: gtk::Box,
}

impl Notifications {
    pub fn new(context: &Context) -> Self {
        let image = gtk::Image::new();
        let dot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        dot.add_css_class("unread-dot");
        dot.set_halign(gtk::Align::End);
        dot.set_valign(gtk::Align::Start);
        dot.set_can_target(false);
        dot.set_visible(false);
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&image));
        overlay.add_overlay(&dot);

        let button = gtk::Button::new();
        button.set_child(Some(&overlay));
        button.add_css_class("flat");
        button.add_css_class("status");
        button.set_halign(gtk::Align::Center);
        button.set_valign(gtk::Align::Center);
        button.update_property(&[Property::Label("Notifications")]);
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

        let module = Self { button, image, dot };
        module.show(&Indicator::default());
        module
    }

    fn show(&self, indicator: &Indicator) {
        self.image.set_icon_name(Some(icon(indicator)));
        self.dot.set_visible(indicator.unread > 0);
        let words = describe(indicator);
        self.button.set_tooltip_text(Some(&words));
        self.button
            .update_property(&[Property::Description(&words)]);
    }
}

impl BarModule for Notifications {
    fn widget(&self) -> gtk::Widget {
        self.button.clone().upcast()
    }

    fn topics(&self) -> &'static [Topic] {
        &[Topic::Notifications]
    }

    fn update(&mut self, update: &Update) {
        if let Update::Notifications(indicator) = update {
            self.show(indicator);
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
