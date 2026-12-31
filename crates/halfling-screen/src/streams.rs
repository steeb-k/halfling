//! A list of rows for the streams programs play and record, used by the Sound
//! page and by quick settings. A row never moves while a finger is on one of
//! the list's sliders.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gtk::accessible::Property;
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;
use halfling_services::audio::{Audio, Choice, Devices, Direction, Order, Row, Stream, StreamId};

struct Widgets {
    root: gtk::Box,
    name: gtk::Label,
    title: gtk::Label,
    mute: gtk::ToggleButton,
    scale: gtk::Scale,
    percent: gtk::Label,
    device: Option<gtk::DropDown>,
    /// The server's names for what the drop-down offers, and their numbers.
    offered: RefCell<Vec<Choice>>,
    syncing: Rc<Cell<bool>>,
}

struct Inner {
    audio: Audio,
    list: gtk::Box,
    empty: gtk::Label,
    /// With a choice of device on each row.
    devices: bool,
    order: RefCell<Order>,
    rows: RefCell<HashMap<StreamId, Rc<Widgets>>>,
    /// The stream whose slider a pointer or finger is on.
    held: Rc<Cell<Option<StreamId>>>,
    /// The top of the slider's range, in percent.
    max: Cell<u32>,
}

#[derive(Clone)]
pub struct StreamList(Rc<Inner>);

/// The first icon the theme has.
fn icon(stream: &Stream) -> String {
    let theme = gdk::Display::default().map(|display| gtk::IconTheme::for_display(&display));
    stream
        .icons
        .iter()
        .find(|name| theme.as_ref().is_some_and(|theme| theme.has_icon(name)))
        .cloned()
        .unwrap_or_else(|| {
            match stream.id.direction {
                Direction::Playback => "audio-x-generic-symbolic",
                Direction::Recording => "audio-input-microphone-symbolic",
            }
            .into()
        })
}

impl StreamList {
    /// `devices` puts a choice of output or microphone on each row.
    pub fn new(audio: &Audio, devices: bool) -> Self {
        let list = gtk::Box::new(gtk::Orientation::Vertical, 8);
        let empty = gtk::Label::new(Some("No program is playing or recording sound."));
        empty.add_css_class("dim-label");
        empty.set_wrap(true);
        empty.set_max_width_chars(30);
        list.append(&empty);
        let inner = Rc::new(Inner {
            audio: audio.clone(),
            list,
            empty,
            devices,
            order: RefCell::default(),
            rows: RefCell::default(),
            held: Rc::default(),
            max: Cell::new(100),
        });
        let list = Self(inner);
        list.show();
        list
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.0.list
    }

    /// Whether there is any stream to show.
    pub fn is_empty(&self) -> bool {
        self.0.order.borrow().rows().is_empty()
    }

    /// `audio.max`, in percent.
    pub fn set_max(&self, max: u32) {
        if self.0.max.replace(max) != max {
            self.show();
        }
    }

    /// Forgets a hold whose release will not be seen.
    pub fn release(&self) {
        if self.0.held.take().is_some() {
            self.show();
        }
    }

    /// Brings the rows up to what the service says.
    pub fn show(&self) {
        let inner = &self.0;
        let streams = inner.audio.streams();
        let rows: Vec<Row> = inner
            .order
            .borrow_mut()
            .update(&streams, inner.held.get().is_some())
            .to_vec();
        let gone: Vec<StreamId> = inner
            .rows
            .borrow()
            .keys()
            .filter(|id| !rows.iter().any(|row| row.stream.id == **id))
            .copied()
            .collect();
        for id in gone {
            if let Some(widgets) = inner.rows.borrow_mut().remove(&id) {
                inner.list.remove(&widgets.root);
            }
        }
        let devices = inner.audio.devices();
        for row in &rows {
            let known = inner.rows.borrow().get(&row.stream.id).cloned();
            let widgets = known.unwrap_or_else(|| {
                let widgets = self.make(&row.stream);
                inner.list.append(&widgets.root);
                inner
                    .rows
                    .borrow_mut()
                    .insert(row.stream.id, widgets.clone());
                widgets
            });
            self.fill(&widgets, row, &devices);
        }
        inner.empty.set_visible(rows.is_empty());
    }

