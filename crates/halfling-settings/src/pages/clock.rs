//! The clock on the bar, and the panel behind it.

use std::rc::Rc;

use adw::prelude::*;

use super::View;
use crate::bind::{Group, Kind, Options, Setting};
use crate::store::Store;

pub const SETTINGS: &[Setting] = &[
    Setting {
        key: &["bar", "clock", "timezone"],
        title: "Time zone",
        subtitle: "Of the clock on the bar; the panel then has both times",
        kind: Kind::Choice {
            options: Options::TimeZones,
            get: |config| config.bar.clock.timezone.clone(),
        },
    },
    Setting {
        key: &["bar", "clock", "format"],
        title: "Clock format",
        subtitle: "strftime, on a horizontal bar",
        kind: Kind::Text {
            get: |config| config.bar.clock.format.clone(),
        },
    },
    Setting {
        key: &["bar", "clock", "format_vertical"],
        title: "Clock format on a side bar",
        subtitle: "strftime; %n starts a new line",
        kind: Kind::Text {
            get: |config| config.bar.clock.format_vertical.clone(),
        },
    },
];

pub fn build(store: &Rc<Store>, written: Rc<dyn Fn()>) -> View {
    let page = adw::PreferencesPage::new();
    let clock = Group::new(store, "Clock", written);
    clock.add_all(SETTINGS);
    page.add(&clock.widget);
    View::groups(&page, vec![clock])
}
