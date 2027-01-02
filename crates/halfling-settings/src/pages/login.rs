//! What the login screen shows. It runs as a user of its own and reads the
//! system's config files alone, so these are everyone's. They are kept in
//! `/var/lib/halfling/config.toml`, the last system layer, on every OS. Where
//! the person may not write that file, the rows wait for "Unlock…", which asks
//! polkit for an administrator and then has a small program of halfling's own
//! write the few keys (`halfling-login-helper`).

use std::cell::Cell;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use halfling_config::edit;
use halfling_config::{Config, Paths};
use halfling_login_helper::Setting;

use super::View;
use crate::store::Store;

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
    /// Only an administrator may.
    Protected,
}

/// `may_write` answers for the person.
pub fn access(file: &Path, may_write: impl Fn(&Path) -> bool) -> Access {
    let real = std::fs::canonicalize(file).ok();
    // Writing puts a new file in the old one's place: the folder decides too.
    let mut folder = real.as_deref().unwrap_or(file).parent();
    while let Some(missing) = folder.filter(|folder| !folder.exists()) {
        folder = missing.parent();
    }
    let writable = folder.is_some_and(&may_write) && real.as_deref().is_none_or(&may_write);
    if writable {
        Access::Writable
    } else {
        Access::Protected
    }
}

/// The program that writes as an administrator, if this install has it. It
/// lies beside the program that is running: `libexec` in a Nix package, the
/// package's own folder elsewhere.
fn helper() -> Option<PathBuf> {
    helper_named("halfling-login-helper")
}

/// A program of halfling's that runs as root, by its name.
pub(super) fn helper_named(name: &str) -> Option<PathBuf> {
    let exe = std::fs::canonicalize(std::env::current_exe().ok()?).ok()?;
    let prefix = exe.parent()?.parent()?;
    ["libexec", "lib/halfling"]
        .iter()
        .map(|folder| prefix.join(folder).join(name))
        .find(|path| path.is_file())
}

/// Runs the helper as root through pkexec, which asks for the administrator's
/// password. Says what went wrong, or nothing if the person just gave up.
async fn as_administrator(helper: &Path, settings: &[Setting]) -> Result<(), Option<String>> {
    let arguments = settings.iter().map(|s| s.argument().into()).collect();
    pkexec(helper, arguments).await
}