    fn make(&self, stream: &Stream) -> Rc<Widgets> {
        let inner = &self.0;
        let id = stream.id;
        let syncing = Rc::new(Cell::new(false));
        let root = gtk::Box::new(gtk::Orientation::Vertical, 4);
        let head = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let image = gtk::Image::from_icon_name(&icon(stream));
        image.set_pixel_size(24);
        head.append(&image);
        let words = gtk::Box::new(gtk::Orientation::Vertical, 0);
        words.set_hexpand(true);
        words.set_valign(gtk::Align::Center);
        let label = |class: Option<&str>| {
            let label = gtk::Label::new(None);
            label.set_xalign(0.0);
            label.set_ellipsize(gtk::pango::EllipsizeMode::End);
            label.set_max_width_chars(20);
            if let Some(class) = class {
                label.add_css_class(class);
            }
            words.append(&label);
            label
        };
        let name = label(None);
        let title = label(Some("caption"));
        head.append(&words);
        let mute = gtk::ToggleButton::new();
        mute.add_css_class("flat");
        mute.set_size_request(44, 44);
        head.append(&mute);
        root.append(&head);

        let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 100.0, 5.0);
        scale.set_draw_value(false);
        scale.set_hexpand(true);
        scale.set_height_request(44);
        let percent = gtk::Label::new(None);
        percent.set_width_chars(5);
        percent.set_xalign(1.0);
        line.append(&scale);
        line.append(&percent);
        root.append(&line);

