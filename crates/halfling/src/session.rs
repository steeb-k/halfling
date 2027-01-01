//! What the shell asks of the session and the desktop: locking, power actions,
//! logging out and the desktop-wide color scheme. All of it goes through
//! [`System`], so that tests do none of it.

use std::fs;
use std::path::PathBuf;
use std::thread;

use gtk::gio;
use gtk::gio::prelude::*;
use gtk::glib::variant::ToVariant;
use halfling_config::logo;
use halfling_config::{Accent, ColorScheme};
use halfling_lockinfo::daemon::Endpoint;
use halfling_lockinfo::locker;
use halfling_niri::Niri;

/// The settings schema and key other programs follow.
const INTERFACE: &str = "org.gnome.desktop.interface";
const COLOR_SCHEME: &str = "color-scheme";
const ACCENT: &str = "accent-color";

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
    /// Has the screen locked, with the lock command.
    fn lock(&self, command: &str);
    /// Calls a method of logind's manager that takes `interactive`.
    fn logind(&self, method: &'static str);
    /// Ends the niri session.
    fn quit_niri(&self);
    /// Tells GTK programs the accent, by GNOME's name for it.
    fn set_accent(&self, name: &'static str);
    /// Sets the desktop-wide color scheme preference. True if that changed it.
    fn set_color_scheme(&self, value: &'static str) -> bool;
    /// The preference as it is.
    fn color_scheme(&self) -> Option<String>;
    /// Back to the desktop's own default.
    fn reset_color_scheme(&self);
    /// What halfling last wrote there, kept over restarts.
    fn written_scheme(&self) -> Option<String>;
    fn remember_scheme(&self, value: Option<&str>);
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

/// Opens a link in the program for it. niri starts that: a child of the shell
/// would end with it.
pub fn open_link(niri: &Niri, uri: &str) {
    if niri.spawn(vec!["xdg-open".into(), uri.into()]) {
        return;
    }
    if let Err(error) = gio::AppInfo::launch_default_for_uri(uri, gio::AppLaunchContext::NONE) {
        log::warn!("cannot open {uri}: {error}");
    }
}

/// The same setting GNOME uses. A color of one's own goes as the nearest name.
pub fn follow_accent(system: &dyn System, accent: Accent) {
    system.set_accent(accent.nearest());
}

/// Leaves the accent where the login screen looks for this person's
/// wallpaper, if there is such a place.
pub fn leave_accent_for_greeter(accent: Accent) {
    let user = std::env::var("USER").unwrap_or_default();
    let Some(dir) = halfling_screen::backdrop::login_directory(&user) else {
        return;
    };
    if !dir.is_dir() {
        return;
    }
    remove_old_login_copies(&dir);
    let file = dir.join(halfling_screen::backdrop::LOGIN_ACCENT);
    let text = accent.text();
    if fs::read_to_string(&file).is_ok_and(|known| known == text) {
        return;
    }
    if let Err(error) = halfling_screen::backdrop::write_accent(&dir, accent) {
        log::warn!("{}: {error}", file.display());
    }
}

/// Earlier versions left the login screen a blurred copy of the wallpaper, or
/// a line naming it. It reads neither any more, and other accounts need not.
fn remove_old_login_copies(dir: &std::path::Path) {
    for name in ["login.halfwall", "source"] {
        match fs::remove_file(dir.join(name)) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                log::warn!("{}: {error}", dir.join(name).display());
            }
            _ => {}
        }
    }
}

/// Leaves the application icon in the accent where other programs, and
/// halfling's own lists, look for icons; takes it away with the default one.
pub fn follow_accent_in_icons(accent: Accent) {
    let var = |name| std::env::var_os(name).map(std::path::PathBuf::from);
    let Some(data) = logo::data_home(var("XDG_DATA_HOME"), var("HOME")) else {
        return;
    };
    match logo::sync_user_icons(&data, accent) {
        // GTK would look again within seconds; asked, it does at once.
        Ok(true) => {
            if let Some(display) = gtk::gdk::Display::default() {
                let theme = gtk::IconTheme::for_display(&display);
                let paths = theme.search_path();
                let paths: Vec<&std::path::Path> = paths.iter().map(|p| p.as_path()).collect();
                theme.set_search_path(&paths);
            }
        }
        Ok(false) => {}
        Err(error) => log::warn!("the application icon in the accent: {error}"),
    }
}

/// With `dark` or `light`, halfling says what the desktop prefers. With
/// `system` it only listens, after taking back what it wrote itself, unless
/// something else has written there since.
pub fn follow_color_scheme(system: &dyn System, scheme: ColorScheme) {
    let value = match scheme {
        ColorScheme::Dark => "prefer-dark",
        ColorScheme::Light => "prefer-light",
        ColorScheme::System => {
            if let Some(written) = system.written_scheme() {
                if system.color_scheme().as_deref() == Some(written.as_str()) {
                    system.reset_color_scheme();
                }
                system.remember_scheme(None);
            }
            return;
        }
    };
    if system.set_color_scheme(value) {
        system.remember_scheme(Some(value));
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
    /// Where what was written to the desktop's settings is remembered.
    pub state: Option<PathBuf>,
}

const WRITTEN_SCHEME: &str = "color-scheme-written";

impl RealSystem {
    /// The desktop's interface settings, if their schema is installed.
    /// Creating settings for one that is not aborts.
    fn interface() -> Option<gio::Settings> {
        gio::SettingsSchemaSource::default()
            .and_then(|source| source.lookup(INTERFACE, true))
            .filter(|schema| schema.has_key(COLOR_SCHEME))
            .map(|_| gio::Settings::new(INTERFACE))
    }
}

impl System for RealSystem {
    fn lock(&self, command: &str) {
        let command = command.to_owned();
        // The lock daemon does it. Without one, or with one that does not
        // answer, halfling starts the lock screen itself: a second locker is
        // turned away by the first one's file lock.
        thread::spawn(move || {
            if !Endpoint::from_env().is_some_and(|daemon| daemon.ask_lock()) {
                log::warn!("halfling-lockd does not answer; starting the lock screen here");
                locker::start(&command);
            }
        });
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

    fn set_accent(&self, name: &'static str) {
        let Some(settings) = Self::interface() else {
            return;
        };
        let has = settings
            .settings_schema()
            .is_some_and(|schema| schema.has_key(ACCENT));
        if has
            && settings.string(ACCENT) != name
            && let Err(error) = settings.set_string(ACCENT, name)
        {
            log::warn!("cannot set the desktop's accent color: {error}");
        }
    }

    fn set_color_scheme(&self, value: &'static str) -> bool {
        let Some(settings) = Self::interface() else {
            log::warn!("{INTERFACE} is not installed, so other programs will not follow");
            return false;
        };
        if settings.string(COLOR_SCHEME) == value {
            return false;
        }
        match settings.set_string(COLOR_SCHEME, value) {
            Ok(()) => true,
            Err(error) => {
                log::warn!("cannot set the desktop's color scheme: {error}");
                false
            }
        }
    }

    fn color_scheme(&self) -> Option<String> {
        Some(Self::interface()?.string(COLOR_SCHEME).into())
    }

    fn reset_color_scheme(&self) {
        if let Some(settings) = Self::interface() {
            settings.reset(COLOR_SCHEME);
        }
    }

    fn written_scheme(&self) -> Option<String> {
        let file = self.state.as_ref()?.join(WRITTEN_SCHEME);
        fs::read_to_string(file).ok()
    }

    fn remember_scheme(&self, value: Option<&str>) {
        let Some(dir) = &self.state else { return };
        let file = dir.join(WRITTEN_SCHEME);
        let result = match value {
            Some(value) => fs::create_dir_all(dir).and_then(|()| fs::write(&file, value)),
            None => fs::remove_file(&file),
        };
        if let Err(error) = result {
            log::warn!("{}: {error}", file.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    /// Notes what is done; the desktop's setting and the memory of it are
    /// plain values.
    #[derive(Default)]
    struct Fake(
        RefCell<Vec<String>>,
        RefCell<Option<String>>,
        RefCell<Option<String>>,
    );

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
        fn set_accent(&self, name: &'static str) {
            self.note(format!("accent {name}"));
        }
        fn set_color_scheme(&self, value: &'static str) -> bool {
            if self.1.borrow().as_deref() == Some(value) {
                return false;
            }
            self.note(format!("scheme {value}"));
            self.1.replace(Some(value.into()));
            true
        }
        fn color_scheme(&self) -> Option<String> {
            self.1.borrow().clone()
        }
        fn reset_color_scheme(&self) {
            self.note("reset".into());
            self.1.replace(None);
        }
        fn written_scheme(&self) -> Option<String> {
            self.2.borrow().clone()
        }
        fn remember_scheme(&self, value: Option<&str>) {
            self.2.replace(value.map(str::to_owned));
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
    fn programs_are_told_a_name_for_any_accent() {
        let fake = Fake::default();
        follow_accent(&fake, Accent::default());
        follow_accent(&fake, Accent::Custom([250, 100, 10]));
        assert_eq!(*fake.0.borrow(), ["accent yellow", "accent orange"]);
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
        use ColorScheme::{Dark, Light, System};
        let fake = Fake::default();
        follow_color_scheme(&fake, System);
        assert!(fake.0.borrow().is_empty());
        follow_color_scheme(&fake, Dark);
        follow_color_scheme(&fake, Light);
        follow_color_scheme(&fake, System);
        follow_color_scheme(&fake, System);
        assert_eq!(
            *fake.0.borrow(),
            ["scheme prefer-dark", "scheme prefer-light", "reset"]
        );
    }

    #[test]
    fn only_what_halfling_wrote_is_reset() {
        use ColorScheme::{Dark, System};
        // Already so before halfling chose it: not halfling's to take back.
        let fake = Fake::default();
        fake.1.replace(Some("prefer-dark".into()));
        follow_color_scheme(&fake, Dark);
        follow_color_scheme(&fake, System);
        assert!(fake.0.borrow().is_empty());

        // Changed by something else since: it stays.
        let fake = Fake::default();
        follow_color_scheme(&fake, Dark);
        fake.1.replace(Some("prefer-light".into()));
        follow_color_scheme(&fake, System);
        assert_eq!(*fake.0.borrow(), ["scheme prefer-dark"]);
        assert_eq!(fake.written_scheme(), None);
    }
}
