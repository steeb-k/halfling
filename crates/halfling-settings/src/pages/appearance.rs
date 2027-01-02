//! Appearance.

use std::rc::Rc;

use adw::prelude::*;
use halfling_config::{ColorScheme, Config};

use super::View;
use crate::bind::{Group, Kind, Options, Setting};
use crate::store::Store;

pub const SETTINGS: &[Setting] = &[
    Setting {
        key: &["appearance", "color_scheme"],
        title: "Style",
        subtitle: "",
        kind: Kind::Choice {
            options: Options::Fixed(&[
                ("system", "Follow the system"),
                ("light", "Light"),
                ("dark", "Dark"),
            ]),
            get: color_scheme,
        },
    },
    Setting {
        key: &["appearance", "accent"],
        title: "Accent color",
        subtitle: "",
        kind: Kind::Accent {
            get: |config| config.appearance.accent.text(),
        },
    },
    Setting {
        key: &["appearance", "font"],
        title: "Interface font",
        subtitle: "",
        kind: Kind::Choice {
            options: Options::InterfaceFonts,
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

pub fn build(store: &Rc<Store>, written: Rc<dyn Fn()>) -> View {
    let group = Group::new(store, "", written);
    group.add_all(SETTINGS);
    group.widget.set_description(Some(
        "Other programs get the nearest of GNOME's accent colors.",
    ));
    let page = adw::PreferencesPage::new();
    page.add(&group.widget);
    View::groups(&page, vec![group])
}
