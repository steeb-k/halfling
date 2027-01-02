//! Screen capture: where screenshots and recordings go, what they are called,
//! how they are recorded, and the keys.

use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use halfling_config::RECORDING_LIMITS;
use halfling_config::capture::Dirs;
use halfling_config::edit::Scalar;
use halfling_config::shortcuts::{Action, Binds};
use halfling_config::{Capture, Config};
use halfling_niri::Niri;

use crate::bind::{Choice, Group, Kind, Options, Setting};
use crate::store::Store;

/// Where pictures, or recordings, go by the config.
fn folder(config: &Config, video: bool) -> String {
    let dirs = Dirs::from_env();
    let dir = if video {
        config.capture.video_directory(&dirs)
    } else {
        config.capture.directory(&dirs)
    };
    dir.map_or_else(String::new, |dir| dir.display().to_string())
}

fn longest() -> Vec<Choice> {
    RECORDING_LIMITS
        .iter()
        .map(|&minutes| {
            let label = match minutes {
                0 => "No limit".to_owned(),
                60 => "1 hour".to_owned(),
                minutes if minutes % 60 == 0 => format!("{} hours", minutes / 60),
                minutes => format!("{minutes} minutes"),
            };
            Choice::number(minutes.into(), label)
        })
        .collect()
}

pub const SETTINGS: &[Setting] = &[
    Setting {
        key: &["capture", "directory"],
        title: "Save screenshots in",
        subtitle: "",
        kind: Kind::Folder {
            get: |config| folder(config, false),
        },
    },
    Setting {
        key: &["capture", "filename"],
        title: "File name",
        subtitle: "",
        kind: Kind::Text {
            get: |config| config.capture.filename.clone(),
        },
    },
    Setting {
        key: &["capture", "video_directory"],
        title: "Save recordings in",
        subtitle: "",
        kind: Kind::Folder {
            get: |config| folder(config, true),
        },
    },
    Setting {
        key: &["capture", "video_filename"],
        title: "File name",
        subtitle: "",
        kind: Kind::Text {
            get: |config| config.capture.video_filename.clone(),
        },
    },
    Setting {
        key: &["capture", "video_format"],
        title: "Format",
        subtitle: "",
        kind: Kind::Choice {
            options: Options::Fixed(&[("mp4", "MP4"), ("webm", "WebM")]),
            get: |config| config.capture.video_format.extension().to_owned(),
        },
    },
    Setting {
        key: &["capture", "frame_rate"],
        title: "Frame rate",
        subtitle: "",
        kind: Kind::Computed {
            choices: || {
                vec![
                    Choice::number(30, "30 frames a second"),
                    Choice::number(60, "60 frames a second"),
                ]
            },
            get: |config| Scalar::Int(config.capture.frame_rate.into()),
        },
    },
    Setting {
        key: &["capture", "max_minutes"],
        title: "Longest recording",
        subtitle: "",
        kind: Kind::Computed {
            choices: longest,
            get: |config| Scalar::Int(config.capture.max_minutes.into()),
        },
    },
    Setting {
        key: &["capture", "hide_notifications"],
        title: "Hide notifications while recording",
        subtitle: "",
        kind: Kind::Switch {
            get: |config| config.capture.hide_notifications,
        },
    },
    // Last: shown only with a niri that can leave the copy out.
    Setting {
        key: &["capture", "copy_to_clipboard"],
        title: "Copy to clipboard",
        subtitle: "",
        kind: Kind::Switch {
            get: |config| config.capture.copy_to_clipboard,
        },
    },
];

/// The ways of capturing, and what `halflingctl` is given for each.
const KEYS: [(&str, &str); 5] = [
    ("Open the toolbar", "capture"),
    ("Capture the screen", "capture screen"),
    ("Capture the window", "capture window"),
    ("Capture a region", "capture region"),
    ("Start or stop recording", "capture record toggle"),
];

/// The keys that run `halflingctl <args>`.
fn keys_of(binds: &Binds, args: &str) -> String {
    let command = format!("halflingctl {args}");
    let keys: Vec<_> = binds
        .iter()
        .filter(|(_, bind)| {
            !bind.disabled && Action::of(bind).command().as_deref() == Some(&command)
        })
        .map(|(key, _)| key.as_str())
        .collect();
    if keys.is_empty() {
        "No key".into()
    } else {
        keys.join("  ·  ")
    }
}

