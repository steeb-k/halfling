//! The lock screen, how it is unlocked, and below it the login screen.

use std::rc::Rc;

use adw::prelude::*;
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
        subtitle: "After that, use the password",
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
        subtitle: "Counted again each time the screen wakes",
        kind: Kind::Number {
            min: 1,
            max: 10,
            step: 1,
            get: |config| config.lock.face_max_attempts,
        },
    },
];

pub fn settings() -> impl Iterator<Item = &'static Setting> {
    UNLOCKING.iter()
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
    let unlocking = Group::new(store, "Unlocking", written);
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

    let mut view = View::groups(&page, vec![unlocking]);
    // Below, and locked on its own: the rows above never wait for it.
    super::login::add(&page, &mut view, store);
    // Asks again. Nothing is claimed by asking.
    view.also_refresh(move || {
        probe();
        enrolled.refresh();
    });
    view
}
