//! Idle and sleep: what happens when nobody is at the machine.

use std::rc::Rc;

use adw::prelude::*;

use super::View;
use crate::bind::{Group, Kind, Setting};
use crate::store::Store;

pub const SETTINGS: &[Setting] = &[
    Setting {
        key: &["idle", "lock_after"],
        title: "Lock the screen after",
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
        title: "Turn off displays after",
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
        title: "Turn off displays while locked after",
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
        title: "Suspend after",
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
        title: "Lock before sleep",
        subtitle: "The screen is locked before the machine suspends",
        kind: Kind::Switch {
            get: |config| config.idle.lock_before_sleep,
        },
    },
];

pub fn build(store: &Rc<Store>, written: Rc<dyn Fn()>) -> View {
    let idle = Group::new(store, "When idle", written);
    idle.add_all(SETTINGS);
    let page = adw::PreferencesPage::new();
    page.add(&idle.widget);
    View::groups(&page, vec![idle])
}
