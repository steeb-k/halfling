//! halfling's settings application: a normal window, in a process of its own,
//! that edits the user config file. Changes to displays go through the shell,
//! which can take them back.

#[cfg(test)]
mod audit;
mod bind;
mod defaults;
mod history;
mod model;
mod pager;
mod pages;
mod reset;
mod search;
mod settle;
mod shell;
mod store;
mod swatches;
mod sysinfo;
mod window;

use std::time::Duration;

use adw::prelude::*;
use gtk::{gio, glib};
use halfling_ipc::SettingsPage;
use relm4::{MessageBroker, RelmApp};

pub const APP_ID: &str = "dev.halfling.Settings";

static BROKER: MessageBroker<window::Msg> = MessageBroker::new();

/// What a command line asks for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Asked {
    /// None, or one by name.
    page: Option<SettingsPage>,
    /// With `rules --window <id>`: a new rule for that window.
    window: Option<u64>,
}

/// What `--help` says.
fn usage() -> String {
    let names: Vec<_> = SettingsPage::ALL
        .iter()
        .map(|page| format!("  {:<14}{}", page.name(), pages::title(*page).0))
        .collect();
    format!(
        "usage: halfling-settings [PAGE | --page PAGE]\n       \
         halfling-settings rules --window ID\n\npages:\n{}",
        names.join("\n")
    )
}

fn requested(arguments: &[std::ffi::OsString]) -> Result<Asked, String> {
    let named = |name: &std::ffi::OsString| {
        name.to_str()
            .and_then(SettingsPage::from_name)
            .map(|page| Asked {
                page: Some(page),
                window: None,
            })
            .ok_or_else(usage)
    };
    match arguments.get(1..).unwrap_or_default() {
        [] => Ok(Asked::default()),
        [flag, name] if flag == "--page" => named(name),
        [name] => named(name),
        [name, flag, id] if name == "rules" && flag == "--window" => id
            .to_str()
            .and_then(|id| id.parse().ok())
            .map(|id| Asked {
                page: Some(SettingsPage::Rules),
                window: Some(id),
            })
            .ok_or_else(usage),
        _ => Err(usage()),
    }
}

/// No core dumps: a password being typed would be in them.
fn no_core_dumps() {
    use rustix::process::{Resource, Rlimit, setrlimit};
    let none = Rlimit {
        current: Some(0),
        maximum: Some(0),
    };
    if let Err(error) = setrlimit(Resource::Core, none) {
        eprintln!("core dumps stay on: {error}");
    }
}

fn main() -> glib::ExitCode {
    no_core_dumps();
    let arguments: Vec<_> = std::env::args_os().collect();
    if arguments.iter().skip(1).any(|a| a == "--version") {
        println!("{} {}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
        return glib::ExitCode::SUCCESS;
    }
    if arguments.iter().skip(1).any(|a| a == "--help" || a == "-h") {
        println!("{}", usage());
        return glib::ExitCode::SUCCESS;
    }
    // Said here, where the person who typed it can read it.
    if let Err(usage) = requested(&arguments) {
        eprintln!("{usage}");
        return glib::ExitCode::from(2);
    }

    // One instance: a later command line is handed to the first.
    let app = adw::Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    app.connect_startup(|_| {
        gtk::Window::set_default_icon_name(halfling_config::logo::ICON_NAME);
        // One line in the log if this niri lacks the patches; nothing else changes.
        std::thread::spawn(|| halfling_niri::Niri::from_env().verify_patched());
    });
    app.connect_command_line(
        |app, command_line| match requested(&command_line.arguments()) {
            Ok(asked) => {
                app.activate();
                BROKER.send(window::Msg::Show(asked.page));
                if let Some(window) = asked.window {
                    BROKER.send(window::Msg::NewRule(window));
                }
                glib::ExitCode::SUCCESS
            }
            Err(usage) => {
                eprintln!("{usage}");
                glib::ExitCode::from(2)
            }
        },
    );
    // relm4 waits for one more event once the application has run. A process
    // that only handed its command line over gets none, and would never exit.
    app.connect_handle_local_options(|app, _| {
        if app.register(gio::Cancellable::NONE).is_ok() && app.is_remote() {
            glib::timeout_add_local(Duration::from_millis(50), || glib::ControlFlow::Continue);
        }
        std::ops::ControlFlow::Continue(())
    });
    RelmApp::from_app(app)
        .with_broker(&BROKER)
        // Presented when told which page to show.
        .visible_on_activate(false)
        .run::<window::Window>(());
    store::finish();
    glib::ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_lines_name_a_page() {
        let arguments = |words: &[&str]| words.iter().map(Into::into).collect::<Vec<_>>();
        let asked = |page, window| Ok(Asked { page, window });
        assert_eq!(requested(&arguments(&["x"])), asked(None, None));
        assert_eq!(requested(&[]), asked(None, None));
        assert_eq!(
            requested(&arguments(&["x", "bar"])),
            asked(Some(SettingsPage::Bar), None)
        );
        for page in SettingsPage::ALL {
            let asked_for = asked(Some(page), None);
            assert_eq!(requested(&arguments(&["x", page.name()])), asked_for);
            assert_eq!(
                requested(&arguments(&["x", "--page", page.name()])),
                asked_for
            );
            assert!(usage().contains(page.name()));
        }
        assert_eq!(
            requested(&arguments(&["x", "rules", "--window", "7"])),
            asked(Some(SettingsPage::Rules), Some(7))
        );
        assert!(requested(&arguments(&["x", "nope"])).is_err());
        assert!(requested(&arguments(&["x", "bar", "about"])).is_err());
        assert!(requested(&arguments(&["x", "bar", "--window", "7"])).is_err());
        assert!(requested(&arguments(&["x", "rules", "--window", "x"])).is_err());
    }
}
