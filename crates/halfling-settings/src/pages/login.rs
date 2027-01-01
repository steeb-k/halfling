//! What the login screen shows. It runs as a user of its own and reads the
//! system's config file alone, so these are everyone's: changed here only
//! where that file can be written, which on NixOS it cannot, and never with
//! more rights than the person has.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use adw::prelude::*;
use halfling_config::edit::{self, Edit, Scalar};
use halfling_config::{Config, Paths};

use super::View;
use crate::store::Store;
use crate::swatches;

/// The keys of the login screen's own.
pub const KEYS: [&[&str]; 3] = [
    &["greeter", "show_user_list"],
    &["greeter", "default_session"],
    &["greeter", "show_logo"],
];

/// Who shows the login screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Login {
    Ours,
    /// Another, by name.
    Other(String),
    NotSetUp,
}

/// What the unit of the display manager and greetd's config say, below `root`.
pub fn login_manager(root: &Path) -> Login {
    let link = root.join("etc/systemd/system/display-manager.service");
    let Ok(unit) = std::fs::canonicalize(link) else {
        return Login::NotSetUp;
    };
    let name = unit
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = name.strip_suffix(".service").unwrap_or(&name).to_owned();
    if name != "greetd" {
        return Login::Other(name);
    }
    let text = std::fs::read_to_string(&unit).unwrap_or_default();
    let mut config = "/etc/greetd/config.toml".to_owned();
    for line in text.lines() {
        let Some(command) = line.trim().strip_prefix("ExecStart=") else {
            continue;
        };
        let mut words = command.split_whitespace();
        while let Some(word) = words.next() {
            if matches!(word, "--config" | "-c")
                && let Some(path) = words.next()
            {
                config = path.trim_matches('"').to_owned();
            }
        }
    }
    let config = root.join(config.trim_start_matches('/'));
    match std::fs::read_to_string(config) {
        Ok(text) if text.contains("halfling-greeter") => Login::Ours,
        Ok(_) => Login::Other("greetd, with another screen".into()),
        Err(_) => Login::Other("greetd, whose config cannot be read".into()),
    }
}

/// Whether the system's file can be changed from here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Writable,
    /// Written by the system's configuration.
    Declared,
    /// Only an administrator may.
    Protected,
}

/// `nixos` for a system that is declared; `may_write` answers for the person.
pub fn access(file: &Path, nixos: bool, may_write: impl Fn(&Path) -> bool) -> Access {
    let real = std::fs::canonicalize(file).ok();
    if real
        .as_ref()
        .is_some_and(|real| real.starts_with("/nix/store"))
    {
        return Access::Declared;
    }
    // Writing puts a new file in the old one's place: the folder decides too.
    let mut folder = real.as_deref().unwrap_or(file).parent();
    while let Some(missing) = folder.filter(|folder| !folder.exists()) {
        folder = missing.parent();
    }
    let writable = folder.is_some_and(&may_write) && real.as_deref().is_none_or(&may_write);
    match (writable, nixos) {
        (true, _) => Access::Writable,
        (false, true) => Access::Declared,
        (false, false) => Access::Protected,
    }
}

fn may_write(path: &Path) -> bool {
    rustix::fs::access(path, rustix::fs::Access::WRITE_OK).is_ok()
}

/// The paths with the system's file as the one that is written.
fn system_only(system: &Path) -> Paths {
    Paths {
        system: PathBuf::new(),
        user: Some(system.to_owned()),
        style: None,
        niri: None,
        state: None,
    }
}

