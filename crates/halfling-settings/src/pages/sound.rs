//! Sound, the screen's brightness, and the popups of the keys that change them.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use halfling_services::audio::{Audio, State};

use super::View;
use crate::bind::{Group, Kind, Setting};
use crate::store::Store;

macro_rules! setting {
    ($title:expr, $subtitle:expr, $kind:expr, $($key:expr),+) => {
        Setting {
            key: &[$($key),+],
            title: $title,
            subtitle: $subtitle,
            kind: $kind,
        }
    };
}

pub const VOLUME_KEYS: &[Setting] = &[
    setting!(
        "Volume step",
        "Percent for each press",
        Kind::Number {
            min: 1,
            max: 100,
            step: 1,
            get: |c| c.audio.step
        },
        "audio",
        "step"
    ),
    setting!(
        "Loudest the keys go",
        "Percent; above 100 is louder than the device means to be",
        Kind::Number {
            min: 1,
            max: 150,
            step: 5,
            get: |c| c.audio.max
        },
        "audio",
        "max"
    ),
];

pub const BRIGHTNESS: &[Setting] = &[
    setting!(
        "Brightness step",
        "Percent for each press",
        Kind::Number {
            min: 1,
            max: 100,
            step: 1,
            get: |c| c.brightness.step
        },
        "brightness",
        "step"
    ),
    setting!(
        "Dimmest",
        "Percent; halfling never goes below this",
        Kind::Number {
            min: 0,
            max: 100,
            step: 1,
            get: |c| c.brightness.min
        },
        "brightness",
        "min"
    ),
];

pub const POPUPS: &[Setting] = &[
    setting!(
        "Show a popup",
        "When the keys change the volume or brightness",
        Kind::Switch {
            get: |c| c.osd.enabled
        },
        "osd",
        "enabled"
    ),
    setting!(
        "Popup stays for",
        "Milliseconds",
        Kind::Number {
            min: 100,
            max: 60_000,
            step: 250,
            get: |c| c.osd.timeout_ms
        },
        "osd",
        "timeout_ms"
    ),
];

pub fn settings() -> impl Iterator<Item = &'static Setting> {
    [VOLUME_KEYS, BRIGHTNESS, POPUPS].into_iter().flatten()
}

#[derive(Clone, Copy)]
enum Which {
    Output,
    Input,
}

/// One device: its name and mute, and its volume.
struct Device {
    which: Which,
    name: adw::ActionRow,
    mute: gtk::Switch,
    scale: gtk::Scale,
    percent: gtk::Label,
    syncing: Cell<bool>,
}

impl Device {
    fn new(which: Which, audio: &Audio, group: &adw::PreferencesGroup) -> Rc<Self> {
        let title = match which {
            Which::Output => "Output",
            Which::Input => "Microphone",
        };
        let name = adw::ActionRow::new();
        name.set_use_markup(false);
        name.set_title(title);
        let label = gtk::Label::new(Some("Mute"));
        label.add_css_class("dim-label");
        let mute = gtk::Switch::new();
        mute.set_valign(gtk::Align::Center);
        mute.update_property(&[gtk::accessible::Property::Label(&format!("Mute {title}"))]);
        name.add_suffix(&label);
        name.add_suffix(&mute);
        group.add(&name);

        let line = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        line.set_margin_start(12);
        line.set_margin_end(12);
        line.set_margin_top(6);
        line.set_margin_bottom(6);
        let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 100.0, 1.0);
        scale.set_hexpand(true);
        scale.set_height_request(44);
        scale.update_property(&[gtk::accessible::Property::Label(&format!("{title} volume"))]);
        crate::bind::let_scroll_past(&scale);
        let percent = gtk::Label::new(None);
        percent.set_width_chars(4);
        percent.set_xalign(1.0);
        line.append(&scale);
        line.append(&percent);
        let row = adw::PreferencesRow::new();
        row.set_title(&format!("{title} volume"));
        row.set_activatable(false);
        row.set_child(Some(&line));
        group.add(&row);

        let device = Rc::new(Self {
            which,
            name,
            mute,
            scale,
            percent,
            syncing: Cell::default(),
        });

        let (weak, service) = (Rc::downgrade(&device), audio.clone());
        device.mute.connect_active_notify(move |mute| {
            let Some(device) = weak.upgrade() else { return };
            if !device.syncing.get() {
                let _ = match device.which {
                    Which::Output => service.set_muted(mute.is_active()),
                    Which::Input => service.set_input_muted(mute.is_active()),
                };
            }
        });
        // The server takes these as they come; no config is written.
        let (weak, service) = (Rc::downgrade(&device), audio.clone());
        device.scale.connect_value_changed(move |scale| {
            let Some(device) = weak.upgrade() else { return };
            device.percent.set_label(&format!("{:.0}%", scale.value()));
            if !device.syncing.get() {
                let volume = scale.value() / 100.0;
                let _ = match device.which {
                    Which::Output => service.set_volume(volume),
                    Which::Input => service.set_input_volume(volume),
                };
            }
        });
        device
    }

    fn show(&self, state: &State) {
        let (name, volume, muted, missing) = match self.which {
            Which::Output => (
                &state.output_name,
                state.volume,
                state.muted,
                "No audio output. Is PipeWire running?",
            ),
            Which::Input => (
                &state.input_name,
                state.input_volume,
                state.input_muted,
                "No microphone",
            ),
        };
        let there = name.is_some();
        self.name.set_subtitle(name.as_deref().unwrap_or(missing));
        self.syncing.set(true);
        self.mute.set_sensitive(there);
        self.mute.set_active(muted && there);
        self.scale.set_sensitive(there);
        let percent = if there { volume * 100.0 } else { 0.0 };
        self.scale.set_range(0.0, percent.max(100.0).ceil());
        self.scale.set_value(percent);
        self.percent.set_label(&format!("{percent:.0}%"));
        self.syncing.set(false);
    }
}

pub fn build(store: &Rc<Store>, written: Rc<dyn Fn()>) -> View {
    let page = adw::PreferencesPage::new();
    let devices = adw::PreferencesGroup::new();
    devices.set_title("Devices");
    devices.set_description(Some(
        "The default output and microphone. Choosing other devices and per-app volumes are \
         not here yet.",
    ));
    page.add(&devices);
    let audio = Audio::new();
    let rows = [Which::Output, Which::Input].map(|which| Device::new(which, &audio, &devices));
    for row in &rows {
        row.show(&audio.state());
    }
    let subscription = audio.subscribe(move |state| {
        for row in &rows {
            row.show(state);
        }
    });

    let groups: Vec<_> = [
        ("Volume keys", VOLUME_KEYS),
        ("Screen brightness keys", BRIGHTNESS),
        ("Popups", POPUPS),
    ]
    .into_iter()
    .map(|(title, settings)| {
        let group = Group::new(store, title, written.clone());
        group.add_all(settings);
        page.add(&group.widget);
        group
    })
    .collect();
    let mut view = View::groups(&page, groups);
    // Held for as long as the page.
    view.keep((audio, subscription));
    view
}
