//! Notifications.

use std::rc::Rc;

use adw::prelude::*;
use halfling_config::{Config, PopupPosition};

use super::View;
use crate::bind::{Group, Kind, Options, Setting};
use crate::store::Store;

pub const SETTINGS: &[Setting] = &[
    Setting {
        key: &["notifications", "position"],
        title: "Position",
        subtitle: "Where popups appear",
        kind: Kind::Choice {
            options: Options::Fixed(&[
                ("top-right", "Top right"),
                ("top-left", "Top left"),
                ("top-center", "Top center"),
                ("bottom-right", "Bottom right"),
                ("bottom-left", "Bottom left"),
                ("bottom-center", "Bottom center"),
            ]),
            get: position,
        },
    },
    Setting {
        key: &["notifications", "timeout_ms"],
        title: "Timeout",
        subtitle: "Milliseconds, when the sender does not say",
        kind: Kind::Number {
            // The ranges the config accepts.
            min: 500,
            max: 600_000,
            step: 500,
            get: |config| config.notifications.timeout_ms,
        },
    },
    Setting {
        key: &["notifications", "max_visible"],
        title: "Popups at once",
        subtitle: "The rest wait their turn",
        kind: Kind::Number {
            min: 1,
            max: 10,
            step: 1,
            get: |config| config.notifications.max_visible,
        },
    },
    Setting {
        key: &["notifications", "history_max"],
        title: "History size",
        subtitle: "Notifications kept in the list",
        kind: Kind::Number {
            min: 0,
            max: 500,
            step: 5,
            get: |config| config.notifications.history_max,
        },
    },
];

fn position(config: &Config) -> String {
    match config.notifications.position {
        PopupPosition::TopRight => "top-right",
        PopupPosition::TopLeft => "top-left",
        PopupPosition::TopCenter => "top-center",
        PopupPosition::BottomRight => "bottom-right",
        PopupPosition::BottomLeft => "bottom-left",
        PopupPosition::BottomCenter => "bottom-center",
    }
    .into()
}

pub fn build(store: &Rc<Store>, written: Rc<dyn Fn()>) -> View {
    let group = Group::new(store, "", written);
    group.add_all(SETTINGS);
    let page = adw::PreferencesPage::new();
    page.add(&group.widget);
    View::groups(&page, vec![group])
}
