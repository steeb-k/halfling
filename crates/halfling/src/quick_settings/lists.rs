//! What opens under a switch: the networks in range, the paired devices or the
//! power modes, to pick one of. One is open at a time, in the row under the
//! switch it belongs to.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gtk::accessible::Property;
use gtk::prelude::*;
use halfling_ipc::SettingsPage;

use super::choices::{Choices, Item, settle};
use super::{PanelMsg, TARGET, send};
use crate::app::Msg;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum List {
    Networks,
    Devices,
    PowerModes,
}

impl List {
    pub const ALL: [Self; 3] = [Self::Networks, Self::Devices, Self::PowerModes];

    pub fn title(self) -> &'static str {
        match self {
            Self::Networks => "Wi-Fi networks",
            Self::Devices => "Bluetooth devices",
            Self::PowerModes => "Power mode",
        }
    }

    fn settings(self) -> (SettingsPage, &'static str) {
        match self {
            Self::Networks => (SettingsPage::Network, "Network settings"),
            Self::Devices => (SettingsPage::Bluetooth, "Bluetooth settings"),
            Self::PowerModes => (SettingsPage::Power, "Power settings"),
        }
    }
}

struct Row {
    button: gtk::Button,
    icon: gtk::Image,
    title: gtk::Label,
    subtitle: gtk::Label,
    check: gtk::Image,
}

impl Row {
    fn new() -> Self {
        let icon = gtk::Image::new();
        let line = || {
            let label = gtk::Label::new(None);
            label.set_xalign(0.0);
            label.set_ellipsize(gtk::pango::EllipsizeMode::End);
            // Takes the width there is and asks for none.
            label.set_max_width_chars(20);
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
        let check = gtk::Image::from_icon_name("object-select-symbolic");
        let content = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        content.append(&icon);
        content.append(&words);
        content.append(&check);
        let button = gtk::Button::new();
        button.add_css_class("flat");
        button.add_css_class("qs-row");
        button.set_height_request(TARGET);
        button.set_child(Some(&content));
        Self {
            button,
            icon,
            title,
            subtitle,
            check,
        }
    }

    fn show(&self, item: &Item) {
        self.icon.set_icon_name(Some(item.icon));
        self.title.set_label(&item.title);
        self.subtitle.set_label(&item.subtitle);
        self.subtitle.set_visible(!item.subtitle.is_empty());
        self.check.set_visible(item.current);
        // Not grayed out: there is only nothing to press for.
        self.button.set_can_target(item.enabled);
        self.button.set_focusable(item.enabled);
        let said = if item.current && item.subtitle.is_empty() {
            "Selected"
        } else {
            &item.subtitle
        };
        self.button
            .update_property(&[Property::Label(&item.title), Property::Description(said)]);
    }
}

pub struct Lists {
    pub widget: gtk::Revealer,
    title: gtk::Label,
    settings: gtk::Button,
    /// What went wrong, and what there is to say in place of rows.
    error: gtk::Label,
    note: gtk::Label,
    list: gtk::Box,
    rows: RefCell<HashMap<String, Row>>,
    /// What the rows show, in the order they have had since it was opened.
    shown: RefCell<Vec<Item>>,
    open: Rc<Cell<Option<List>>>,
    shell: relm4::Sender<Msg>,
}

impl Lists {
    pub fn new(shell: &relm4::Sender<Msg>) -> Self {
        let open: Rc<Cell<Option<List>>> = Rc::default();
        let title = gtk::Label::new(None);
        title.add_css_class("heading");
        title.set_xalign(0.0);
        title.set_hexpand(true);
        title.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let settings = gtk::Button::with_label("Settings");
        settings.add_css_class("flat");
        settings.set_height_request(TARGET);
        let (to_shell, which) = (shell.clone(), open.clone());
        settings.connect_clicked(move |_| {
            if let Some(list) = which.get() {
                send(&to_shell, PanelMsg::Settings(Some(list.settings().0)));
            }
        });
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        header.add_css_class("qs-list-header");
        header.append(&title);
        header.append(&settings);

        let words = |class: &str| {
            let label = gtk::Label::new(None);
            label.add_css_class(class);
            label.add_css_class("qs-list-note");
            label.set_wrap(true);
            label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
            label.set_max_width_chars(30);
            label.set_xalign(0.0);
            label
        };
        let (error, note) = (words("error"), words("dim-label"));
        let list = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 2);
        content.add_css_class("qs-list");
        content.append(&header);
        content.append(&error);
        content.append(&note);
        content.append(&list);
        let widget = gtk::Revealer::new();
        widget.set_child(Some(&content));
        // Out of the grid while closed, whose spacing it would else take.
        widget.set_visible(false);
        widget.connect_child_revealed_notify(|widget| {
            if !widget.reveals_child() {
                widget.set_visible(false);
            }
        });
        Self {
            widget,
            title,
            settings,
            error,
            note,
            list,
            rows: RefCell::default(),
            shown: RefCell::default(),
            open,
            shell: shell.clone(),
        }
    }

    pub fn current(&self) -> Option<List> {
        self.open.get()
    }

    /// Opens `list` in place of what was open; its rows are given by `show`.
    pub fn open(&self, list: List) {
        self.open.set(Some(list));
        self.clear();
        self.title.set_label(list.title());
        let (_, name) = list.settings();
        self.settings.set_tooltip_text(Some(name));
        self.settings.update_property(&[Property::Label(name)]);
        self.widget.set_visible(true);
        self.widget.set_reveal_child(true);
    }

    /// With the rows still drawn while it slides away.
    pub fn close(&self) {
        self.open.set(None);
        let shown = self.widget.is_child_revealed();
        self.widget.set_reveal_child(false);
        if !shown {
            self.widget.set_visible(false);
        }
    }

    fn clear(&self) {
        for (_, row) in self.rows.borrow_mut().drain() {
            self.list.remove(&row.button);
        }
        self.shown.borrow_mut().clear();
        self.error.set_visible(false);
    }

    /// Brings the open list up to date. Rows stay the same widgets in the same
    /// places, so that none moves from under a finger or loses the keyboard.
    pub fn show(&self, list: List, choices: Choices) {
        if self.open.get() != Some(list) {
            return;
        }
        if let Some(error) = &choices.error {
            self.error.set_height_request(-1);
            self.error.set_label(error);
            self.error.set_visible(true);
        } else if self.error.is_visible() {
            // Its space stays: a press on a row is what takes it away, and the
            // second one of a double click would land on another row.
            self.error.set_height_request(self.error.height());
            self.error.set_label("");
        }
        let note = choices.note.clone();
        let mut items = self.shown.borrow_mut();
        settle(&mut items, choices);
        self.note.set_label(note.as_deref().unwrap_or_default());
        self.note.set_visible(note.is_some() && items.is_empty());
        let mut rows = self.rows.borrow_mut();
        rows.retain(|key, row| {
            let stays = items.iter().any(|item| item.key == *key);
            if !stays {
                self.list.remove(&row.button);
            }
            stays
        });
        for item in items.iter() {
            let row = rows.entry(item.key.clone()).or_insert_with(|| {
                let row = Row::new();
                let (shell, key) = (self.shell.clone(), item.key.clone());
                row.button.connect_clicked(move |_| {
                    send(&shell, PanelMsg::Pick(list, key.clone()));
                });
                // Those already there keep their places, so it is the last.
                self.list.append(&row.button);
                row
            });
            row.show(item);
        }
    }
}
