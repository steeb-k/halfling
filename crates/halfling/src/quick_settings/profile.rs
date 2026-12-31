//! Whose session it is: the picture and name at the top of the panel, with the
//! battery under them, or the computer's name where there is none.

use std::cell::RefCell;
use std::path::PathBuf;
use std::time::SystemTime;

use gtk::accessible::Property;
use gtk::glib;
use gtk::prelude::*;
use halfling_lockinfo::user;
use relm4::adw;

use super::TARGET;
use crate::bar::status::Indicator;

pub struct Profile {
    pub widget: gtk::Box,
    avatar: adw::Avatar,
    icon: gtk::Image,
    under: gtk::Label,
    /// Where a picture may be, and when each was last changed.
    pictures: Vec<PathBuf>,
    seen: RefCell<Option<Vec<Option<SystemTime>>>>,
}

fn host() -> String {
    glib::host_name()
        .split('.')
        .next()
        .unwrap_or_default()
        .into()
}

impl Profile {
    pub fn new() -> Self {
        let user = user::current();
        let name = user.as_ref().map(|user| user.name.as_str());
        let name = name.unwrap_or_default();
        let avatar = adw::Avatar::new(TARGET, Some(name), true);
        // The name is beside it.
        avatar.set_accessible_role(gtk::AccessibleRole::Presentation);
        let line = |text: &str, class: &str| {
            let label = gtk::Label::new(Some(text));
            label.add_css_class(class);
            label.set_xalign(0.0);
            label.set_ellipsize(gtk::pango::EllipsizeMode::End);
            label
        };
        let title = line(name, "heading");
        let under = line(&host(), "caption");
        under.set_hexpand(true);
        let icon = gtk::Image::new();
        icon.set_visible(false);
        icon.set_accessible_role(gtk::AccessibleRole::Presentation);
        let second = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        second.add_css_class("dim-label");
        second.append(&icon);
        second.append(&under);
        let words = gtk::Box::new(gtk::Orientation::Vertical, 2);
        words.set_valign(gtk::Align::Center);
        words.append(&title);
        words.append(&second);
        let widget = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        widget.set_hexpand(true);
        widget.append(&avatar);
        widget.append(&words);
        let profile = Self {
            widget,
            avatar,
            icon,
            under,
            pictures: user
                .map(|user| halfling_screen::user_pictures(&user.name, &user.home))
                .unwrap_or_default(),
            seen: RefCell::default(),
        };
        profile.refresh();
        profile
    }

    /// Takes up a picture that was changed.
    pub fn refresh(&self) {
        let changed = |path: &PathBuf| std::fs::metadata(path).and_then(|m| m.modified()).ok();
        let now = Some(self.pictures.iter().map(changed).collect());
        if *self.seen.borrow() != now {
            self.seen.replace(now);
            let picture = halfling_screen::picture(&self.pictures);
            self.avatar.set_custom_image(picture.as_ref());
        }
    }

    pub fn show_battery(&self, battery: Option<&Indicator>) {
        self.icon.set_visible(battery.is_some());
        match battery {
            Some(battery) => {
                self.icon.set_icon_name(Some(&battery.icon));
                // The icon says that it is the battery, except to those who
                // are read the text.
                let text = &battery.text;
                let short = text.strip_prefix("Battery ").unwrap_or(text);
                self.under.set_label(short);
                self.under.set_tooltip_text(Some(text));
                self.under.update_property(&[Property::Label(text)]);
            }
            None => {
                let host = host();
                self.under.set_label(&host);
                self.under.set_tooltip_text(None);
                self.under.update_property(&[Property::Label(&host)]);
            }
        }
    }
}
