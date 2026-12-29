//! The clipboard history.

use std::rc::Rc;

use adw::prelude::*;
use halfling_ipc::clipboard::ClipboardAction;
use halfling_ipc::{Request, Response};

use crate::bind::{Group, Kind, Setting};
use crate::shell;
use crate::store::Store;

pub const SETTINGS: &[Setting] = &[
    Setting {
        key: &["clipboard", "enabled"],
        title: "Clipboard History",
        subtitle: "Remember what is copied; passwords marked as such are left out",
        kind: Kind::Switch {
            get: |config| config.clipboard.enabled,
        },
    },
    Setting {
        key: &["clipboard", "persist"],
        title: "Keep Across Restarts",
        subtitle: "Stored on disk, readable by you alone; off removes what is there",
        kind: Kind::Switch {
            get: |config| config.clipboard.persist,
        },
    },
    Setting {
        key: &["clipboard", "keep_alive"],
        title: "Keep the Last Copy",
        subtitle: "Offer it again when the program it came from closes",
        kind: Kind::Switch {
            get: |config| config.clipboard.keep_alive,
        },
    },
    Setting {
        key: &["clipboard", "images"],
        title: "Images",
        subtitle: "Remember copied images",
        kind: Kind::Switch {
            get: |config| config.clipboard.images,
        },
    },
    Setting {
        key: &["clipboard", "max_entries"],
        title: "History Size",
        subtitle: "Entries kept, pinned ones not counted",
        kind: Kind::Number {
            // The ranges the config accepts.
            min: 1,
            max: 1000,
            step: 10,
            get: |config| config.clipboard.max_entries,
        },
    },
    Setting {
        key: &["clipboard", "max_text_bytes"],
        title: "Largest Text",
        subtitle: "Bytes; longer text is not remembered",
        kind: Kind::Number {
            min: 1024,
            max: 8 << 20,
            step: 1 << 18,
            get: |config| config.clipboard.max_text_bytes,
        },
    },
    Setting {
        key: &["clipboard", "max_image_bytes"],
        title: "Largest Image",
        subtitle: "Bytes; larger images are not remembered",
        kind: Kind::Number {
            min: 1024,
            max: 100 << 20,
            step: 1 << 20,
            get: |config| config.clipboard.max_image_bytes,
        },
    },
];

/// The history is the shell's, so it is the one to clear it.
fn clear(group: adw::PreferencesGroup) {
    let request = Request::Clipboard {
        action: ClipboardAction::Clear,
    };
    shell::background(
        move || shell::ask(&request),
        move |answer| {
            let message = match answer {
                Ok(Response::Ok) => "History cleared".to_owned(),
                Ok(Response::Error { message } | Response::Unavailable { message })
                | Err(message) => {
                    format!("The history was not cleared: {message}")
                }
                Ok(_) => "The history was not cleared".to_owned(),
            };
            group.set_description(Some(&gtk::glib::markup_escape_text(&message)));
        },
    );
}

/// A button that asks before it clears.
fn clear_group() -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::new();
    let row = adw::ActionRow::new();
    row.set_title("Clear History");
    row.set_subtitle("Pinned entries are kept");
    let button = gtk::Button::with_label("Clear…");
    button.set_valign(gtk::Align::Center);
    button.add_css_class("destructive-action");
    button.update_property(&[gtk::accessible::Property::Label("Clear History")]);
    row.add_suffix(&button);
    row.set_activatable_widget(Some(&button));
    group.add(&row);
    let target = group.downgrade();
    button.connect_clicked(move |button| {
        let dialog = adw::AlertDialog::new(
            Some("Clear Clipboard History?"),
            Some("Everything that is not pinned is removed. This cannot be undone."),
        );
        dialog.add_response("cancel", "Cancel");
        dialog.add_response("clear", "Clear");
        dialog.set_response_appearance("clear", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        super::focus_first(&dialog, "Cancel");
        let target = target.clone();
        dialog.connect_response(Some("clear"), move |_, _| {
            if let Some(group) = target.upgrade() {
                clear(group);
            }
        });
        dialog.present(Some(button));
    });
    group
}

pub fn build(store: &Rc<Store>, written: Rc<dyn Fn()>) -> (adw::PreferencesPage, Vec<Rc<Group>>) {
    let group = Group::new(store, "", written);
    group.add_all(SETTINGS);
    let page = adw::PreferencesPage::new();
    page.add(&group.widget);
    page.add(&clear_group());
    (page, vec![group])
}