/// The sessions there are, as the ids the config names and what to call them.
fn sessions() -> Vec<(String, String)> {
    let data = std::env::var("XDG_DATA_DIRS").unwrap_or_default();
    let directories = data
        .split(':')
        .chain([
            "/run/current-system/sw/share",
            "/usr/local/share",
            "/usr/share",
        ])
        .filter(|base| Path::new(base).is_absolute())
        .map(|base| Path::new(base).join("wayland-sessions"));
    // halfling is what an empty value stands for.
    let mut found = vec![(String::new(), "halfling".to_owned())];
    for directory in directories {
        let Ok(files) = std::fs::read_dir(directory) else {
            continue;
        };
        for file in files.flatten() {
            let path = file.path();
            let (Some(id), Some("desktop")) = (
                path.file_stem().and_then(|stem| stem.to_str()),
                path.extension().and_then(|end| end.to_str()),
            ) else {
                continue;
            };
            if id == "halfling" || found.iter().any(|(known, _)| known == id) {
                continue;
            }
            let name = std::fs::read_to_string(&path)
                .ok()
                .and_then(|text| {
                    text.lines()
                        .find_map(|line| line.strip_prefix("Name=").map(str::to_owned))
                })
                .unwrap_or_else(|| id.to_owned());
            found.push((id.to_owned(), name));
        }
    }
    found[1..].sort_by(|a, b| a.1.cmp(&b.1));
    found
}

const CLOCKS: [(&str, &str); 2] = [("%H:%M", "24-hour"), ("%-I:%M %p", "12-hour")];
const SCHEMES: [(&str, &str); 3] = [("dark", "Dark"), ("light", "Light"), ("system", "System")];

/// Which of [`CLOCKS`] a format is, as the login screen takes it.
fn clock_of(format: &str) -> usize {
    let twelve = ["%I", "%-I", "%l", "%r", "%p", "%P"]
        .iter()
        .any(|code| format.contains(code));
    usize::from(twelve)
}

struct Rows {
    list: adw::SwitchRow,
    session: adw::ComboRow,
    sessions: Vec<String>,
    wallpaper: adw::SwitchRow,
    logo: adw::SwitchRow,
    clock: adw::ComboRow,
    scheme: adw::ComboRow,
    accent: adw::ActionRow,
    swatch: swatches::Shown,
    font: adw::ActionRow,
    layout: adw::ActionRow,
    /// Set while the rows are filled, so that filling writes nothing.
    filling: Cell<bool>,
}

impl Rows {
    fn fill(&self, config: &Config) {
        self.filling.set(true);
        self.list.set_active(config.greeter.show_user_list);
        let session = self
            .sessions
            .iter()
            .position(|id| *id == config.greeter.default_session);
        // One that is not installed is shown as halfling, which is what the
        // login screen then offers.
        self.session.set_selected(session.unwrap_or(0) as u32);
        self.wallpaper
            .set_active(config.wallpaper.enabled && config.wallpaper.use_on_login);
        self.wallpaper.set_sensitive(config.wallpaper.enabled);
        self.logo.set_active(config.greeter.show_logo);
        self.clock
            .set_selected(clock_of(&config.bar.clock.format) as u32);
        let scheme = format!("{:?}", config.appearance.color_scheme).to_lowercase();
        let at = SCHEMES.iter().position(|(value, _)| *value == scheme);
        self.scheme.set_selected(at.unwrap_or(0) as u32);
        self.swatch.show(config.appearance.accent);
        self.font.set_subtitle(&config.appearance.font);
        let layout = &config.niri.input.keyboard.layout;
        self.layout.set_subtitle(layout);
        self.filling.set(false);
    }
}

fn switch(title: &str, subtitle: &str) -> adw::SwitchRow {
    let row = adw::SwitchRow::new();
    row.set_use_markup(false);
    row.set_title(title);
    row.set_subtitle(subtitle);
    row
}

fn combo(title: &str, subtitle: &str, items: &[&str]) -> adw::ComboRow {
    let row = adw::ComboRow::new();
    row.set_use_markup(false);
    row.set_title(title);
    row.set_subtitle(subtitle);
    row.set_model(Some(&gtk::StringList::new(items)));
    row
}

fn value(title: &str) -> adw::ActionRow {
    let row = adw::ActionRow::new();
    row.set_use_markup(false);
    row.set_title(title);
    row.set_subtitle_selectable(true);
    row
}

