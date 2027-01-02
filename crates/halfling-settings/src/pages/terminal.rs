//! The dropdown terminal. It reads the config itself and applies it to the
//! tabs that are open.

use std::collections::HashSet;
use std::path::Path;
use std::rc::Rc;

use adw::prelude::*;
use halfling_config::edit::Scalar;
use halfling_config::palettes::SCHEMES;
use halfling_config::terminal::SCROLLBACK_STEPS;
use halfling_config::{CursorShape, TerminalAnimation};
use halfling_ipc::Response;
use halfling_ipc::terminal::{self, TerminalRequest};

use super::View;
use crate::bind::{Choice, Group, Kind, Options, Setting};
use crate::shell;
use crate::store::Store;

/// The shells of a shells file: what it lists as a program that is there, by
/// the name it is listed under, with each program once. `resolve` gives the
/// real path of a listed one, or `None` if it cannot be run.
fn listed_shells(text: &str, resolve: impl Fn(&str) -> Option<String>) -> Vec<(String, String)> {
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for line in text.lines().map(str::trim) {
        if !line.starts_with('/') {
            continue;
        }
        let Some(name) = Path::new(line).file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        // Accounts that cannot log in are listed too.
        if matches!(name, "nologin" | "false" | "true") {
            continue;
        }
        if let Some(real) = resolve(line)
            && seen.insert(real)
        {
            found.push((line.to_owned(), name.to_owned()));
        }
    }
    found
}

/// What the terminal starts without a command of its own, and the shells
/// installed.
fn shells() -> Vec<Choice> {
    let text = std::fs::read_to_string("/etc/shells").unwrap_or_default();
    shell_choices(listed_shells(&text, |path| {
        let real = Path::new(path).canonicalize().ok()?;
        let runnable = real.metadata().ok()?.is_file();
        runnable.then(|| real.to_string_lossy().into_owned())
    }))
}

/// No command is fish where there is one, else the login shell; that first
/// choice is fish's only one.
fn shell_choices(installed: Vec<(String, String)>) -> Vec<Choice> {
    let fish = installed.iter().any(|(_, name)| name == "fish");
    let mut choices = vec![Choice {
        value: Scalar::List(Vec::new()),
        label: if fish { "fish" } else { "Your login shell" }.to_owned(),
    }];
    choices.extend(
        installed
            .into_iter()
            .filter(|(_, name)| !(fish && name == "fish"))
            .map(|(path, name)| Choice {
                value: Scalar::List(vec![Scalar::Text(path)]),
                label: name,
            }),
    );
    choices
}

fn themes() -> Vec<Choice> {
    SCHEMES
        .iter()
        .map(|scheme| Choice::text(scheme.id, scheme.name))
        .collect()
}

fn scrollback_steps() -> Vec<Choice> {
    SCROLLBACK_STEPS
        .iter()
        .map(|&lines| {
            let label = format!("{},{:03}", lines / 1000, lines % 1000);
            Choice::number(lines.into(), label)
        })
        .collect()
}

pub const GENERAL: &[Setting] = &[
    Setting {
        key: &["terminal", "enabled"],
        title: "Dropdown terminal",
        subtitle: "Opens with Mod+Ctrl+Grave",
        kind: Kind::Switch {
            get: |config| config.terminal.enabled,
        },
    },
    Setting {
        key: &["terminal", "caps_lock"],
        title: "Open with Caps Lock",
        subtitle: "Caps Lock no longer locks capitals",
        kind: Kind::Switch {
            get: |config| config.terminal.caps_lock,
        },
    },
    Setting {
        key: &["terminal", "command"],
        title: "Shell",
        subtitle: "",
        kind: Kind::Computed {
            choices: shells,
            get: |config| {
                Scalar::List(
                    config
                        .terminal
                        .command
                        .iter()
                        .cloned()
                        .map(Scalar::Text)
                        .collect(),
                )
            },
        },
    },
    Setting {
        key: &["terminal", "hide_on_focus_loss"],
        title: "Hide when another window is used",
        subtitle: "",
        kind: Kind::Switch {
            get: |config| config.terminal.hide_on_focus_loss,
        },
    },
    Setting {
        key: &["terminal", "copy_on_select"],
        title: "Copy when selecting",
        subtitle: "",
        kind: Kind::Switch {
            get: |config| config.terminal.copy_on_select,
        },
    },
    Setting {
        key: &["terminal", "confirm_multiline_paste"],
        title: "Ask before pasting several lines",
        subtitle: "Also turns off pasting with a middle click",
        kind: Kind::Switch {
            get: |config| config.terminal.confirm_multiline_paste,
        },
    },
    Setting {
        key: &["terminal", "bell_notification"],
        title: "Notify of a bell",
        subtitle: "When the terminal is hidden",
        kind: Kind::Switch {
            get: |config| config.terminal.bell_notification,
        },
    },
];