/// What a file taken now would be called, or why the pattern is no good.
fn example(pattern: &str, video: bool) -> String {
    if pattern.trim().is_empty() || !halfling_config::strftime::is_valid(pattern) {
        return "Not a valid pattern".into();
    }
    let now = chrono::Local::now();
    if video {
        let capture = Capture {
            video_filename: pattern.to_owned(),
            ..Capture::default()
        };
        format!(
            "{}.{}",
            capture.video_stem(&now),
            capture.video_format.extension()
        )
    } else {
        let capture = Capture {
            filename: pattern.to_owned(),
            ..Capture::default()
        };
        capture.file_name(&now)
    }
}

pub struct Page {
    pub widget: adw::PreferencesPage,
    store: Rc<Store>,
    /// A row for each way of capturing, and the command it stands for.
    key_rows: Vec<(adw::ActionRow, &'static str)>,
    /// Says that the user's own niri file decides.
    overridden: adw::PreferencesGroup,
    override_row: adw::ActionRow,
    copy_row: adw::PreferencesRow,
    group: Rc<Group>,
    recordings: Rc<Group>,
}

impl Page {
    pub fn groups(&self) -> [Rc<Group>; 2] {
        [self.group.clone(), self.recordings.clone()]
    }

    /// Looks at `user.kdl` again.
    pub fn refresh(&self) {
        let binds = self.store.loaded().config.niri.binds.clone();
        for (row, args) in &self.key_rows {
            row.set_subtitle(&keys_of(&binds, args));
        }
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
        let copy_row = self.copy_row.clone();
        glib::spawn_future_local(async move {
            let asked = gio::spawn_blocking(|| Niri::from_env().features()).await;
            let can = matches!(asked, Ok(Ok(features)) if features.copy_option);
            copy_row.set_visible(can);
        });
    }
}

fn property_row(title: &str) -> adw::ActionRow {
    let row = adw::ActionRow::new();
    row.set_title(title);
    row.add_css_class("property");
    row
}

/// A row under a file name that shows what the pattern makes.
fn add_example(group: &Rc<Group>, name: &adw::PreferencesRow, video: bool) {
    let row = property_row("Example");
    group.widget.add(&row);
    if let Ok(entry) = name.clone().downcast::<adw::EntryRow>() {
        let show = {
            let row = row.clone();
            move |text: &str| row.set_subtitle(&glib::markup_escape_text(&example(text, video)))
        };
        show(&entry.text());
        entry.connect_changed(move |entry| show(&entry.text()));
    }
}

pub fn build(store: &Rc<Store>, written: Rc<dyn Fn()>) -> Page {
    let group = Group::new(store, "Screenshots", written.clone());
    group.add(SETTINGS[0]);
    let name = group.add(SETTINGS[1]);
    add_example(&group, &name, false);
    let copy_row = group.add(SETTINGS[SETTINGS.len() - 1]);
    copy_row.set_visible(false);

    let recordings = Group::new(store, "Recordings", written);
    recordings.add(SETTINGS[2]);
    let name = recordings.add(SETTINGS[3]);
    add_example(&recordings, &name, true);
    for setting in &SETTINGS[4..SETTINGS.len() - 1] {
        recordings.add(*setting);
    }

    let overridden = adw::PreferencesGroup::new();
    let override_row = property_row("user.kdl sets screenshot-path, which wins");
    override_row.add_css_class("warning");
    overridden.add(&override_row);

    let keys = adw::PreferencesGroup::new();
    keys.set_title("Keys");
    keys.set_description(Some("Change them on the Shortcuts page"));
    let key_rows: Vec<_> = KEYS
        .iter()
        .map(|&(what, args)| {
            let row = adw::ActionRow::new();
            row.set_title(what);
            row.set_use_markup(false);
            keys.add(&row);
            (row, args)
        })
        .collect();

    let widget = adw::PreferencesPage::new();
    widget.add(&overridden);
    widget.add(&group.widget);
    widget.add(&recordings.widget);
    widget.add(&keys);
    let page = Page {
        widget,
        store: store.clone(),
        key_rows,
        overridden,
        override_row,
        copy_row,
        group,
        recordings,
    };
    page.refresh();
    page
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_example_is_a_file_name() {
        assert_eq!(example("a/%%b", false), "a-%b.png");
        assert_eq!(example("a/%%b", true), "a-%b.mp4");
        assert_eq!(example("%Q", false), "Not a valid pattern");
        assert_eq!(example("", true), "Not a valid pattern");
    }

    #[test]
    fn the_limits_are_named() {
        let names: Vec<_> = longest().into_iter().map(|choice| choice.label).collect();
        assert_eq!(names[0], "No limit");
        assert_eq!(names[5], "1 hour");
        assert_eq!(names[6], "2 hours");
        assert_eq!(names[1], "5 minutes");
    }
}
