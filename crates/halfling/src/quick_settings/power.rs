//! The power menu and its confirmation, on a page of their own beside the
//! panel's.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use gtk::accessible::Property;
use gtk::prelude::*;

use halfling_screen::Confirmation;

use super::model::PowerMenu;
use super::widgets::icon_button;
use super::{PanelMsg, TARGET, send};
use crate::app::Msg;
use crate::session::SessionAction;

/// The rows, with the question and button of those that are confirmed.
const ROWS: [(SessionAction, &str); 4] = [
    (SessionAction::Suspend, "Suspend"),
    (SessionAction::Restart, "Restart"),
    (SessionAction::PowerOff, "Power Off"),
    (SessionAction::LogOut, "Log Out"),
];

const MAIN: &str = "main";
const POWER: &str = "power";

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
    pub button: gtk::Button,
    /// The panel's page and this one.
    pub pages: gtk::Stack,
    menu: gtk::Box,
    rows: Vec<(SessionAction, gtk::Button)>,
    confirmation: Confirmation,
    state: Cell<PowerMenu>,
}

impl PowerSection {
    /// `main` is the panel's own page.
    pub fn new(shell: &relm4::Sender<Msg>, main: &impl IsA<gtk::Widget>) -> Rc<Self> {
        let button = icon_button("system-shutdown-symbolic", "Power");

        let menu = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let rows: Vec<_> = ROWS
            .iter()
            .map(|&(action, name)| {
                let row = gtk::Button::new();
                let label = gtk::Label::new(Some(name));
                label.set_xalign(0.0);
                row.set_child(Some(&label));
                row.add_css_class("flat");
                row.set_height_request(TARGET);
                row.update_property(&[Property::Label(name)]);
                menu.append(&row);
                (action, row)
            })
            .collect();

        let confirmation = Confirmation::new();
        confirmation.question.set_wrap(true);

        let header = gtk::CenterBox::new();
        let back = icon_button("go-previous-symbolic", "Back");
        header.set_start_widget(Some(&back));
        let title = gtk::Label::new(Some("Power"));
        title.add_css_class("heading");
        header.set_center_widget(Some(&title));
        let page = gtk::Box::new(gtk::Orientation::Vertical, 12);
        page.add_css_class("qs-content");
        page.append(&header);
        page.append(&menu);
        page.append(&confirmation.root);
        // As tall as the panel's own page, which then does not change size.
        let pages = gtk::Stack::new();
        pages.set_transition_type(gtk::StackTransitionType::SlideLeftRight);
        pages.add_named(main, Some(MAIN));
        pages.add_named(&page, Some(POWER));

        let section = Rc::new(Self {
            button,
            pages,
            rows,
            menu,
            confirmation,
            state: Cell::default(),
        });
        section.apply();

        let weak = Rc::downgrade(&section);
        section.button.connect_clicked(move |_| {
            if let Some(section) = weak.upgrade() {
                section.open();
            }
        });
        let weak = Rc::downgrade(&section);
        back.connect_clicked(move |_| {
            if let Some(section) = weak.upgrade() {
                section.back();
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
                        section.confirmation.cancel.grab_focus();
                    }
                }
            });
        }
        let weak = Rc::downgrade(&section);
        section.confirmation.cancel.connect_clicked(move |_| {
            if let Some(section) = weak.upgrade() {
                section.back();
            }
        });
        let weak = Rc::downgrade(&section);
        let shell = shell.clone();
        section.confirmation.confirm.connect_clicked(move |_| {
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
        self.pages
            .set_visible_child_name(if state == PowerMenu::Closed {
                MAIN
            } else {
                POWER
            });
        match state {
            PowerMenu::Confirming(action, _) => {
                let (question, name) = question(action);
                self.confirmation.ask(question, name);
                self.menu.set_visible(false);
                self.confirmation.root.set_visible(true);
            }
            // Closing keeps the menu drawn while it slides away.
            PowerMenu::Open | PowerMenu::Closed => {
                self.confirmation.root.set_visible(false);
                self.menu.set_visible(true);
            }
        }
    }

    /// Goes to the menu and puts the keyboard on its first row.
    pub fn open(&self) {
        self.change(|menu| *menu = PowerMenu::Open);
        self.focus_row(None);
    }

    /// One step back: from the question to the menu, from that to the panel.
    /// False if there is none.
    pub fn back(&self) -> bool {
        match self.state.get() {
            PowerMenu::Closed => return false,
            PowerMenu::Open => {
                self.close();
                self.button.grab_focus();
            }
            PowerMenu::Confirming(..) => {
                let asked = self.change(PowerMenu::cancel);
                self.focus_row(asked);
            }
        }
        true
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