pub fn build(store: &Rc<Store>) -> View {
    let page = adw::PreferencesPage::new();
    let system = store.paths().system.clone();
    let login = login_manager(Path::new("/"));
    let may = access(&system, Path::new("/etc/NIXOS").exists(), may_write);

    let about = adw::PreferencesGroup::new();
    let state = adw::ActionRow::new();
    state.set_use_markup(false);
    let (title, subtitle) = match (&login, may) {
        (Login::NotSetUp, _) => (
            "halfling's login screen is not set up",
            "No login manager is enabled on this computer".to_owned(),
        ),
        (Login::Other(name), _) => (
            "Another program is the login screen",
            format!("{name}. Nothing here applies to it"),
        ),
        (Login::Ours, Access::Declared) => (
            "Set by the system configuration",
            "Change them in programs.halfling.settings".to_owned(),
        ),
        (Login::Ours, Access::Protected) => (
            "Set for the whole system",
            format!("Only an administrator can change {}", system.display()),
        ),
        (Login::Ours, Access::Writable) => (
            "For everyone on this computer",
            format!(
                "Saved in {} and shown from the next login screen on",
                system.display()
            ),
        ),
    };
    state.set_title(title);
    state.set_subtitle(&subtitle);
    about.add(&state);
    page.add(&about);
    let mut view = View::new(&page);
    view.no_reset = true;
    if login != Login::Ours {
        return view;
    }

    let found = sessions();
    let names: Vec<&str> = found.iter().map(|(_, name)| name.as_str()).collect();
    let rows = Rc::new(Rows {
        list: switch("List of users", "Otherwise the name is typed"),
        session: combo(
            "Session offered first",
            "Until someone picks another",
            &names,
        ),
        sessions: found.iter().map(|(id, _)| id.clone()).collect(),
        wallpaper: switch(
            "halfling wallpaper",
            "Blurred, behind the login screen, whoever is chosen",
        ),
        logo: switch("halfling logo", "Without the wallpaper, which has its own"),
        clock: combo(
            "Clock",
            "Also the bar's, for users who set none",
            &CLOCKS.map(|(_, name)| name),
        ),
        scheme: combo(
            "Style",
            "Also for users who choose none",
            &SCHEMES.map(|(_, name)| name),
        ),
        accent: value("Accent color, unless the chosen user has one"),
        swatch: swatches::Shown::new(),
        font: value("Font"),
        layout: value("Keyboard layout"),
        filling: Cell::new(true),
    });
    let group = adw::PreferencesGroup::new();
    group.set_title("Login screen");
    group.add(&rows.list);
    group.add(&rows.session);
    group.add(&rows.wallpaper);
    group.add(&rows.logo);
    group.add(&rows.clock);
    page.add(&group);
    let looks = adw::PreferencesGroup::new();
    looks.set_title("Its look and keys");
    looks.add(&rows.scheme);
    rows.accent.add_suffix(&rows.swatch.widget);
    looks.add(&rows.accent);
    looks.add(&rows.font);
    looks.add(&rows.layout);
    page.add(&looks);
    if may != Access::Writable {
        for row in [
            rows.list.upcast_ref::<gtk::Widget>(),
            rows.session.upcast_ref(),
            rows.logo.upcast_ref(),
            rows.clock.upcast_ref(),
            rows.scheme.upcast_ref(),
        ] {
            row.set_sensitive(false);
        }
    }

    let fill = {
        let (rows, system) = (rows.clone(), system.clone());
        Rc::new(move || {
            rows.fill(&halfling_config::load(&system_only(&system)).config);
            // Filling sets this one's itself.
            if may != Access::Writable {
                rows.wallpaper.set_sensitive(false);
            }
        })
    };
    fill();

    // Writes, then shows what the file now says.
    let write = {
        let (state, fill, rows) = (state.clone(), fill.clone(), Rc::downgrade(&rows));
        Rc::new(move |key: &[&str], value: Scalar| {
            if rows.upgrade().is_none_or(|rows| rows.filling.get()) {
                return;
            }
            let written = edit::apply(
                &system_only(&system),
                &[Edit::set(key.iter().copied(), value)],
            );
            match written {
                Ok(_) => state.set_subtitle("Saved. It shows at the next login screen"),
                Err(error) => state.set_subtitle(&format!("Not saved: {error}")),
            }
            let fill = fill.clone();
            // Not from inside the row that is telling of its change.
            gtk::glib::idle_add_local_once(move || fill());
        })
    };
    let to = write.clone();
    rows.list.connect_active_notify(move |row| {
        to(
            &["greeter", "show_user_list"],
            Scalar::Bool(row.is_active()),
        );
    });
    let to = write.clone();
    rows.wallpaper.connect_active_notify(move |row| {
        to(
            &["wallpaper", "use_on_login"],
            Scalar::Bool(row.is_active()),
        );
    });
    let to = write.clone();
    rows.logo.connect_active_notify(move |row| {
        to(&["greeter", "show_logo"], Scalar::Bool(row.is_active()));
    });
    let (to, ids) = (write.clone(), rows.sessions.clone());
    rows.session.connect_selected_notify(move |row| {
        if let Some(id) = ids.get(row.selected() as usize) {
            to(&["greeter", "default_session"], Scalar::Text(id.clone()));
        }
    });
    let to = write.clone();
    rows.clock.connect_selected_notify(move |row| {
        if let Some((format, _)) = CLOCKS.get(row.selected() as usize) {
            to(&["bar", "clock", "format"], Scalar::Text((*format).into()));
        }
    });
    let to = write;
    rows.scheme.connect_selected_notify(move |row| {
        if let Some((value, _)) = SCHEMES.get(row.selected() as usize) {
            to(
                &["appearance", "color_scheme"],
                Scalar::Text((*value).into()),
            );
        }
    });

    view.also_apply(move || fill());
    view.keep(rows);
    view
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;

    use super::*;

    struct Root(PathBuf);

    impl Root {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("halfling-login-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn write(&self, at: &str, text: &str) {
            let path = self.0.join(at);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }

        fn manager(&self, unit: &str, text: &str) {
            self.write(&format!("lib/{unit}"), text);
            let link = self.0.join("etc/systemd/system/display-manager.service");
            fs::create_dir_all(link.parent().unwrap()).unwrap();
            let _ = fs::remove_file(&link);
            symlink(format!("../../../lib/{unit}"), link).unwrap();
        }
    }

    impl Drop for Root {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_login_screen_is_found_from_the_units() {
        let root = Root::new("manager");
        assert_eq!(login_manager(&root.0), Login::NotSetUp);
        root.manager("gdm.service", "");
        assert_eq!(login_manager(&root.0), Login::Other("gdm".into()));
        // NixOS names the config on the command line.
        root.manager(
            "greetd.service",
            "[Service]\nExecStart=/bin/greetd --config /s/greetd.toml\n",
        );
        assert!(matches!(login_manager(&root.0), Login::Other(_)));
        root.write("s/greetd.toml", "command = \"/p/halfling-greeter-session\"");
        assert_eq!(login_manager(&root.0), Login::Ours);
        root.manager("greetd.service", "[Service]\nExecStart=/usr/bin/greetd\n");
        root.write("etc/greetd/config.toml", "command = \"agreety\"");
        assert!(matches!(login_manager(&root.0), Login::Other(_)));
    }

    #[test]
    fn a_file_that_cannot_be_written_says_who_can() {
        let root = Root::new("access");
        let file = root.0.join("etc/halfling/config.toml");
        // Not there yet: the folder that would be made decides.
        assert_eq!(access(&file, false, |_| true), Access::Writable);
        assert_eq!(access(&file, false, |_| false), Access::Protected);
        assert_eq!(access(&file, true, |_| false), Access::Declared);
        root.write("etc/halfling/config.toml", "");
        let folder = file.parent().unwrap().to_owned();
        assert_eq!(access(&file, false, |p| p == folder), Access::Protected);
        assert_eq!(access(&file, false, may_write), Access::Writable);
    }

    #[test]
    fn what_is_written_reaches_the_system_file_alone() {
        let root = Root::new("write");
        let file = root.0.join("config.toml");
        root.write("config.toml", "# kept\n[greeter]\nshow_user_list = true\n");
        let paths = system_only(&file);
        edit::apply(
            &paths,
            &[
                Edit::set(["greeter", "show_user_list"], Scalar::Bool(false)),
                Edit::set(["bar", "clock", "format"], Scalar::Text("%-I:%M %p".into())),
            ],
        )
        .unwrap();
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.starts_with("# kept\n"), "{text}");
        let config = halfling_config::load(&paths).config;
        assert!(!config.greeter.show_user_list);
        assert_eq!(clock_of(&config.bar.clock.format), 1);
    }
}
