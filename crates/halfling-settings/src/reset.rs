//! "Reset this page to defaults": takes the page's keys out of the user file,
//! after asking, and offers to put the file back.

use std::rc::Rc;

use adw::prelude::*;
use halfling_config::Paths;
use halfling_config::edit::{self, Edit, Saved};
use halfling_ipc::SettingsPage;

use crate::pages::{self, title};
use crate::settle;
use crate::store::Store;

/// Whether the user file says anything at `key`.
fn says(table: &toml::Table, key: &[&str]) -> bool {
    match key {
        [] => false,
        [last] => table.contains_key(*last),
        [part, rest @ ..] => table
            .get(*part)
            .and_then(toml::Value::as_table)
            .is_some_and(|table| says(table, rest)),
    }
}

/// What resetting `page` would take out of the user file.
pub fn edits(paths: &Paths, page: SettingsPage) -> Vec<Edit> {
    let user = paths
        .user
        .as_deref()
        .and_then(|file| std::fs::read_to_string(file).ok())
        .and_then(|text| text.parse::<toml::Table>().ok())
        .unwrap_or_default();
    pages::reset_keys(page)
        .into_iter()
        .filter(|key| says(&user, key))
        .map(Edit::unset)
        .collect()
}

/// Takes the page's keys out. `None` if there was nothing to take.
pub fn reset(store: &Store, page: SettingsPage) -> Result<Option<Saved>, String> {
    let edits = edits(store.paths(), page);
    if edits.is_empty() {
        return Ok(None);
    }
    let prepared = edit::prepare(store.paths(), &edits).map_err(|error| error.to_string())?;
    prepared.commit().map_err(|error| error.to_string())?;
    store.refresh();
    store.generate();
    Ok(Some(prepared.saved().clone()))
}

pub fn undo(store: &Store, saved: &Saved) -> Result<(), String> {
    edit::restore(saved).map_err(|error| error.to_string())?;
    store.refresh();
    store.generate();
    Ok(())
}

fn toast(toasts: &adw::ToastOverlay, text: &str) -> adw::Toast {
    let toast = adw::Toast::new(&gtk::glib::markup_escape_text(text));
    toasts.add_toast(toast.clone());
    toast
}

pub fn ask(
    parent: &adw::ApplicationWindow,
    store: &Rc<Store>,
    page: SettingsPage,
    toasts: &adw::ToastOverlay,
    changed: impl Fn() + 'static,
) {
    settle::flush();
    let name = title(page).0;
    let dialog = adw::AlertDialog::new(
        Some(&format!("Reset {name}?")),
        Some("What you have set on this page is removed. The system's settings and user.kdl stay."),
    );
    dialog.add_response("cancel", "Cancel");
    dialog.add_response("reset", "Reset");
    dialog.set_response_appearance("reset", adw::ResponseAppearance::Destructive);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    pages::focus_first(&dialog, "Cancel");
    let (store, toasts, changed) = (store.clone(), toasts.clone(), Rc::new(changed));
    dialog.connect_response(Some("reset"), move |_, _| match reset(&store, page) {
        Ok(None) => {
            toast(&toasts, "This page already has its defaults");
        }
        Ok(Some(saved)) => {
            changed();
            let done = toast(&toasts, &format!("{name} was reset"));
            done.set_button_label(Some("Undo"));
            done.set_timeout(10);
            let (store, toasts, changed) = (store.clone(), toasts.clone(), changed.clone());
            done.connect_button_clicked(move |_| match undo(&store, &saved) {
                Ok(()) => changed(),
                Err(error) => {
                    toast(&toasts, &format!("Not undone: {error}"));
                }
            });
        }
        Err(error) => {
            toast(&toasts, &format!("Not reset: {error}"));
        }
    });
    dialog.present(Some(parent));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn paths(name: &str, user: &str) -> (PathBuf, Paths) {
        let dir =
            std::env::temp_dir().join(format!("halfling-reset-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("user.toml"), user).unwrap();
        let paths = Paths {
            system: dir.join("system.toml"),
            user: Some(dir.join("user.toml")),
            style: None,
            niri: None,
            state: None,
        };
        (dir, paths)
    }

    #[test]
    fn a_reset_takes_the_pages_keys_alone_and_can_be_undone() {
        let text = "# mine\n[bar]\nsize = 40\nstart = [\"clock\"]\n\n[launcher]\nmax_results = 7\n";
        let (dir, paths) = paths("bar", text);
        let store = Store::new(paths);
        let saved = reset(&store, SettingsPage::Bar).unwrap().unwrap();
        let config = store.loaded().config.clone();
        assert_eq!(config.bar, halfling_config::Config::default().bar);
        assert_eq!(config.launcher.max_results, 7);
        assert!(reset(&store, SettingsPage::Bar).unwrap().is_none());
        undo(&store, &saved).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("user.toml")).unwrap(),
            text
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_login_screen_is_not_reset_from_the_user_file() {
        let text = "[lock]\nface_max_attempts = 4\n\n[greeter]\nshow_logo = false\n";
        let (dir, paths) = paths("lock", text);
        let store = Store::new(paths);
        reset(&store, SettingsPage::Lock).unwrap().unwrap();
        let left = std::fs::read_to_string(dir.join("user.toml")).unwrap();
        assert!(!left.contains("face_max_attempts"), "{left}");
        assert!(left.contains("show_logo = false"), "{left}");
        // With only those left, there is nothing to reset.
        assert!(reset(&store, SettingsPage::Lock).unwrap().is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn whole_tables_are_reset_and_a_later_change_is_not_undone_over() {
        let text = "[niri.binds]\n\"Mod+T\" = { disabled = true }\n";
        let (dir, paths) = paths("binds", text);
        let store = Store::new(paths);
        let saved = reset(&store, SettingsPage::Shortcuts).unwrap().unwrap();
        assert_eq!(
            store.loaded().config.niri.binds,
            halfling_config::niri::Niri::default().binds
        );
        store
            .write(&["bar", "size"], halfling_config::edit::Scalar::Int(41))
            .unwrap();
        undo(&store, &saved).unwrap();
        assert!(store.loaded().config.niri.binds["Mod+T"].disabled);
        assert_eq!(store.loaded().config.bar.size, 41);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