pub const SIZE: &[Setting] = &[
    Setting {
        key: &["terminal", "height"],
        title: "Height",
        subtitle: "",
        kind: Kind::Slider {
            min: 20.0,
            max: 100.0,
            step: 5.0,
            digits: 0,
            unit: "%",
            get: |config| f64::from(config.terminal.height),
        },
    },
    Setting {
        key: &["terminal", "width"],
        title: "Width",
        subtitle: "Under 100% it sits in the middle",
        kind: Kind::Slider {
            min: 30.0,
            max: 100.0,
            step: 5.0,
            digits: 0,
            unit: "%",
            get: |config| f64::from(config.terminal.width),
        },
    },
    Setting {
        key: &["terminal", "over_bar"],
        title: "Cover the bar",
        subtitle: "",
        kind: Kind::Switch {
            get: |config| config.terminal.over_bar,
        },
    },
];

pub const MOTION: &[Setting] = &[
    Setting {
        key: &["terminal", "animation"],
        title: "Animation",
        subtitle: "A slide is a fade when animations are off",
        kind: Kind::Choice {
            options: Options::Fixed(&[("slide", "Slide"), ("fade", "Fade"), ("none", "None")]),
            get: |config| {
                match config.terminal.animation {
                    TerminalAnimation::Slide => "slide",
                    TerminalAnimation::Fade => "fade",
                    TerminalAnimation::None => "none",
                }
                .into()
            },
        },
    },
    Setting {
        key: &["terminal", "stiffness"],
        title: "Speed",
        subtitle: "",
        kind: Kind::Marks {
            marks: &[("Slow", 300.0), ("Normal", 800.0), ("Fast", 2000.0)],
            digits: 0,
            get: |config| f64::from(config.terminal.stiffness),
        },
    },
];

pub const LOOK: &[Setting] = &[
    Setting {
        key: &["terminal", "font"],
        title: "Font",
        subtitle: "",
        kind: Kind::Choice {
            options: Options::MonospaceFonts,
            get: |config| config.terminal.font.clone(),
        },
    },
    Setting {
        key: &["terminal", "font_size"],
        title: "Font size",
        subtitle: "",
        kind: Kind::Slider {
            min: 6.0,
            max: 32.0,
            step: 1.0,
            digits: 0,
            unit: " pt",
            get: |config| f64::from(config.terminal.font_size),
        },
    },
    Setting {
        key: &["terminal", "colors"],
        title: "Colors",
        subtitle: "",
        kind: Kind::Computed {
            choices: themes,
            get: |config| Scalar::Text(config.terminal.colors.clone()),
        },
    },
    Setting {
        key: &["terminal", "opacity"],
        title: "Background opacity",
        subtitle: "High contrast always uses 100%",
        kind: Kind::Slider {
            min: 30.0,
            max: 100.0,
            step: 5.0,
            digits: 0,
            unit: "%",
            get: |config| f64::from(config.terminal.opacity),
        },
    },
    Setting {
        key: &["terminal", "blur"],
        title: "Blur behind",
        subtitle: "Only when the background is see-through",
        kind: Kind::Switch {
            get: |config| config.terminal.blur,
        },
    },
    Setting {
        key: &["terminal", "blur_strength"],
        title: "Blur strength",
        subtitle: "Other blurred windows change too",
        kind: Kind::Slider {
            min: 1.0,
            max: 10.0,
            step: 1.0,
            digits: 0,
            unit: "",
            get: |config| f64::from(config.terminal.blur_strength),
        },
    },
    Setting {
        key: &["terminal", "padding"],
        title: "Padding",
        subtitle: "",
        kind: Kind::Slider {
            min: 0.0,
            max: 64.0,
            step: 2.0,
            digits: 0,
            unit: " px",
            get: |config| f64::from(config.terminal.padding),
        },
    },
    Setting {
        key: &["terminal", "cursor_shape"],
        title: "Cursor",
        subtitle: "",
        kind: Kind::Choice {
            options: Options::Fixed(&[
                ("block", "Block"),
                ("ibeam", "Bar"),
                ("underline", "Underline"),
            ]),
            get: |config| {
                match config.terminal.cursor_shape {
                    CursorShape::Block => "block",
                    CursorShape::Ibeam => "ibeam",
                    CursorShape::Underline => "underline",
                }
                .into()
            },
        },
    },
    Setting {
        key: &["terminal", "cursor_blink"],
        title: "Cursor blinks",
        subtitle: "",
        kind: Kind::Switch {
            get: |config| config.terminal.cursor_blink,
        },
    },
    Setting {
        key: &["terminal", "bold_is_bright"],
        title: "Bold text in bright colors",
        subtitle: "",
        kind: Kind::Switch {
            get: |config| config.terminal.bold_is_bright,
        },
    },
];

