//! The power menu and its confirmation.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use gtk::accessible::Property;
use gtk::prelude::*;

use super::model::PowerMenu;
use super::{PanelMsg, send};
use crate::app::Msg;
use crate::session::SessionAction;

/// The rows, with the question and button of those that are confirmed.
const ROWS: [(SessionAction, &str); 4] = [
    (SessionAction::Suspend, "Suspend"),
    (SessionAction::Restart, "Restart"),
    (SessionAction::PowerOff, "Power Off"),
    (SessionAction::LogOut, "Log Out"),
];

fn question(action: SessionAction) -> (&'static str, &'static str) {
    match action {
        SessionAction::Restart => ("Restart the computer?", "Restart"),
        SessionAction::PowerOff => ("Power off the computer?", "Power Off"),
        SessionAction::LogOut => ("Log out?", "Log Out"),
        SessionAction::Lock | SessionAction::Suspend => ("Continue?", "Continue"),
    }
}

pub struct PowerSection {
    /// The header's Power button.
    pub button: gtk::ToggleButton,
    pub revealer: gtk::Revealer,
    menu: gtk::Box,
    rows: Vec<(SessionAction, gtk::Button)>,
    confirmation: gtk::Box,
    question: gtk::Label,
    confirm: gtk::Button,
    cancel: gtk::Button,
    state: Cell<PowerMenu>,
}

impl PowerSection {
    pub fn new(shell: &relm4::Sender<Msg>) -> Rc<Self> {
        let button = gtk::ToggleButton::new();
        button.set_icon_name("system-shutdown-symbolic");
        button.add_css_class("circular");
        button.set_tooltip_text(Some("Power"));
        button.update_property(&[Property::Label("Power")]);

        let menu = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let rows: Vec<_> = ROWS
            .iter()
            .map(|&(action, name)| {
                let row = gtk::Button::new();
                let label = gtk::Label::new(Some(name));
                label.set_xalign(0.0);
                row.set_child(Some(&label));
                row.add_css_class("flat");
                row.update_property(&[Property::Label(name)]);
                menu.append(&row);
                (action, row)
            })
            .collect();

        let confirmation = gtk::Box::new(gtk::Orientation::Vertical, 8);
        let question = gtk::Label::new(None);
        question.add_css_class("heading");
        question.set_wrap(true);
        confirmation.append(&question);
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        buttons.set_homogeneous(true);
        let cancel = gtk::Button::with_label("Cancel");
        let confirm = gtk::Button::new();
        confirm.add_css_class("destructive-action");
        buttons.append(&cancel);
        buttons.append(&confirm);
        confirmation.append(&buttons);

        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.add_css_class("qs-power");
        content.append(&menu);
        content.append(&confirmation);
        let revealer = gtk::Revealer::new();
        revealer.set_child(Some(&content));

        let section = Rc::new(Self {
            button,
            revealer,
            rows,
            menu,
            confirmation,
            question,
            confirm,
            cancel,
            state: Cell::default(),
        });
        section.apply();

        let weak = Rc::downgrade(&section);
        section.button.connect_clicked(move |_| {
            if let Some(section) = weak.upgrade() {
                section.change(PowerMenu::toggle);
            }
        });
        for (action, row) in &section.rows {
            let action = *action;
            let weak = Rc::downgrade(&section);
            let shell = shell.clone();
            row.connect_clicked(move |_| {
                let Some(section) = weak.upgrade() else {
                    return;
                };
                let now = section.change(|menu| menu.choose(action, Instant::now()));
                match now {
                    Some(action) => send(&shell, PanelMsg::Session(action)),
                    // The safe answer is the one Enter gives.
                    None => {
                        section.cancel.grab_focus();
                    }
                }
            });
        }
        let weak = Rc::downgrade(&section);
        section.cancel.connect_clicked(move |_| {
            if let Some(section) = weak.upgrade() {
                let asked = section.change(PowerMenu::cancel);
                section.focus_row(asked);
            }
        });
        let weak = Rc::downgrade(&section);
        let shell = shell.clone();
        section.confirm.connect_clicked(move |_| {
            let Some(section) = weak.upgrade() else {
                return;
            };
            if let Some(action) = section.change(|menu| menu.confirm(Instant::now())) {
                send(&shell, PanelMsg::Session(action));
            }
        });
        section
    }

    fn change<T>(&self, change: impl FnOnce(&mut PowerMenu) -> T) -> T {
        let mut state = self.state.get();
        let result = change(&mut state);
        self.state.set(state);
        self.apply();
        result
    }

    fn apply(&self) {
        let state = self.state.get();
        self.button.set_active(state != PowerMenu::Closed);
        self.revealer.set_reveal_child(state != PowerMenu::Closed);
        match state {
            PowerMenu::Confirming(action, _) => {
                let (question, name) = question(action);
                self.question.set_label(question);
                self.confirm.set_label(name);
                self.menu.set_visible(false);
                self.confirmation.set_visible(true);
            }
            // Closing keeps the menu drawn while it slides away.
            PowerMenu::Open | PowerMenu::Closed => {
                self.confirmation.set_visible(false);
                self.menu.set_visible(true);
            }
        }
    }

    /// Expands the menu and puts the keyboard on its first row.
    pub fn open(&self) {
        self.change(|menu| *menu = PowerMenu::Open);
        self.focus_row(None);
    }

    /// Back to the row that was asked about, not the first: pressing Enter
    /// once too often must not land on Suspend, which nothing confirms.
    fn focus_row(&self, asked: Option<SessionAction>) {
        let row = self.rows.iter().find(|(action, _)| Some(*action) == asked);
        if let Some((_, row)) = row.or(self.rows.first()) {
            row.grab_focus();
        }
    }

    pub fn close(&self) {
        self.change(|menu| *menu = PowerMenu::Closed);
    }
}
