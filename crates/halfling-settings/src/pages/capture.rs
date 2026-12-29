//! Screen capture: where screenshots go, what they are called, and the keys.

use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use halfling_config::capture::Dirs;
use halfling_config::edit::Scalar;
use halfling_config::{Capture, Config};

use crate::bind::{Group, Kind, Setting};
use crate::store::Store;

const DIRECTORY: &[&str] = &["capture", "directory"];

pub const SETTINGS: &[Setting] = &[
    Setting {
        key: DIRECTORY,
        title: "Folder",
        subtitle: "Empty is Screenshots in your Pictures folder",
        kind: Kind::Text {
            get: |config| config.capture.directory.clone(),
        },
    },
    Setting {
        key: &["capture", "filename"],
        title: "File Name",
        subtitle: "A strftime pattern; .png is added",
        kind: Kind::Text {
            get: |config| config.capture.filename.clone(),
        },
    },
];

/// As the shell's generated config binds them.
const KEYS: [(&str, &str); 4] = [
    ("Open the Toolbar", "Print"),
    ("Capture the Screen", "Ctrl+Print"),
    ("Capture the Window", "Alt+Print"),
    ("Capture a Region", "Shift+Print"),
];

/// What a file taken now would be called, or why the pattern is no good.
fn example(pattern: &str) -> String {
    if pattern.trim().is_empty() || !halfling_config::strftime::is_valid(pattern) {
        return "Not a valid pattern".into();
    }
    let capture = Capture {
        filename: pattern.to_owned(),
        ..Capture::default()
    };
    capture.file_name(&chrono::Local::now())
}

/// Where pictures go by the config.
fn folder(config: &Config) -> String {
    config
        .capture
        .directory(&Dirs::from_env())
        .map_or_else(|| "Nowhere".into(), |dir| dir.display().to_string())
}

pub struct Page {
    pub widget: adw::PreferencesPage,
    store: Rc<Store>,
    /// Says that the user's own niri file decides.
    overridden: adw::PreferencesGroup,
    override_row: adw::ActionRow,
    folder_row: adw::ActionRow,
    group: Rc<Group>,
}

impl Page {
    pub fn group(&self) -> Rc<Group> {
        self.group.clone()
    }

    /// Looks at `user.kdl` again, and at the folder.
    pub fn refresh(&self) {
        let users = self
            .store
            .paths()
            .niri
            .as_deref()
            .and_then(halfling_niri::user_screenshot_path);
        if let Some(path) = &users {
            let says = path.as_deref().unwrap_or("null: nothing is saved");
            self.override_row
                .set_subtitle(&glib::markup_escape_text(says));
        }
        self.overridden.set_visible(users.is_some());
        let folder = folder(&self.store.loaded().config);
        self.folder_row
            .set_subtitle(&glib::markup_escape_text(&folder));
    }
}

fn property_row(title: &str) -> adw::ActionRow {
    let row = adw::ActionRow::new();
    row.set_title(title);
    row.add_css_class("property");
    row
}

pub fn build(store: &Rc<Store>, written: Rc<dyn Fn()>) -> Page {
    let group = Group::new(store, "", written);
    let folder_entry = group.add(SETTINGS[0]).downcast::<adw::EntryRow>().ok();
    let name_entry = group.add(SETTINGS[1]).downcast::<adw::EntryRow>().ok();

    let folder_row = property_row("Screenshots Are Saved In");
    group.widget.add(&folder_row);
    let example_row = property_row("Example");
    group.widget.add(&example_row);
    if let Some(entry) = &name_entry {
        let show = {
            let row = example_row.clone();
            move |text: &str| row.set_subtitle(&glib::markup_escape_text(&example(text)))
        };
        show(&entry.text());
        entry.connect_changed(move |entry| show(&entry.text()));
    }

    if let Some(entry) = &folder_entry {
        let choose = gtk::Button::from_icon_name("folder-open-symbolic");
        choose.set_valign(gtk::Align::Center);
        choose.add_css_class("flat");
        choose.set_tooltip_text(Some("Choose a Folder"));
        choose.update_property(&[gtk::accessible::Property::Label("Choose a Folder")]);
        entry.add_suffix(&choose);
        let target = Rc::downgrade(&group);
        choose.connect_clicked(move |button| {
            let dialog = gtk::FileDialog::builder()
                .title("Screenshot Folder")
                .modal(true)
                .build();
            let window = button.root().and_downcast::<gtk::Window>();
            let target = target.clone();
            // A window of its own over this one, which is a normal window.
            dialog.select_folder(window.as_ref(), gio::Cancellable::NONE, move |chosen| {
                let path = chosen.ok().and_then(|folder| folder.path());
                if let (Some(group), Some(path)) = (target.upgrade(), path)
                    && let Some(path) = path.to_str()
                {
                    group.choose(DIRECTORY, Scalar::Text(path.to_owned()));
                }
            });
        });
    }

    let overridden = adw::PreferencesGroup::new();
    let override_row = property_row("user.kdl Sets screenshot-path, Which Wins");
    override_row.add_css_class("warning");
    overridden.add(&override_row);

    let keys = adw::PreferencesGroup::new();
    keys.set_title("Keys");
    keys.set_description(Some("Change them in niri's config"));
    for (what, key) in KEYS {
        let row = adw::ActionRow::new();
        row.set_title(what);
        let label = gtk::Label::new(Some(key));
        label.add_css_class("dim-label");
        row.add_suffix(&label);
        row.update_property(&[gtk::accessible::Property::Label(&format!("{what}: {key}"))]);
        keys.add(&row);
    }

    let widget = adw::PreferencesPage::new();
    widget.add(&overridden);
    widget.add(&group.widget);
    widget.add(&keys);
    let page = Page {
        widget,
        store: store.clone(),
        overridden,
        override_row,
        folder_row,
        group,
    };
    page.refresh();
    page
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_example_is_a_file_name() {
        assert_eq!(example("a/%%b"), "a-%b.png");
        assert_eq!(example("%Q"), "Not a valid pattern");
        assert_eq!(example(""), "Not a valid pattern");
    }
}
