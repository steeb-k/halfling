//! What the shell asks of the session and the desktop: locking, power actions,
//! logging out and the desktop-wide color scheme. All of it goes through
//! [`System`], so that tests do none of it.

use std::process::{Command, Stdio};
use std::thread;

use gtk::gio;
use gtk::gio::prelude::*;
use gtk::glib::variant::ToVariant;
use halfling_config::ColorScheme;
use halfling_niri::Niri;

/// The settings schema and key other programs follow.
const INTERFACE: &str = "org.gnome.desktop.interface";
const COLOR_SCHEME: &str = "color-scheme";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionAction {
    Lock,
    Suspend,
    Restart,
    PowerOff,
    LogOut,
}

impl SessionAction {
    /// Whether it must be asked for twice, as it ends what one was doing.
    pub fn needs_confirmation(self) -> bool {
        matches!(self, Self::Restart | Self::PowerOff | Self::LogOut)
    }
}

/// The parts of the outside world these actions touch.
pub trait System {
    /// Runs the lock command in a shell.
    fn lock(&self, command: &str);
    /// Calls a method of logind's manager that takes `interactive`.
    fn logind(&self, method: &'static str);
    /// Ends the niri session.
    fn quit_niri(&self);
    /// Sets the desktop-wide color scheme preference.
    fn set_color_scheme(&self, value: &'static str);
}

pub fn perform(system: &dyn System, action: SessionAction, lock_command: &str) {
    match action {
        SessionAction::Lock => system.lock(lock_command),
        SessionAction::Suspend => system.logind("Suspend"),
        SessionAction::Restart => system.logind("Reboot"),
        SessionAction::PowerOff => system.logind("PowerOff"),
        SessionAction::LogOut => system.quit_niri(),
    }
}

/// With `dark` or `light`, halfling says what the desktop prefers. With
/// `system` it only listens, and leaves the setting alone.
pub fn follow_color_scheme(system: &dyn System, scheme: ColorScheme) {
    match scheme {
        ColorScheme::Dark => system.set_color_scheme("prefer-dark"),
        ColorScheme::Light => system.set_color_scheme("prefer-light"),
        ColorScheme::System => {}
    }
}

/// What the Dark Style switch changes `appearance.color_scheme` to: the
/// opposite of what is showing.
pub fn toggled_scheme(configured: ColorScheme, showing_dark: bool) -> ColorScheme {
    let dark = match configured {
        ColorScheme::Dark => true,
        ColorScheme::Light => false,
        ColorScheme::System => showing_dark,
    };
    if dark {
        ColorScheme::Light
    } else {
        ColorScheme::Dark
    }
}

/// The real thing.
pub struct RealSystem {
    pub niri: Niri,
}

impl System for RealSystem {
    fn lock(&self, command: &str) {
        // niri starts it in a scope of its own. As a child of halfling it would
        // be killed with halfling's service, leaving the session locked for
        // good.
        if self.niri.spawn_sh(command) {
            return;
        }
        let spawned = Command::new("sh")
            .args(["-c", command])
            .stdin(Stdio::null())
            .spawn();
        match spawned {
            Ok(mut child) => {
                // Collects it when it is done.
                thread::spawn(move || match child.wait() {
                    Ok(status) if status.success() => {}
                    Ok(status) => log::warn!("the lock command ended with {status}"),
                    Err(error) => log::warn!("the lock command: {error}"),
                });
            }
            Err(error) => log::error!("cannot run the lock command: {error}"),
        }
    }

    fn logind(&self, method: &'static str) {
        gio::bus_get(gio::BusType::System, gio::Cancellable::NONE, move |bus| {
            let bus = match bus {
                Ok(bus) => bus,
                Err(error) => {
                    log::error!("{method}: {error}");
                    return;
                }
            };
            bus.call(
                Some("org.freedesktop.login1"),
                "/org/freedesktop/login1",
                "org.freedesktop.login1.Manager",
                method,
                // Interactive: polkit may ask for a password.
                Some(&(true,).to_variant()),
                None,
                gio::DBusCallFlags::NONE,
                -1,
                gio::Cancellable::NONE,
                move |result| {
                    if let Err(error) = result {
                        log::error!("{method} was refused: {error}");
                    }
                },
            );
        });
    }

    fn quit_niri(&self) {
        if !self.niri.quit() {
            log::error!("cannot log out: there is no niri to ask");
        }
    }

    fn set_color_scheme(&self, value: &'static str) {
        // Creating settings for a schema that is not installed aborts.
        let installed = gio::SettingsSchemaSource::default()
            .and_then(|source| source.lookup(INTERFACE, true))
            .is_some_and(|schema| schema.has_key(COLOR_SCHEME));
        if !installed {
            log::warn!("{INTERFACE} is not installed, so other programs will not follow");
            return;
        }
        let settings = gio::Settings::new(INTERFACE);
        if settings.string(COLOR_SCHEME) != value
            && let Err(error) = settings.set_string(COLOR_SCHEME, value)
        {
            log::warn!("cannot set the desktop's color scheme: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    #[derive(Default)]
    struct Fake(RefCell<Vec<String>>);

    impl Fake {
        fn note(&self, what: String) {
            self.0.borrow_mut().push(what);
        }
    }

    impl System for Fake {
        fn lock(&self, command: &str) {
            self.note(format!("lock {command}"));
        }
        fn logind(&self, method: &'static str) {
            self.note(format!("logind {method}"));
        }
        fn quit_niri(&self) {
            self.note("quit niri".into());
        }
        fn set_color_scheme(&self, value: &'static str) {
            self.note(format!("scheme {value}"));
        }
    }

    #[test]
    fn each_action_goes_to_its_place() {
        let fake = Fake::default();
        for action in [
            SessionAction::Lock,
            SessionAction::Suspend,
            SessionAction::Restart,
            SessionAction::PowerOff,
            SessionAction::LogOut,
        ] {
            perform(&fake, action, "locker -f");
        }
        assert_eq!(
            *fake.0.borrow(),
            [
                "lock locker -f",
                "logind Suspend",
                "logind Reboot",
                "logind PowerOff",
                "quit niri",
            ]
        );
    }

    #[test]
    fn what_ends_work_is_confirmed() {
        assert!(!SessionAction::Lock.needs_confirmation());
        assert!(!SessionAction::Suspend.needs_confirmation());
        for action in [
            SessionAction::Restart,
            SessionAction::PowerOff,
            SessionAction::LogOut,
        ] {
            assert!(action.needs_confirmation());
        }
    }

    #[test]
    fn dark_style_switches_to_what_is_not_showing() {
        use ColorScheme::{Dark, Light, System};
        assert_eq!(toggled_scheme(System, true), Light);
        assert_eq!(toggled_scheme(System, false), Dark);
        // A forced scheme is what is showing, whatever the desktop says.
        assert_eq!(toggled_scheme(Dark, false), Light);
        assert_eq!(toggled_scheme(Light, true), Dark);
    }

    #[test]
    fn the_desktop_is_told_only_about_a_choice() {
        let fake = Fake::default();
        follow_color_scheme(&fake, ColorScheme::System);
        assert!(fake.0.borrow().is_empty());
        follow_color_scheme(&fake, ColorScheme::Dark);
        follow_color_scheme(&fake, ColorScheme::Light);
        assert_eq!(
            *fake.0.borrow(),
            ["scheme prefer-dark", "scheme prefer-light"]
        );
    }
}