        let device = inner.devices.then(|| {
            let device = gtk::DropDown::from_strings(&[]);
            device.set_height_request(44);
            // A long name is cut, not the row widened.
            let factory = gtk::SignalListItemFactory::new();
            factory.connect_bind(|_, item| {
                let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                    return;
                };
                let Some(text) = item.item().and_downcast::<gtk::StringObject>() else {
                    return;
                };
                let label = gtk::Label::new(Some(&text.string()));
                label.set_xalign(0.0);
                label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
                label.set_max_width_chars(28);
                item.set_child(Some(&label));
            });
            device.set_factory(Some(&factory));
            root.append(&device);
            device
        });

        let widgets = Rc::new(Widgets {
            root,
            name,
            title,
            mute,
            scale,
            percent,
            device,
            offered: RefCell::default(),
            syncing: syncing.clone(),
        });

        let (audio, guard) = (inner.audio.clone(), syncing.clone());
        widgets.mute.connect_toggled(move |button| {
            if !guard.get() {
                audio.set_stream_muted(id, button.is_active());
            }
        });
        // Only what the person does, never what `fill` does.
        let audio = inner.audio.clone();
        let percent = widgets.percent.clone();
        widgets.scale.connect_change_value(move |scale, _, value| {
            let adjustment = scale.adjustment();
            let value = value.clamp(adjustment.lower(), adjustment.upper()).round();
            percent.set_label(&format!("{value:.0}%"));
            audio.set_stream_volume(id, value / 100.0);
            glib::Propagation::Proceed
        });
        // Watched as raw events: the scale's own gesture claims the sequence.
        let events = gtk::EventControllerLegacy::new();
        events.set_propagation_phase(gtk::PropagationPhase::Capture);
        let (held, weak) = (inner.held.clone(), Rc::downgrade(inner));
        events.connect_event(move |_, event| {
            use gdk::EventType as Type;
            match event.event_type() {
                Type::ButtonPress | Type::TouchBegin => held.set(Some(id)),
                Type::ButtonRelease | Type::TouchEnd | Type::TouchCancel | Type::GrabBroken
                    if held.take().is_some() =>
                {
                    let weak = weak.clone();
                    // Not while the event is still being handled by a row that
                    // may go.
                    glib::idle_add_local_once(move || {
                        if let Some(inner) = weak.upgrade() {
                            StreamList(inner).show();
                        }
                    });
                }
                _ => {}
            }
            glib::Propagation::Proceed
        });
        widgets.scale.add_controller(events);
        // Hidden under a finger, it sees no release.
        let held = inner.held.clone();
        widgets.scale.connect_unmap(move |_| {
            if held.get() == Some(id) {
                held.set(None);
            }
        });

        if let Some(device) = &widgets.device {
            let audio = inner.audio.clone();
            let weak = Rc::downgrade(&widgets);
            device.connect_selected_notify(move |device| {
                let Some(widgets) = weak.upgrade() else {
                    return;
                };
                if widgets.syncing.get() {
                    return;
                }
                if let Some(chosen) = widgets.offered.borrow().get(device.selected() as usize) {
                    audio.move_stream(id, &chosen.name);
                }
            });
        }
        widgets
    }

    fn fill(&self, widgets: &Widgets, row: &Row, devices: &Devices) {
        let stream = &row.stream;
        let kind = match stream.id.direction {
            Direction::Playback => "",
            Direction::Recording => "Recording",
        };
        widgets.syncing.set(true);
        widgets.name.set_label(&stream.app);
        let under = match (kind, stream.title.as_str()) {
            ("", title) => title.to_owned(),
            (kind, "") => kind.to_owned(),
            (kind, title) => format!("{kind} · {title}"),
        };
        widgets.title.set_label(&under);
        widgets.title.set_visible(!under.is_empty());
        let held = self.0.held.get() == Some(stream.id);
        // The one under a finger stays sensitive, or the release would never
        // come.
        widgets.root.set_sensitive(!row.gone || held);
        widgets.root.set_opacity(if row.gone { 0.5 } else { 1.0 });

        let what = match stream.id.direction {
            Direction::Playback => stream.app.clone(),
            Direction::Recording => format!("{} recording", stream.app),
        };
        let mute = format!("Mute {what}");
        widgets.mute.set_icon_name(match stream.id.direction {
            Direction::Playback if stream.muted => "audio-volume-muted-symbolic",
            Direction::Playback => "audio-volume-high-symbolic",
            Direction::Recording if stream.muted => "microphone-sensitivity-muted-symbolic",
            Direction::Recording => "audio-input-microphone-symbolic",
        });
        widgets.mute.set_tooltip_text(Some(&mute));
        widgets.mute.update_property(&[Property::Label(&mute)]);
        widgets.mute.set_active(stream.muted);
        widgets
            .scale
            .update_property(&[Property::Label(&format!("{what} volume"))]);
        widgets.scale.set_sensitive(stream.adjustable);
        // Not under a finger.
        if !held {
            let percent = (stream.volume * 100.0).round();
            // A louder one shows as full, and its number says how loud.
            widgets.scale.set_range(0.0, f64::from(self.0.max.get()));
            widgets.scale.set_value(percent);
            widgets.percent.set_label(&format!("{percent:.0}%"));
        }

        if let Some(device) = &widgets.device {
            let all = match stream.id.direction {
                Direction::Playback => &devices.outputs,
                Direction::Recording => &devices.inputs,
            };
            if *widgets.offered.borrow() != *all {
                let labels: Vec<&str> = all.iter().map(|one| one.description.as_str()).collect();
                device.set_model(Some(&gtk::StringList::new(&labels)));
                widgets.offered.replace(all.clone());
            }
            let at = all.iter().position(|one| one.index == stream.device);
            device.set_selected(at.map_or(gtk::INVALID_LIST_POSITION, |at| at as u32));
            // Nothing to choose, or a source that is not a microphone, such as
            // what an output plays.
            device.set_visible(all.len() > 1 && at.is_some());
            // Its name is what is chosen.
            device.update_property(&[Property::Description(&format!("Device for {what}"))]);
        }
        widgets.syncing.set(false);
    }
}
