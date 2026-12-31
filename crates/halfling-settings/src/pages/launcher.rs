//! The application launcher.

use std::rc::Rc;

use adw::prelude::*;

use super::View;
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
        title: "Search results",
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
        title: "Application actions",
        subtitle: "Offer actions such as New window",
        kind: Kind::Switch {
            get: |config| config.launcher.show_actions,
        },
    },
    Setting {
        key: &["launcher", "overview_search"],
        title: "Type to search in the overview",
        subtitle: "Typing right after you open the overview searches applications; needs halfling's niri",
        kind: Kind::Switch {
            get: |config| config.launcher.overview_search,
        },
    },
];

pub fn build(store: &Rc<Store>, written: Rc<dyn Fn()>) -> View {
    let group = Group::new(store, "", written);
    group.add_all(SETTINGS);
    let page = adw::PreferencesPage::new();
    page.add(&group.widget);
    View::groups(&page, vec![group])
}
