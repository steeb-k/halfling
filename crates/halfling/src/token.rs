//! xdg-activation tokens for what the user just clicked or pressed, so that the
//! window of an application that is asked to come forward is allowed to.
//! niri honors a token only if it comes from recent input.

use gtk::gio;
use gtk::prelude::*;

/// A fresh token for the user's latest input on the shell's surfaces, or
/// `None` if there is none to be had (no Wayland display, or no input yet).
/// Each token is good for one use, so this is called once per launch.
///
/// GDK asks the compositor for it with the seat's last input serial and the
/// surface that has the keyboard, so it is to be called while what the user did
/// is still the latest thing.
pub fn activation_token() -> Option<String> {
    let display = gtk::gdk::Display::default()?;
    let context = display.app_launch_context();
    let id = context.startup_notify_id(None::<&gio::AppInfo>, &[])?;
    let id = id.as_str();
    halfling_services::apps::usable_token(Some(id)).map(str::to_owned)
}
