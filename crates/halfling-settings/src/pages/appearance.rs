//! Appearance.

use std::rc::Rc;

use adw::prelude::*;
use halfling_config::{ColorScheme, Config};

use crate::bind::{Group, Kind, Options, Setting};
use crate::store::Store;

pub const SETTINGS: &[Setting] = &[
    Setting {
        key: &["appearance", "color_scheme"],
        title: "Style",
        subtitle: "",
        kind: Kind::Choice {
            options: Options::Fixed(&[
                ("system", "Follow System"),
                ("light", "Light"),
                ("dark", "Dark"),
            ]),
            get: color_scheme,
        },
    },
    Setting {
        key: &["appearance", "font"],
        title: "Interface Font",
        subtitle: "Used by the bar, panels and this window",
        kind: Kind::Choice {
            options: Options::Fonts,
            get: |config| config.appearance.font.clone(),
        },
    },
];

fn color_scheme(config: &Config) -> String {
    match config.appearance.color_scheme {
        ColorScheme::System => "system",
        ColorScheme::Light => "light",
        ColorScheme::Dark => "dark",
    }
    .into()
}

pub fn build(store: &Rc<Store>, written: Rc<dyn Fn()>) -> (adw::PreferencesPage, Vec<Rc<Group>>) {
    let group = Group::new(store, "", written);
    group.add_all(SETTINGS);
    let page = adw::PreferencesPage::new();
    page.add(&group.widget);
    (page, vec![group])
}
