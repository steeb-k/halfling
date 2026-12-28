//! halfling's settings application: a normal window, in a process of its own,
//! that edits the user config file. Changes to displays go through the shell,
//! which can take them back.

mod bind;
mod model;
mod pages;
mod shell;
mod store;
mod window;

use std::time::Duration;

use adw::prelude::*;
use gtk::{gio, glib};
use halfling_ipc::SettingsPage;
use relm4::{MessageBroker, RelmApp};

pub const APP_ID: &str = "dev.halfling.Settings";

static BROKER: MessageBroker<window::Msg> = MessageBroker::new();

/// The page a command line asks for: none, or one by name.
fn requested(arguments: &[std::ffi::OsString]) -> Result<Option<SettingsPage>, String> {
    let usage = || {
        let names: Vec<_> = SettingsPage::ALL.map(SettingsPage::name).into();
        format!("usage: halfling-settings [{}]", names.join("|"))
    };
    match arguments.get(1..).unwrap_or_default() {
        [] => Ok(None),
        [name] => name
            .to_str()
            .and_then(SettingsPage::from_name)
            .map(Some)
            .ok_or_else(usage),
        _ => Err(usage()),
    }
}

fn main() -> glib::ExitCode {
    let arguments: Vec<_> = std::env::args_os().collect();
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
    app.connect_command_line(
        |app, command_line| match requested(&command_line.arguments()) {
            Ok(page) => {
                app.activate();
                BROKER.send(window::Msg::Show(page));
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
    glib::ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_lines_name_a_page() {
        let arguments = |words: &[&str]| words.iter().map(Into::into).collect::<Vec<_>>();
        assert_eq!(requested(&arguments(&["x"])), Ok(None));
        assert_eq!(requested(&[]), Ok(None));
        assert_eq!(
            requested(&arguments(&["x", "bar"])),
            Ok(Some(SettingsPage::Bar))
        );
        assert!(requested(&arguments(&["x", "nope"])).is_err());
        assert!(requested(&arguments(&["x", "bar", "about"])).is_err());
    }
}
