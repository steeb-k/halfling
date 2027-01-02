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
    let current = halfling_config::load(&Paths::from_env())
        .config
        .launcher
        .terminal;
    choices_for(found, &current)
}

/// The choices for `found`, with `current` among them. A value that runs one
/// of them in another way than it asks for (the default `kitty` where kitty
/// asks for `kitty --`) is that one.
fn choices_for(found: Vec<terminals::Terminal>, current: &str) -> Vec<Choice> {
    let program = |command: &str| command.split_whitespace().next().map(str::to_owned);
    let mut choices: Vec<Choice> = Vec::new();
    for terminal in found {
        let value = if terminal.command != current && program(&terminal.command) == program(current)
        {
            current.to_owned()
        } else {
            terminal.command
        };
        if !choices
            .iter()
            .any(|choice| choice.value == Scalar::Text(value.clone()))
        {
            choices.push(Choice::text(value, terminal.name));
        }
    }
    if !current.is_empty()
        && !choices
            .iter()
            .any(|c| c.value == Scalar::Text(current.to_owned()))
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

#[cfg(test)]
mod tests {
    use super::*;

    fn terminal(name: &str, command: &str) -> terminals::Terminal {
        terminals::Terminal {
            name: name.into(),
            command: command.into(),
        }
    }

    fn listed(choices: &[Choice]) -> Vec<(String, String)> {
        choices
            .iter()
            .map(|c| {
                let Scalar::Text(value) = &c.value else {
                    panic!("{:?}", c.value)
                };
                (value.clone(), c.label.clone())
            })
            .collect()
    }

    #[test]
    fn the_default_terminal_is_named_and_not_custom() {
        let found = vec![
            terminal("kitty", "kitty --"),
            terminal("Ptyxis", "ptyxis --"),
        ];
        assert_eq!(
            listed(&choices_for(found.clone(), "kitty")),
            [
                ("kitty".to_owned(), "kitty".to_owned()),
                ("ptyxis --".to_owned(), "Ptyxis".to_owned())
            ]
        );
        assert_eq!(
            listed(&choices_for(found.clone(), "ptyxis --")),
            [
                ("kitty --".to_owned(), "kitty".to_owned()),
                ("ptyxis --".to_owned(), "Ptyxis".to_owned())
            ]
        );
        assert_eq!(
            listed(&choices_for(found, "xterm -e")).last().unwrap(),
            &("xterm -e".to_owned(), "Custom".to_owned())
        );
    }
}
