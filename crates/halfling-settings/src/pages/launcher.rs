//! The application launcher.

use std::rc::Rc;

use adw::prelude::*;
use halfling_config::Paths;
use halfling_config::edit::Scalar;
use halfling_services::apps::{self, Environment, terminals};

use super::View;
use crate::bind::{Choice, Group, Kind, Setting};
use crate::store::Store;

/// The installed terminal emulators by name. A value written by hand, which is
/// none of them, is kept and called "Custom".
fn terminal_choices() -> Vec<Choice> {
    let found = terminals::installed(&apps::scan(&Environment::from_env()));
    let mut choices: Vec<Choice> = Vec::new();
    for terminal in found {
        if !choices
            .iter()
            .any(|choice| choice.value == Scalar::Text(terminal.command.clone()))
        {
            choices.push(Choice::text(terminal.command, terminal.name));
        }
    }
    let current = halfling_config::load(&Paths::from_env())
        .config
        .launcher
        .terminal;
    if !current.is_empty()
        && !choices
            .iter()
            .any(|c| c.value == Scalar::Text(current.clone()))
    {
        choices.push(Choice::text(current, "Custom"));
    }
    choices
}

pub const SETTINGS: &[Setting] = &[
    Setting {
        key: &["launcher", "terminal"],
        title: "Terminal",
        subtitle: "For applications that run in one",
        kind: Kind::Computed {
            choices: terminal_choices,
            get: |config| Scalar::Text(config.launcher.terminal.clone()),
        },
    },
    Setting {
        key: &["launcher", "max_results"],
        title: "Number of results",
        subtitle: "",
        kind: Kind::Slider {
            min: 5.0,
            max: 100.0,
            step: 5.0,
            digits: 0,
            unit: "",
            get: |config| f64::from(config.launcher.max_results),
        },
    },
    Setting {
        key: &["launcher", "show_actions"],
        title: "Application actions",
        subtitle: "Such as New window",
        kind: Kind::Switch {
            get: |config| config.launcher.show_actions,
        },
    },
    Setting {
        key: &["launcher", "overview_search"],
        title: "Type to search in the overview",
        subtitle: "Typing right after you open the overview searches applications",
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
