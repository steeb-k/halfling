//! The application launcher.

use std::rc::Rc;

use adw::prelude::*;

use crate::bind::{Group, Kind, Setting};
use crate::store::Store;

pub const SETTINGS: &[Setting] = &[
    Setting {
        key: &["launcher", "terminal"],
        title: "Terminal",
        subtitle: "Runs applications that need one; the program is appended",
        kind: Kind::Text {
            get: |config| config.launcher.terminal.clone(),
        },
    },
    Setting {
        key: &["launcher", "max_results"],
        title: "Search Results",
        subtitle: "The most listed for a search",
        kind: Kind::Number {
            // The range the config accepts.
            min: 1,
            max: 500,
            step: 5,
            get: |config| config.launcher.max_results,
        },
    },
    Setting {
        key: &["launcher", "show_actions"],
        title: "Application Actions",
        subtitle: "Offer actions such as New Window",
        kind: Kind::Switch {
            get: |config| config.launcher.show_actions,
        },
    },
];

pub fn build(store: &Rc<Store>, written: Rc<dyn Fn()>) -> (adw::PreferencesPage, Vec<Rc<Group>>) {
    let group = Group::new(store, "", written);
    group.add_all(SETTINGS);
    let page = adw::PreferencesPage::new();
    page.add(&group.widget);
    (page, vec![group])
}
