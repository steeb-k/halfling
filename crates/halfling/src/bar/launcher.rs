//! A button that opens the launcher. Not in the default layout.

use gtk::accessible::Property;
use gtk::prelude::*;

use super::{BarModule, Context};
use crate::app::Msg;

pub struct Launcher {
    button: gtk::Button,
}

impl Launcher {
    pub fn new(context: &Context) -> Self {
        let button = gtk::Button::from_icon_name("view-app-grid-symbolic");
        button.add_css_class("flat");
        button.add_css_class("status");
        button.set_halign(gtk::Align::Center);
        button.set_valign(gtk::Align::Center);
        button.set_tooltip_text(Some("Applications"));
        button.update_property(&[Property::Label("Applications")]);
        // Only opens: the open launcher covers the bar, and closes on a click.
        let shell = context.shell.clone();
        button.connect_clicked(move |_| {
            let _ = shell.send(Msg::LauncherClicked);
        });
        Self { button }
    }
}

impl BarModule for Launcher {
    fn widget(&self) -> gtk::Widget {
        self.button.clone().upcast()
    }
}