pub const SCROLLBACK: &[Setting] = &[
    Setting {
        key: &["terminal", "scrollback"],
        title: "Scrollback lines",
        subtitle: "",
        kind: Kind::Computed {
            choices: scrollback_steps,
            get: |config| Scalar::Int(config.terminal.scrollback.into()),
        },
    },
    Setting {
        key: &["terminal", "scrollback_unlimited"],
        title: "Unlimited scrollback",
        subtitle: "A program that never stops printing can fill the memory",
        kind: Kind::Switch {
            get: |config| config.terminal.scrollback_unlimited,
        },
    },
];

pub fn settings() -> impl Iterator<Item = &'static Setting> {
    [GENERAL, SIZE, MOTION, LOOK, SCROLLBACK]
        .into_iter()
        .flatten()
}

/// What the login shell row shows.
#[derive(Debug, PartialEq, Eq)]
struct LoginShell {
    /// The shell's name.
    name: String,
    /// Whether "Use fish" is offered.
    offer: bool,
}

/// The shell as a name: `/usr/bin/fish` is fish.
fn shell_name(shell: Option<&str>) -> String {
    shell
        .and_then(|shell| Path::new(shell).file_name()?.to_str())
        .unwrap_or("Unknown")
        .to_owned()
}

/// The login shell of the person running this, and whether fish can be offered.
/// Where accounts are declared in the system's configuration (NixOS) a change
/// made here would be undone, so it is only shown.
fn login_shell_now(places: &halfling_login_helper::shell::Places, declared: bool) -> LoginShell {
    use halfling_login_helper::shell;
    let uid = rustix::process::getuid().as_raw();
    LoginShell {
        name: shell_name(shell::login_shell(uid, places).as_deref()),
        offer: !declared && shell::can_switch(uid, places),
    }
}

/// The row with the login shell, and "Use fish" where that is possible. The
/// change is made by a helper that asks for the person's own password; a
/// prompt that is closed changes nothing and says nothing.
fn login_shell(group: &adw::PreferencesGroup) {
    use halfling_login_helper::shell::Places;
    let places = Places::system();
    let declared = Path::new("/etc/NIXOS").exists();
    let helper = super::login::helper_named("halfling-shell-helper");
    let now = login_shell_now(&places, declared);

    let row = adw::ActionRow::new();
    row.set_title("Login shell");
    row.set_subtitle(&gtk::glib::markup_escape_text(&now.name));
    group.add(&row);
    let button = gtk::Button::with_label("Use fish");
    button.set_valign(gtk::Align::Center);
    crate::bind::named(&button, "Use fish as the login shell");
    button.set_visible(now.offer && helper.is_some());
    row.add_suffix(&button);

    let target = row.downgrade();
    let place = button.downgrade();
    button.connect_clicked(move |button| {
        let Some(helper) = helper.clone() else { return };
        button.set_sensitive(false);
        let (target, place) = (target.clone(), place.clone());
        gtk::glib::spawn_future_local(async move {
            let result = super::login::pkexec(&helper, Vec::new()).await;
            let (Some(row), Some(button)) = (target.upgrade(), place.upgrade()) else {
                return;
            };
            // Read again whatever came of it.
            let now = login_shell_now(&Places::system(), declared);
            row.set_subtitle(&gtk::glib::markup_escape_text(&match result {
                Err(Some(problem)) => format!("{} ({problem})", now.name),
                Ok(()) | Err(None) => now.name,
            }));
            button.set_visible(now.offer);
            button.set_sensitive(true);
        });
    });
}

/// A row that plays the slide on the real terminal.
fn try_it(group: &adw::PreferencesGroup) {
    let row = adw::ActionRow::new();
    row.set_title("Try the animation");
    let button = gtk::Button::with_label("Try it");
    button.set_valign(gtk::Align::Center);
    crate::bind::named(&button, "Try the animation");
    row.add_suffix(&button);
    row.set_activatable_widget(Some(&button));
    group.add(&row);
    let target = row.downgrade();
    button.connect_clicked(move |_| {
        let target = target.clone();
        shell::background(
            || {
                let socket = terminal::socket_path().ok_or("XDG_RUNTIME_DIR is not set")?;
                terminal::send(&socket, TerminalRequest::Preview, terminal::start_unit)
            },
            move |answer| {
                let said = match answer {
                    Ok(Response::Error { message } | Response::Unavailable { message })
                    | Err(message) => message,
                    Ok(_) => String::new(),
                };
                if let Some(row) = target.upgrade() {
                    row.set_subtitle(&gtk::glib::markup_escape_text(&said));
                }
            },
        );
    });
}

