//! Screen capture: where screenshots and recordings go, what they are called,
//! how they are recorded, and the keys.

use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use halfling_config::capture::Dirs;
use halfling_config::edit::Scalar;
use halfling_config::shortcuts::{Action, Binds};
use halfling_config::{Capture, Config, VideoFormat};
use halfling_ipc::capture::{Encoder, RECORDER_REPORT, RecorderReport};
use halfling_niri::Niri;

use crate::bind::{Group, Kind, Options, Setting};
use crate::store::Store;

const DIRECTORY: &[&str] = &["capture", "directory"];
const VIDEO_DIRECTORY: &[&str] = &["capture", "video_directory"];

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
        title: "File name",
        subtitle: "A strftime pattern; .png is added",
        kind: Kind::Text {
            get: |config| config.capture.filename.clone(),
        },
    },
    Setting {
        key: VIDEO_DIRECTORY,
        title: "Folder",
        subtitle: "Empty is Screencasts in your Videos folder",
        kind: Kind::Text {
            get: |config| config.capture.video_directory.clone(),
        },
    },
    Setting {
        key: &["capture", "video_filename"],
        title: "File name",
        subtitle: "A strftime pattern; the extension is added",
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
        title: "Frames per second",
        subtitle: "30 or 60",
        kind: Kind::Number {
            min: 30,
            max: 60,
            step: 30,
            get: |config| config.capture.frame_rate,
        },
    },
    Setting {
        key: &["capture", "max_minutes"],
        title: "Longest recording",
        subtitle: "Minutes; 0 is no limit",
        kind: Kind::Number {
            min: 0,
            max: 1440,
            step: 1,
            get: |config| config.capture.max_minutes,
        },
    },
    Setting {
        key: &["capture", "hide_notifications"],
        title: "Hide notifications while recording",
        subtitle: "Popups wait in the list",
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

/// Where recordings go by the config.
fn video_folder(config: &Config) -> String {
    config
        .capture
        .video_directory(&Dirs::from_env())
        .map_or_else(|| "Nowhere".into(), |dir| dir.display().to_string())
}

fn encoding(encoder: &Encoder) -> String {
    let by = if encoder.hardware {
        "hardware"
    } else {
        "software"
    };
    format!("{} ({by})", encoder.codec)
}

/// What the shell found to record with, in words.
fn recorder(report: Option<&RecorderReport>, format: VideoFormat) -> String {
    match report {
        None => "Not looked at yet: the shell does when it starts".into(),
        Some(report) if !report.found => "wf-recorder is not installed".into(),
        Some(report) => {
            let encoder = match format {
                VideoFormat::Mp4 => &report.mp4,
                VideoFormat::Webm => &report.webm,
            };
            format!("wf-recorder, encoding with {}", encoding(encoder))
        }
    }
}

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
    /// A row for each way of capturing, and the command it stands for.
    key_rows: Vec<(adw::ActionRow, &'static str)>,
    /// Says that the user's own niri file decides.
    overridden: adw::PreferencesGroup,
    override_row: adw::ActionRow,
    folder_row: adw::ActionRow,
    video_folder_row: adw::ActionRow,
    recorder_row: adw::ActionRow,
    copy_row: adw::PreferencesRow,
    group: Rc<Group>,
    recordings: Rc<Group>,
}

impl Page {
    pub fn groups(&self) -> [Rc<Group>; 2] {
        [self.group.clone(), self.recordings.clone()]
    }

    /// Looks at `user.kdl` again, and at the folder.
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
        let config = self.store.loaded().config.clone();
        self.folder_row
            .set_subtitle(&glib::markup_escape_text(&folder(&config)));
        self.video_folder_row
            .set_subtitle(&glib::markup_escape_text(&video_folder(&config)));
        let report = self
            .store
            .paths()
            .state
            .as_deref()
            .and_then(|state| std::fs::read(state.join(RECORDER_REPORT)).ok())
            .and_then(|text| serde_json::from_slice::<RecorderReport>(&text).ok());
        let said = recorder(report.as_ref(), config.capture.video_format);
        self.recorder_row
            .set_subtitle(&glib::markup_escape_text(&said));
    }
}

fn property_row(title: &str) -> adw::ActionRow {
    let row = adw::ActionRow::new();
    row.set_title(title);
    row.add_css_class("property");
    row
}

/// A button on `entry` that fills in `key` with a chosen folder.
fn add_chooser(
    entry: &adw::EntryRow,
    group: &Rc<Group>,
    key: &'static [&'static str],
    title: &'static str,
) {
    let choose = gtk::Button::from_icon_name("folder-open-symbolic");
    choose.set_valign(gtk::Align::Center);
    choose.add_css_class("flat");
    choose.set_tooltip_text(Some("Choose a folder"));
    choose.update_property(&[gtk::accessible::Property::Label("Choose a folder")]);
    entry.add_suffix(&choose);
    let target = Rc::downgrade(group);
    choose.connect_clicked(move |button| {
        let dialog = gtk::FileDialog::builder().title(title).modal(true).build();
        let window = button.root().and_downcast::<gtk::Window>();
        let target = target.clone();
        // A window of its own over this one, which is a normal window.
        dialog.select_folder(window.as_ref(), gio::Cancellable::NONE, move |chosen| {
            let path = chosen.ok().and_then(|folder| folder.path());
            if let (Some(group), Some(path)) = (target.upgrade(), path)
                && let Some(path) = path.to_str()
            {
                group.choose(key, Scalar::Text(path.to_owned()));
            }
        });
    });
}

pub fn build(store: &Rc<Store>, written: Rc<dyn Fn()>) -> Page {
    let group = Group::new(store, "Screenshots", written.clone());
    let folder_entry = group.add(SETTINGS[0]).downcast::<adw::EntryRow>().ok();
    let name_entry = group.add(SETTINGS[1]).downcast::<adw::EntryRow>().ok();

    let folder_row = property_row("Screenshots are saved in");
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
        add_chooser(entry, &group, DIRECTORY, "Screenshot folder");
    }

    let copy_row = group.add(SETTINGS[SETTINGS.len() - 1]);
    copy_row.set_visible(false);

    let recordings = Group::new(store, "Recordings", written);
    let video_entry = recordings.add(SETTINGS[2]).downcast::<adw::EntryRow>().ok();
    for setting in &SETTINGS[3..SETTINGS.len() - 1] {
        recordings.add(*setting);
    }
    if let Some(entry) = &video_entry {
        add_chooser(entry, &recordings, VIDEO_DIRECTORY, "Recording folder");
    }
    let video_folder_row = property_row("Recordings are saved in");
    recordings.widget.add(&video_folder_row);
    let recorder_row = property_row("Recorder");
    recordings.widget.add(&recorder_row);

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
        folder_row,
        video_folder_row,
        recorder_row,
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
        assert_eq!(example("a/%%b"), "a-%b.png");
        assert_eq!(example("%Q"), "Not a valid pattern");
        assert_eq!(example(""), "Not a valid pattern");
    }

    #[test]
    fn the_recorder_and_its_encoder_are_named() {
        let mut report = RecorderReport {
            mp4: Encoder {
                codec: "libx264".into(),
                hardware: false,
            },
            ..RecorderReport::default()
        };
        let said = |report: &RecorderReport| recorder(Some(report), VideoFormat::Mp4);
        assert_eq!(said(&report), "wf-recorder is not installed");
        report.found = true;
        assert_eq!(
            said(&report),
            "wf-recorder, encoding with libx264 (software)"
        );
        assert!(recorder(None, VideoFormat::Mp4).starts_with("Not looked at yet"));
    }
}
