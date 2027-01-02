//! Sound, the screen's brightness, and the popups of the keys that change them.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use halfling_screen::streams::StreamList;
use halfling_services::audio::{Audio, Devices, State};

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
        "",
        Kind::Slider {
            min: 1.0,
            max: 25.0,
            step: 1.0,
            digits: 0,
            unit: "%",
            get: |c| f64::from(c.audio.step)
        },
        "audio",
        "step"
    ),
    setting!(
        "Maximum volume",
        "Above 100% can sound distorted",
        Kind::Slider {
            min: 50.0,
            max: 150.0,
            step: 5.0,
            digits: 0,
            unit: "%",
            get: |c| f64::from(c.audio.max)
        },
        "audio",
        "max"
    ),
];

pub const BRIGHTNESS: &[Setting] = &[
    setting!(
        "Brightness step",
        "",
        Kind::Slider {
            min: 1.0,
            max: 25.0,
            step: 1.0,
            digits: 0,
            unit: "%",
            get: |c| f64::from(c.brightness.step)
        },
        "brightness",
        "step"
    ),
    setting!(
        "Minimum brightness",
        "",
        Kind::Slider {
            min: 0.0,
            max: 50.0,
            step: 1.0,
            digits: 0,
            unit: "%",
            get: |c| f64::from(c.brightness.min)
        },
        "brightness",
        "min"
    ),
];

pub const POPUPS: &[Setting] = &[setting!(
    "Enable on-screen display",
    "",
    Kind::Switch {
        get: |c| c.osd.enabled
    },
    "osd",
    "enabled"
)];

pub fn settings() -> impl Iterator<Item = &'static Setting> {
    [VOLUME_KEYS, BRIGHTNESS, POPUPS].into_iter().flatten()
}

#[derive(Clone, Copy)]
enum Which {
    Output,
    Input,
}

/// The default device of one kind: which one it is, its mute and its volume.
struct Device {
    which: Which,
    name: adw::ComboRow,
    /// The server's names for what the list offers.
    names: RefCell<Vec<String>>,
    mute: adw::SwitchRow,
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
        let name = adw::ComboRow::new();
        super::whole_names(&name);
        name.set_use_markup(false);
        name.set_title(title);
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
        // Above 100% is louder than the device is meant to be.
        crate::bind::warn_above(&row, 100.0);
        let mute = adw::SwitchRow::new();
        mute.set_title(match which {
            Which::Output => "Mute output",
            Which::Input => "Mute microphone",
        });
        group.add(&mute);

        let device = Rc::new(Self {
            which,
            name,
            names: RefCell::default(),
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
        let (weak, service) = (Rc::downgrade(&device), audio.clone());
        device.name.connect_selected_notify(move |row| {
            let Some(device) = weak.upgrade() else { return };
            if device.syncing.get() {
                return;
            }
            if let Some(name) = device.names.borrow().get(row.selected() as usize) {
                match device.which {
                    Which::Output => service.choose_output(name),
                    Which::Input => service.choose_input(name),
                }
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

    /// Offers the devices there are, with the default one chosen.
    fn offer(&self, devices: &Devices) {
        let (all, default) = match self.which {
            Which::Output => (&devices.outputs, &devices.output),
            Which::Input => (&devices.inputs, &devices.input),
        };
        self.syncing.set(true);
        let labels: Vec<&str> = all.iter().map(|one| one.description.as_str()).collect();
        self.name.set_model(Some(&gtk::StringList::new(&labels)));
        self.names
            .replace(all.iter().map(|one| one.name.clone()).collect());
        let at = all
            .iter()
            .position(|one| Some(&one.name) == default.as_ref());
        self.name
            .set_selected(at.map_or(gtk::INVALID_LIST_POSITION, |at| at as u32));
        self.name.set_sensitive(!all.is_empty());
        self.syncing.set(false);
        self.caption();
    }

    /// Writes the chosen device's name below the title. The row does so by
    /// itself only when the choice changes, and one device is chosen from the
    /// start: the text for no device would stay.
    fn caption(&self) {
        if !self.name.uses_subtitle() {
            return;
        }
        if let Some(chosen) = self
            .name
            .selected_item()
            .and_downcast::<gtk::StringObject>()
        {
            self.name.set_subtitle(&chosen.string());
        }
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
        // The whole name fits below the title, not beside it.
        self.name.set_use_subtitle(there);
        if there {
            self.name.set_subtitle(name.as_deref().unwrap_or_default());
            self.caption();
        } else {
            self.name.set_subtitle(missing);
        }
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
    page.add(&devices);
    let audio = Audio::with_devices();
    let rows =
        Rc::new([Which::Output, Which::Input].map(|which| Device::new(which, &audio, &devices)));
    for row in &*rows {
        row.offer(&audio.devices());
        row.show(&audio.state());
    }
    let applications = adw::PreferencesGroup::new();
    applications.set_title("Applications");
    let streams = StreamList::new(&audio, true);
    streams.set_max(store.loaded().config.audio.max);
    let list = streams.widget();
    list.set_margin_start(12);
    list.set_margin_end(12);
    list.set_margin_top(8);
    list.set_margin_bottom(8);
    let holder = adw::PreferencesRow::new();
    holder.set_title("Application volumes");
    holder.set_activatable(false);
    holder.set_focusable(false);
    holder.set_child(Some(list));
    applications.add(&holder);
    page.add(&applications);
    let offered = rows.clone();
    let shown = streams.clone();
    let choices = audio.subscribe_devices(move |devices| {
        for row in &*offered {
            row.offer(devices);
        }
        shown.show();
    });
    let shown = streams.clone();
    let playing = audio.subscribe_streams(move |_| shown.show());
    let subscription = audio.subscribe(move |state| {
        for row in &*rows {
            row.show(state);
        }
    });

    let groups: Vec<_> = [
        ("Volume keys", VOLUME_KEYS),
        ("Screen brightness keys", BRIGHTNESS),
        ("On-screen display", POPUPS),
    ]
    .into_iter()
    .map(|(title, settings)| {
        let group = Group::new(store, title, written.clone());
        for setting in settings {
            let row = group.add(*setting);
            if setting.key == ["audio", "max"] {
                crate::bind::warn_above(&row, 100.0);
            }
        }
        page.add(&group.widget);
        group
    })
    .collect();
    let mut view = View::groups(&page, groups);
    let held = store.clone();
    view.also_apply(move || streams.set_max(held.loaded().config.audio.max));
    // Held for as long as the page.
    view.keep((audio, subscription, choices, playing));
    view
}
