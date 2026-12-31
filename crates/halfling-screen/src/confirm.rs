//! "Are you sure?": a question with Cancel and the action's own button. The
//! power menus and the lock screen's Suspend button show it; which state it is
//! in is [`crate::power::PowerMenu`]'s business.

use adw::prelude::*;

pub struct Confirmation {
    /// Hidden or shown by whoever holds it.
    pub root: gtk::Box,
    pub question: gtk::Label,
    pub cancel: gtk::Button,
    pub confirm: gtk::Button,
}

impl Confirmation {
    pub fn new() -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
        let question = gtk::Label::new(None);
        question.add_css_class("heading");
        root.append(&question);
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        buttons.set_homogeneous(true);
        let cancel = gtk::Button::with_label("Cancel");
        let confirm = gtk::Button::new();
        // Tall enough for a finger.
        for button in [&cancel, &confirm] {
            button.set_height_request(44);
        }
        confirm.add_css_class("destructive-action");
        buttons.append(&cancel);
        buttons.append(&confirm);
        root.append(&buttons);
        Self {
            root,
            question,
            cancel,
            confirm,
        }
    }

    /// `action` is what the button that does it is called.
    pub fn ask(&self, question: &str, action: &str) {
        self.question.set_label(question);
        self.confirm.set_label(action);
    }
}

impl Default for Confirmation {
    fn default() -> Self {
        Self::new()
    }
}
