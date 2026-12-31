//! Lock screen and login: unlocking, and what the login screen shows.

use std::rc::Rc;

use adw::prelude::*;
use halfling_config::edit;
use halfling_lockinfo::factors::{self, Availability};
use halfling_lockinfo::user;

use super::View;
use super::biometrics;
use crate::bind::{Group, Kind, Setting};
use crate::store::Store;

pub const UNLOCKING: &[Setting] = &[
    Setting {
        key: &["lock", "fingerprint_max_attempts"],
        title: "Fingerprint attempts",
        subtitle: "Then the password is needed",
        kind: Kind::Number {
            min: 1,
            max: 10,
            step: 1,
            get: |config| config.lock.fingerprint_max_attempts,
        },
    },
    Setting {
        key: &["lock", "face_max_attempts"],
        title: "Face attempts",
        subtitle: "Each time the screen wakes",
        kind: Kind::Number {
            min: 1,
            max: 10,
            step: 1,
            get: |config| config.lock.face_max_attempts,
        },
    },
];

pub const ADVANCED: &[Setting] = &[Setting {
    key: &["session", "lock_command"],
    title: "Command that locks",
    subtitle: "Run by the shell",
    kind: Kind::Text {
        get: |config| config.session.lock_command.clone(),
    },
}];

pub fn settings() -> impl Iterator<Item = &'static Setting> {
    [UNLOCKING, ADVANCED].into_iter().flatten()
}

fn line(group: &adw::PreferencesGroup, title: &str, subtitle: &str) -> adw::ActionRow {
    let row = adw::ActionRow::new();
    row.set_use_markup(false);
    row.set_title(title);
    row.set_subtitle(subtitle);
    // Say why, not only that it can be selected.
    row.set_subtitle_selectable(true);
    group.add(&row);
    row
}

fn describe(row: &adw::ActionRow, found: Availability) {
    let text = match found {
        Availability::Available => "Available".to_owned(),
        Availability::Unavailable(_, why) => format!("Not available: {why}"),
    };
    if row.subtitle().as_deref() != Some(&text) {
        row.set_subtitle(&text);
    }
}

pub fn build(store: &Rc<Store>, written: Rc<dyn Fn()>) -> View {
    let page = adw::PreferencesPage::new();
    let unlocking = Group::new(store, "Unlocking", written.clone());
    unlocking.add_all(UNLOCKING);
    let fingerprint = line(&unlocking.widget, "Fingerprint unlock", "Checking…");
    let face = line(&unlocking.widget, "Face unlock", "Checking…");
    page.add(&unlocking.widget);

    let probe = {
        let (fingerprint, face) = (fingerprint.clone(), face.clone());
        move || {
            let Some(user) = user::current() else { return };
            let row = fingerprint.clone();
            factors::fingerprint(user.name.clone(), move |found| describe(&row, found));
            let row = face.clone();
            factors::face(user.name, move |found| describe(&row, found));
        }
    };
    let probe = Rc::new(probe);
    let again = probe.clone();
    let enrolled = biometrics::Biometrics::new(&page, move || again());

    let login = adw::PreferencesGroup::new();
    login.set_title("Login screen");
    login.set_description(Some(&gtk::glib::markup_escape_text(&format!(
        "Only {} is read there, so these are changed there, or in \
         programs.halfling.settings.",
        store.paths().system.display()
    ))));
    let list = line(&login, "List of users", "");
    let session = line(&login, "Session offered first", "");
    page.add(&login);

    let advanced = Group::new(store, "Advanced", written);
    advanced.add_all(ADVANCED);
    page.add(&advanced.widget);

    let mut view = View::groups(&page, vec![unlocking, advanced]);
    let store = store.clone();
    let fill = move || {
        let greeter = edit::without_user(store.paths()).config.greeter;
        list.set_subtitle(if greeter.show_user_list {
            "Shown"
        } else {
            "Hidden: the name is typed"
        });
        session.set_subtitle(if greeter.default_session.is_empty() {
            "halfling"
        } else {
            &greeter.default_session
        });
    };
    fill();
    view.also_apply(fill);
    // Asks again. Nothing is claimed by asking.
    view.also_refresh(move || {
        probe();
        enrolled.refresh();
    });
    view
}
