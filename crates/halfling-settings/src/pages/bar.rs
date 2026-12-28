//! The bar.

use std::rc::Rc;

use adw::prelude::*;
use halfling_config::{Config, Position};

use crate::bind::{Group, Kind, Options, Setting};
use crate::store::Store;

pub const SETTINGS: &[Setting] = &[
    Setting {
        key: &["bar", "enabled"],
        title: "Show Bar",
        subtitle: "",
        kind: Kind::Switch {
            get: |config| config.bar.enabled,
        },
    },
    Setting {
        key: &["bar", "position"],
        title: "Position",
        subtitle: "",
        kind: Kind::Choice {
            options: Options::Fixed(&[
                ("top", "Top"),
                ("bottom", "Bottom"),
                ("left", "Left"),
                ("right", "Right"),
            ]),
            get: position,
        },
    },
    Setting {
        key: &["bar", "size"],
        title: "Size",
        subtitle: "Thickness in logical pixels",
        kind: Kind::Number {
            // The range the config accepts.
            min: 16,
            max: 256,
            step: 1,
            get: |config| config.bar.size,
        },
    },
];

pub const CLOCK: &[Setting] = &[
    Setting {
        key: &["bar", "clock", "format"],
        title: "Format",
        subtitle: "strftime, on a horizontal bar",
        kind: Kind::Text {
            get: |config| config.bar.clock.format.clone(),
        },
    },
    Setting {
        key: &["bar", "clock", "format_vertical"],
        title: "Format on a Side Bar",
        subtitle: "strftime; %n starts a new line",
        kind: Kind::Text {
            get: |config| config.bar.clock.format_vertical.clone(),
        },
    },
];

fn position(config: &Config) -> String {
    match config.bar.position {
        Position::Top => "top",
        Position::Bottom => "bottom",
        Position::Left => "left",
        Position::Right => "right",
    }
    .into()
}

pub fn build(store: &Rc<Store>, written: Rc<dyn Fn()>) -> (adw::PreferencesPage, Vec<Rc<Group>>) {
    let bar = Group::new(store, "", written.clone());
    bar.add_all(SETTINGS);
    let clock = Group::new(store, "Clock", written);
    clock.add_all(CLOCK);
    let page = adw::PreferencesPage::new();
    page.add(&bar.widget);
    page.add(&clock.widget);
    (page, vec![bar, clock])
}
