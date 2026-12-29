//! Idle and Lock: what happens when nobody is at the machine, and unlocking.

use std::rc::Rc;

use adw::prelude::*;
use halfling_lockinfo::factors::{self, Availability};
use halfling_lockinfo::user;

use crate::bind::{Group, Kind, Setting};
use crate::store::Store;

pub const SETTINGS: &[Setting] = &[
    Setting {
        key: &["idle", "lock_after"],
        title: "Lock Screen",
        subtitle: "Seconds without input, 0 for never",
        kind: Kind::Number {
            min: 0,
            max: 86400,
            step: 60,
            get: |config| config.idle.lock_after,
        },
    },
    Setting {
        key: &["idle", "display_off_after"],
        title: "Turn Off Displays",
        subtitle: "Seconds without input, 0 for never",
        kind: Kind::Number {
            min: 0,
            max: 86400,
            step: 60,
            get: |config| config.idle.display_off_after,
        },
    },
    Setting {
        key: &["idle", "locked_display_off_after"],
        title: "Turn Off Displays While Locked",
        subtitle: "Sooner than the above, in seconds; 0 for the same",
        kind: Kind::Number {
            min: 0,
            max: 86400,
            step: 10,
            get: |config| config.idle.locked_display_off_after,
        },
    },
    Setting {
        key: &["idle", "suspend_after"],
        title: "Suspend",
        subtitle: "Seconds without input, 0 for never",
        kind: Kind::Number {
            min: 0,
            max: 86400,
            step: 300,
            get: |config| config.idle.suspend_after,
        },
    },
    Setting {
        key: &["idle", "lock_before_sleep"],
        title: "Lock Before Sleep",
        subtitle: "The screen is locked before the machine suspends",
        kind: Kind::Switch {
            get: |config| config.idle.lock_before_sleep,
        },
    },
];

pub const ATTEMPTS: &[Setting] = &[
    Setting {
        key: &["lock", "fingerprint_max_attempts"],
        title: "Fingerprint Attempts",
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
        title: "Face Attempts",
        subtitle: "Each time the screen wakes",
        kind: Kind::Number {
            min: 1,
            max: 10,
            step: 1,
            get: |config| config.lock.face_max_attempts,
        },
    },
];

/// The read-only lines saying which biometric factors can be used.
#[derive(Clone)]
pub struct Factors {
    fingerprint: adw::ActionRow,
    face: adw::ActionRow,
}

fn line(title: &str) -> adw::ActionRow {
    let row = adw::ActionRow::new();
    row.set_title(title);
    row.set_subtitle("Checking…");
    // Say why, not only that it can be selected.
    row.set_subtitle_selectable(true);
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

impl Factors {
    /// Asks again. Nothing is claimed by asking.
    pub fn refresh(&self) {
        let Some(user) = user::current() else {
            return;
        };
        let row = self.fingerprint.clone();
        factors::fingerprint(user.name.clone(), move |found| describe(&row, found));
        let row = self.face.clone();
        factors::face(user.name, move |found| describe(&row, found));
    }
}

pub fn build(
    store: &Rc<Store>,
    written: Rc<dyn Fn()>,
) -> (adw::PreferencesPage, Vec<Rc<Group>>, Factors) {
    let idle = Group::new(store, "When Idle", written.clone());
    idle.add_all(SETTINGS);
    let unlocking = Group::new(store, "Unlocking", written);
    unlocking.add_all(ATTEMPTS);
    let factors = Factors {
        fingerprint: line("Fingerprint Unlock"),
        face: line("Face Unlock"),
    };
    unlocking.widget.add(&factors.fingerprint);
    unlocking.widget.add(&factors.face);
    let page = adw::PreferencesPage::new();
    page.add(&idle.widget);
    page.add(&unlocking.widget);
    (page, vec![idle, unlocking], factors)
}
