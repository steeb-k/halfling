//! The clipboard history.

use std::rc::Rc;

use adw::prelude::*;
use halfling_config::edit::Scalar;
use halfling_config::{HISTORY_SIZES, IMAGE_SIZES};
use halfling_ipc::clipboard::ClipboardAction;
use halfling_ipc::{Request, Response};

use super::View;
use crate::bind::{Choice, Group, Kind, Setting};
use crate::shell;
use crate::store::Store;

fn history_sizes() -> Vec<Choice> {
    HISTORY_SIZES
        .iter()
        .map(|&count| Choice::number(count.into(), format!("{count} entries")))
        .collect()
}

fn image_sizes() -> Vec<Choice> {
    IMAGE_SIZES
        .iter()
        .map(|&mb| Choice::number(i64::from(mb) << 20, format!("{mb} MB")))
        .collect()
}

pub const SETTINGS: &[Setting] = &[
    Setting {
        key: &["clipboard", "enabled"],
        title: "History",
        subtitle: "",
        kind: Kind::Switch {
            get: |config| config.clipboard.enabled,
        },
    },
    Setting {
        key: &["clipboard", "persist"],
        title: "Persistent history",
        subtitle: "Stored in your user profile",
        kind: Kind::Switch {
            get: |config| config.clipboard.persist,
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
        title: "History size",
        subtitle: "Pinned entries do not count",
        kind: Kind::Computed {
            choices: history_sizes,
            get: |config| Scalar::Int(config.clipboard.max_entries.into()),
        },
    },
    Setting {
        key: &["clipboard", "max_image_bytes"],
        title: "Largest image",
        subtitle: "Bigger images are not remembered",
        kind: Kind::Computed {
            choices: image_sizes,
            get: |config| Scalar::Int(config.clipboard.max_image_bytes.into()),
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
    row.set_title("Clear history");
    row.set_subtitle("Pinned entries are kept");
    let button = gtk::Button::with_label("Clear…");
    button.set_valign(gtk::Align::Center);
    button.add_css_class("destructive-action");
    crate::bind::named(&button, "Clear history");
    row.add_suffix(&button);
    row.set_activatable_widget(Some(&button));
    group.add(&row);
    let target = group.downgrade();
    button.connect_clicked(move |button| {
        let dialog = adw::AlertDialog::new(
            Some("Clear the clipboard history?"),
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

pub fn build(store: &Rc<Store>, written: Rc<dyn Fn()>) -> View {
    let group = Group::new(store, "", written);
    group.add_all(SETTINGS);
    let page = adw::PreferencesPage::new();
    page.add(&group.widget);
    page.add(&clear_group());
    View::groups(&page, vec![group])
}