pub fn build(store: &Rc<Store>, written: Rc<dyn Fn()>) -> View {
    let page = adw::PreferencesPage::new();
    let groups: Vec<_> = [
        ("", GENERAL),
        ("Size", SIZE),
        ("Animation", MOTION),
        ("Look", LOOK),
        ("Scrollback", SCROLLBACK),
    ]
    .into_iter()
    .map(|(title, settings)| {
        let group = Group::new(store, title, written.clone());
        group.add_all(settings);
        if title == "Look" && !halfling_niri::blur::offered() {
            for key in [&["terminal", "blur"], &["terminal", "blur_strength"]] {
                group.unavailable(
                    key,
                    "Unavailable: needs a compositor that blurs, such as niri 26.04 or later",
                );
            }
        }
        if title.is_empty() {
            login_shell(&group.widget);
        }
        if title == "Animation" {
            try_it(&group.widget);
        }
        page.add(&group.widget);
        group
    })
    .collect();
    View::groups(&page, groups)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shells_are_listed_once_by_name() {
        let text = "# shells\n/bin/sh\n/bin/bash\n/usr/bin/bash\n/usr/bin/fish\nrelative/zsh\n\
                    /usr/bin/nologin\n/gone/zsh\n";
        let real = |path: &str| match path {
            "/usr/bin/bash" | "/bin/bash" => Some("/store/bash".to_owned()),
            "/bin/sh" => Some("/store/dash".to_owned()),
            "/usr/bin/fish" => Some("/store/fish".to_owned()),
            "/usr/bin/nologin" => Some("/store/nologin".to_owned()),
            _ => None,
        };
        let found = listed_shells(text, real);
        let names: Vec<_> = found.iter().map(|(_, name)| name.as_str()).collect();
        assert_eq!(names, ["sh", "bash", "fish"]);
        assert_eq!(found[1].0, "/bin/bash");
    }

    #[test]
    fn the_login_shell_comes_first_and_means_no_command() {
        let choices = shells();
        assert_eq!(choices[0].value, Scalar::List(Vec::new()));
        let listed = |names: &[&str]| -> Vec<(String, String)> {
            let path = |name: &str| format!("/bin/{name}");
            names.iter().map(|&n| (path(n), n.to_owned())).collect()
        };
        let labels = |choices: Vec<Choice>| -> Vec<String> {
            choices.into_iter().map(|choice| choice.label).collect()
        };
        assert_eq!(
            labels(shell_choices(listed(&["bash", "zsh"]))),
            ["Your login shell", "bash", "zsh"]
        );
        // The terminal starts fish where there is one.
        let with_fish = shell_choices(listed(&["bash", "fish"]));
        assert_eq!(with_fish[0].value, Scalar::List(Vec::new()));
        assert_eq!(labels(with_fish), ["fish", "bash"]);
    }

    #[test]
    fn the_login_shell_is_shown_by_name() {
        assert_eq!(shell_name(Some("/usr/bin/fish")), "fish");
        assert_eq!(shell_name(Some("/run/current-system/sw/bin/bash")), "bash");
        assert_eq!(shell_name(None), "Unknown");
        assert_eq!(shell_name(Some("")), "Unknown");
    }

    #[test]
    fn nothing_is_offered_where_accounts_are_declared() {
        use halfling_login_helper::shell::Places;
        let places = Places::system();
        assert!(!login_shell_now(&places, true).offer);
    }

    #[test]
    fn scrollback_steps_are_named_with_a_comma() {
        let names: Vec<_> = scrollback_steps().into_iter().map(|c| c.label).collect();
        assert_eq!(names, ["1,000", "5,000", "10,000", "50,000", "100,000"]);
    }

    #[test]
    fn the_speeds_are_the_configs() {
        let Kind::Marks { marks, .. } = MOTION[1].kind else {
            panic!("speed is marks");
        };
        let stops: Vec<u32> = marks.iter().map(|mark| mark.1 as u32).collect();
        assert_eq!(stops, halfling_config::terminal::SPEEDS);
        assert!(stops.contains(&halfling_config::Terminal::default().stiffness));
    }
}
