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
/// What GTK 3 goes by, as the password dialog's. It knows no color scheme.
const GTK_THEME: &str = "gtk-theme";
/// Themes that come in both, light and dark, the better one first. GTK has only
/// the light Adwaita built in, the others are files.
const THEMES: [[&str; 2]; 2] = [["adw-gtk3", "adw-gtk3-dark"], ["Adwaita", "Adwaita-dark"]];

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
    /// Has the screen locked, with halfling's lock screen.
    fn lock(&self);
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
    /// The theme of GTK 3 programs, by its name.
    fn gtk_theme(&self) -> Option<String>;
    fn set_gtk_theme(&self, name: &'static str);
    /// Whether the files of a theme for GTK 3 are there.
    fn has_gtk_theme(&self, name: &str) -> bool;
    /// What halfling last wrote there, kept over restarts.
    fn written_scheme(&self) -> Option<String>;
    fn remember_scheme(&self, value: Option<&str>);
}

pub fn perform(system: &dyn System, action: SessionAction) {
    match action {
        SessionAction::Lock => system.lock(),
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

/// The size of the interface font that other programs are told.
const FONT_SIZE: u32 = 11;

/// A font as the desktop's settings say it: the family and a size.
pub fn font_name(family: &str, size: u32) -> String {
    format!("{family} {size}")
}

/// Leaves the shell prompt's colors in the state directory, in the style and
/// accent, where the fish snippet the package installs points starship at.
pub fn follow_prompt(state: Option<&std::path::Path>, accent: Accent, dark: bool) {
    let Some(dir) = state else { return };
    if let Err(error) = halfling_config::prompt::sync(dir, dark, accent) {
        log::warn!(
            "{}: {error}",
            dir.join(halfling_config::prompt::FILE_NAME).display()
        );
    }
}

/// Tells other programs the interface, document and monospace fonts, as the
/// desktop's interface settings carry them.
pub fn follow_fonts(interface: &str, monospace: &str) {
    let Some(source) = gio::SettingsSchemaSource::default() else {
        return;
    };
    let Some(schema) = source.lookup(INTERFACE, true) else {
        return;
    };
    let settings = gio::Settings::new_full(&schema, None::<&gio::SettingsBackend>, None);
    let wanted = [
        ("font-name", font_name(interface, FONT_SIZE)),
        ("document-font-name", font_name(interface, FONT_SIZE)),
        ("monospace-font-name", font_name(monospace, FONT_SIZE)),
    ];
    for (key, value) in wanted {
        if schema.has_key(key)
            && settings.string(key) != value
            && let Err(error) = settings.set_string(key, &value)
        {
            log::warn!("cannot set the desktop's {key}: {error}");
        }
    }
}

/// What the desktop's interface settings and other programs are told about the
/// pointer and animations: `(key, value)` pairs of text, number and switch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pointer<'a> {
    pub theme: &'a str,
    pub size: u32,
    pub animations: bool,
}

/// The environment that programs started by D-Bus or systemd find the cursor
/// by, as `(name, value)`.
pub fn cursor_environment(theme: &str, size: u32) -> [(&'static str, String); 2] {
    [
        ("XCURSOR_THEME", theme.to_owned()),
        ("XCURSOR_SIZE", size.to_string()),
    ]
}

/// Whether `now` has to be put into the environment, given what was put there
/// last.
pub fn environment_changed(last: Option<&(String, u32)>, theme: &str, size: u32) -> bool {
    last.is_none_or(|(old_theme, old_size)| old_theme != theme || *old_size != size)
}

/// What was last given to the user manager and D-Bus activation.
static PUBLISHED_CURSOR: std::sync::Mutex<Option<(String, u32)>> = std::sync::Mutex::new(None);

/// Tells other programs the cursor theme and size and whether animations are
/// on, in the desktop's interface settings, and D-Bus and systemd about the
/// cursor, so programs they start find it.
pub fn follow_pointer(pointer: &Pointer) {
    if let Some(source) = gio::SettingsSchemaSource::default()
        && let Some(schema) = source.lookup(INTERFACE, true)
    {
        let settings = gio::Settings::new_full(&schema, None::<&gio::SettingsBackend>, None);
        let mut failed = Vec::new();
        if schema.has_key("cursor-theme")
            && settings.string("cursor-theme") != pointer.theme
            && let Err(error) = settings.set_string("cursor-theme", pointer.theme)
        {
            failed.push(("cursor-theme", error));
        }
        if schema.has_key("cursor-size")
            && settings.int("cursor-size") != pointer.size as i32
            && let Err(error) = settings.set_int("cursor-size", pointer.size as i32)
        {
            failed.push(("cursor-size", error));
        }
        if schema.has_key("enable-animations")
            && settings.boolean("enable-animations") != pointer.animations
            && let Err(error) = settings.set_boolean("enable-animations", pointer.animations)
        {
            failed.push(("enable-animations", error));
        }
        for (key, error) in failed {
            log::warn!("cannot set the desktop's {key}: {error}");
        }
    }
    let mut last = PUBLISHED_CURSOR
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !environment_changed(last.as_ref(), pointer.theme, pointer.size) {
        return;
    }
    *last = Some((pointer.theme.to_owned(), pointer.size));
    let pairs: Vec<String> = cursor_environment(pointer.theme, pointer.size)
        .into_iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect();
    // Off the main thread: both programs may take a moment.
    thread::spawn(move || {
        for (program, arguments) in [
            ("dbus-update-activation-environment", vec!["--systemd"]),
            ("systemctl", vec!["--user", "set-environment"]),
        ] {
            let result = std::process::Command::new(program)
                .args(&arguments)
                .args(&pairs)
                .status();
            match result {
                Ok(status) if status.success() => {}
                Ok(status) => log::warn!("{program} for the cursor: {status}"),
                Err(error) => log::warn!("{program} for the cursor: {error}"),
            }
        }
    });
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

/// Gives GTK 3 programs the light or dark one of [`THEMES`]. Any other theme is
/// somebody's choice and stays.
fn follow_in_gtk_theme(system: &dyn System, dark: bool) {
    let Some(current) = system.gtk_theme() else {
        return;
    };
    if !THEMES.iter().flatten().any(|name| *name == current) {
        return;
    }
    let wanted = THEMES
        .iter()
        .map(|pair| pair[usize::from(dark)])
        .find(|name| *name == "Adwaita" || system.has_gtk_theme(name));
    if let Some(wanted) = wanted.filter(|name| *name != current) {
        system.set_gtk_theme(wanted);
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
                    // As the default scheme is.
                    follow_in_gtk_theme(system, false);
                }
                system.remember_scheme(None);
            }
            return;
        }
    };
    follow_in_gtk_theme(system, scheme == ColorScheme::Dark);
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
    fn lock(&self) {
        // The lock daemon does it. Without one, or with one that does not
        // answer, halfling starts the lock screen itself: a second locker is
        // turned away by the first one's file lock.
        thread::spawn(move || {
            if !Endpoint::from_env().is_some_and(|daemon| daemon.ask_lock()) {
                log::warn!("halfling-lockd does not answer; starting the lock screen here");
                locker::start(locker::BUILTIN);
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

    fn gtk_theme(&self) -> Option<String> {
        let settings = Self::interface()?;
        let has = settings.settings_schema()?.has_key(GTK_THEME);
        has.then(|| settings.string(GTK_THEME).into())
    }

    fn set_gtk_theme(&self, name: &'static str) {
        if let Some(settings) = Self::interface()
            && let Err(error) = settings.set_string(GTK_THEME, name)
        {
            log::warn!("cannot set the theme of GTK 3 programs: {error}");
        }
    }

    fn has_gtk_theme(&self, name: &str) -> bool {
        // As GTK 3 looks for them.
        let home = gtk::glib::home_dir().join(".themes");
        let data = gtk::glib::system_data_dirs();
        std::iter::once(gtk::glib::user_data_dir())
            .chain(data)
            .map(|dir| dir.join("themes"))
            .chain(std::iter::once(home))
            .any(|dir| dir.join(name).join("gtk-3.0/gtk.css").is_file())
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

    #[test]
    fn a_font_is_its_family_and_a_size() {
        assert_eq!(font_name("IBM Plex Sans", 11), "IBM Plex Sans 11");
        assert_eq!(font_name("IBM Plex Mono", FONT_SIZE), "IBM Plex Mono 11");
    }

    #[test]
    fn the_cursor_goes_into_the_environment_by_its_two_names() {
        assert_eq!(
            cursor_environment("Bibata", 32),
            [
                ("XCURSOR_THEME", "Bibata".to_owned()),
                ("XCURSOR_SIZE", "32".to_owned())
            ]
        );
    }

    #[test]
    fn the_environment_is_told_only_about_a_change() {
        let last = ("Adwaita".to_owned(), 24);
        assert!(environment_changed(None, "Adwaita", 24));
        assert!(!environment_changed(Some(&last), "Adwaita", 24));
        assert!(environment_changed(Some(&last), "Adwaita", 32));
        assert!(environment_changed(Some(&last), "Bibata", 24));
    }

    /// Notes what is done; the desktop's setting, the memory of it, the theme and
    /// the themes there are are plain values.
    #[derive(Default)]
    struct Fake(
        RefCell<Vec<String>>,
        RefCell<Option<String>>,
        RefCell<Option<String>>,
        RefCell<Option<String>>,
        Vec<&'static str>,
    );

    impl Fake {
        fn note(&self, what: String) {
            self.0.borrow_mut().push(what);
        }
    }

    impl System for Fake {
        fn lock(&self) {
            self.note("lock".into());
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
        fn gtk_theme(&self) -> Option<String> {
            self.3.borrow().clone()
        }
        fn set_gtk_theme(&self, name: &'static str) {
            self.3.replace(Some(name.into()));
        }
        fn has_gtk_theme(&self, name: &str) -> bool {
            self.4.contains(&name)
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
            perform(&fake, action);
        }
        assert_eq!(
            *fake.0.borrow(),
            [
                "lock",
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
    fn programs_with_themes_follow_too() {
        use ColorScheme::{Dark, Light, System};
        let fake = |themes: &[&'static str], theme: &str| {
            let mut fake = Fake::default();
            fake.3.replace(Some(theme.into()));
            fake.4 = themes.to_vec();
            fake
        };
        let after = |fake: &Fake, scheme| {
            follow_color_scheme(fake, scheme);
            fake.gtk_theme().unwrap()
        };
        let desktop = fake(&["adw-gtk3", "adw-gtk3-dark"], "Adwaita");
        assert_eq!(after(&desktop, Dark), "adw-gtk3-dark");
        assert_eq!(after(&desktop, Light), "adw-gtk3");
        assert_eq!(after(&desktop, Dark), "adw-gtk3-dark");
        assert_eq!(after(&desktop, System), "adw-gtk3");
        // Only halfling's own change is taken back.
        desktop.3.replace(Some("adw-gtk3-dark".into()));
        assert_eq!(after(&desktop, System), "adw-gtk3-dark");
        // Somebody's own theme is theirs.
        desktop.3.replace(Some("Nordic".into()));
        assert_eq!(after(&desktop, Dark), "Nordic");

        // A theme that is not there would be the light one.
        assert_eq!(after(&fake(&[], "Adwaita"), Dark), "Adwaita");
        let other = fake(&["Adwaita-dark"], "Adwaita");
        assert_eq!(after(&other, Dark), "Adwaita-dark");
        assert_eq!(after(&other, Light), "Adwaita");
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