/// [`as_administrator`] for any helper and its arguments.
pub(super) async fn pkexec(helper: &Path, arguments: Vec<OsString>) -> Result<(), Option<String>> {
    let mut command: Vec<OsString> = vec!["pkexec".into(), helper.into()];
    command.extend(arguments);
    let command: Vec<&std::ffi::OsStr> = command.iter().map(OsString::as_os_str).collect();
    let process = gio::Subprocess::newv(&command, gio::SubprocessFlags::STDERR_PIPE)
        .map_err(|error| Some(error.to_string()))?;
    let (_, errors) = process
        .communicate_utf8_future(None)
        .await
        .map_err(|error| Some(error.to_string()))?;
    match process.exit_status() {
        0 => Ok(()),
        // pkexec: 126 is a dialog that was closed, 127 a refusal.
        126 => Err(None),
        127 => Err(Some("Not allowed".into())),
        _ => Err(Some(
            errors
                .map(|text| text.trim().to_owned())
                .filter(|text| !text.is_empty())
                .unwrap_or_else(|| "The change failed".into()),
        )),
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

struct Rows {
    list: adw::SwitchRow,
    session: adw::ComboRow,
    sessions: Vec<String>,
    wallpaper: adw::SwitchRow,
    logo: adw::SwitchRow,
    /// Whether the rows may be changed: the file is writable, or an
    /// administrator has been asked.
    open: Cell<bool>,
    /// Whether there is a wallpaper at all.
    has_wallpaper: Cell<bool>,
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
        self.wallpaper.set_active(config.wallpaper.use_on_login);
        self.logo.set_active(config.greeter.show_logo);
        self.has_wallpaper.set(true);
        self.filling.set(false);
        self.allow();
    }

    /// Makes the rows changeable, or not, as `open` says.
    fn allow(&self) {
        let open = self.open.get();
        self.list.set_sensitive(open);
        self.session.set_sensitive(open);
        self.logo.set_sensitive(open);
        // Without a wallpaper at all there is nothing to switch.
        self.wallpaper
            .set_sensitive(open && self.has_wallpaper.get());
    }
}

fn switch(title: &str, subtitle: &str) -> adw::SwitchRow {
    let row = adw::SwitchRow::new();
    row.set_use_markup(false);
    row.set_title(title);
    if !subtitle.is_empty() {
        row.set_subtitle(subtitle);
    }
    row
}

/// Adds the login screen's group to `page`, the lower part of "Lock and login".
pub fn add(page: &adw::PreferencesPage, view: &mut View, store: &Rc<Store>) {
    // What is shown is all the system's layers; what is written is the last.
    let shown = Paths {
        user: None,
        ..store.paths().clone()
    };
    let system = shown.local().unwrap_or_else(|| shown.system.clone());
    let login = login_manager(Path::new("/"));
    let may = access(&system, may_write);

    let (title, subtitle) = match &login {
        Login::NotSetUp => (
            "halfling's login screen is not set up",
            "No login manager is enabled on this computer".to_owned(),
        ),
        Login::Other(name) => (
            "Another program is the login screen",
            format!("{name}. Nothing here applies to it"),
        ),
        Login::Ours => ("", String::new()),
    };
    if login != Login::Ours {
        let about = adw::PreferencesGroup::new();
        about.set_title("Login screen");
        let state = adw::ActionRow::new();
        state.set_use_markup(false);
        state.set_title(title);
        state.set_subtitle(&subtitle);
        about.add(&state);
        page.add(&about);
    }
    if login != Login::Ours {
        return;
    }

    let found = sessions();
    let names: Vec<&str> = found.iter().map(|(_, name)| name.as_str()).collect();
    let session = adw::ComboRow::new();
    session.set_use_markup(false);
    session.set_title("Session offered first");
    session.set_model(Some(&gtk::StringList::new(&names)));
    let rows = Rc::new(Rows {
        list: switch("Show a list of users", ""),
        session,
        sessions: found.iter().map(|(id, _)| id.clone()).collect(),
        wallpaper: switch("Show the wallpaper", "Blurred, behind everything"),
        logo: switch("Show the logo", "Only without the wallpaper"),
        open: Cell::new(may == Access::Writable),
        has_wallpaper: Cell::new(true),
        filling: Cell::new(true),
    });
    let group = adw::PreferencesGroup::new();
    group.set_title("Login screen");
    group.add(&rows.list);
    group.add(&rows.session);
    group.add(&rows.wallpaper);
    group.add(&rows.logo);
    page.add(&group);

    // Where the file is only an administrator's, and this install has the
    // helper that writes it as one.
    let helper = (may == Access::Protected && shown.local().is_some())
        .then(helper)
        .flatten();

    let fill = {
        let rows = rows.clone();
        Rc::new(move || rows.fill(&halfling_config::load(&shown).config))
    };
    fill();

    if let Some(helper) = helper.clone() {
        let unlock = gtk::Button::with_label("Unlock…");
        unlock.set_valign(gtk::Align::Center);
        group.set_header_suffix(Some(&unlock));
        let (group, rows, fill) = (group.clone(), rows.clone(), fill.clone());
        unlock.connect_clicked(move |button| {
            let (button, group, rows, fill, helper) = (
                button.clone(),
                group.clone(),
                rows.clone(),
                fill.clone(),
                helper.clone(),
            );
            button.set_sensitive(false);
            glib::spawn_future_local(async move {
                // No settings: it only asks whether this person may.
                match as_administrator(&helper, &[]).await {
                    Ok(()) => {
                        group.set_description(None);
                        button.set_visible(false);
                        rows.open.set(true);
                        rows.allow();
                    }
                    Err(problem) => {
                        button.set_sensitive(true);
                        if let Some(problem) = problem {
                            group.set_description(Some(&problem));
                        }
                    }
                }
                fill();
            });
        });
    }

    // Writes, then shows what the file now says.
    let write = {
        let (fill, group, rows) = (fill.clone(), group.clone(), Rc::downgrade(&rows));
        Rc::new(move |setting: Setting| {
            let Some(rows) = rows.upgrade() else { return };
            if rows.filling.get() || !rows.open.get() {
                return;
            }
            let (fill, group, system, helper) =
                (fill.clone(), group.clone(), system.clone(), helper.clone());
            glib::spawn_future_local(async move {
                let written = match (may, helper) {
                    (Access::Writable, _) => {
                        edit::apply(&system_only(&system), std::slice::from_ref(&setting.edit()))
                            .map(|_| ())
                            .map_err(|error| Some(error.to_string()))
                    }
                    (_, Some(helper)) => as_administrator(&helper, &[setting]).await,
                    _ => Err(None),
                };
                match written {
                    Ok(()) => group.set_description(None),
                    Err(Some(problem)) => {
                        group.set_description(Some(&format!("Not saved. {problem}")));
                    }
                    Err(None) => {}
                }
                fill();
            });
        })
    };
    let to = write.clone();
    rows.list
        .connect_active_notify(move |row| to(Setting::ShowUserList(row.is_active())));
    let to = write.clone();
    rows.wallpaper
        .connect_active_notify(move |row| to(Setting::WallpaperOnLogin(row.is_active())));
    let to = write.clone();
    rows.logo
        .connect_active_notify(move |row| to(Setting::ShowLogo(row.is_active())));
    let (to, ids) = (write, rows.sessions.clone());
    rows.session.connect_selected_notify(move |row| {
        if let Some(id) = ids.get(row.selected() as usize) {
            to(Setting::DefaultSession(id.clone()));
        }
    });

    view.also_apply(move || fill());
    view.keep(rows);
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
        assert_eq!(access(&file, |_| true), Access::Writable);
        assert_eq!(access(&file, |_| false), Access::Protected);
        root.write("etc/halfling/config.toml", "");
        let folder = file.parent().unwrap().to_owned();
        assert_eq!(access(&file, |p| p == folder), Access::Protected);
        assert_eq!(access(&file, may_write), Access::Writable);
    }

    #[test]
    fn what_is_written_reaches_the_system_file_alone() {
        let root = Root::new("write");
        let file = root.0.join("config.toml");
        root.write("config.toml", "# kept\n[greeter]\nshow_user_list = true\n");
        let paths = system_only(&file);
        edit::apply(&paths, &[Setting::ShowUserList(false).edit()]).unwrap();
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.starts_with("# kept\n"), "{text}");
        assert!(!halfling_config::load(&paths).config.greeter.show_user_list);
    }
}
