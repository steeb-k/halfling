//! The city whose weather the panel shows. What is typed is only sent when it
//! is applied, to look for a city of that name.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::gio;
use gtk::glib::markup_escape_text;
use halfling_config::edit::{Edit, Scalar};
use halfling_services::weather::{self, Candidate};

use crate::store::Store;

pub const KEYS: [&[&str]; 3] = [
    &["weather", "city"],
    &["weather", "latitude"],
    &["weather", "longitude"],
];

pub struct City {
    pub widget: adw::PreferencesGroup,
    store: Rc<Store>,
    written: Rc<dyn Fn()>,
    current: adw::ActionRow,
    off: gtk::Button,
    entry: adw::EntryRow,
    found: RefCell<Vec<adw::ActionRow>>,
    /// Counts the searches: the answer to an earlier one is dropped.
    turn: Cell<u64>,
}

impl City {
    pub fn new(store: &Rc<Store>, written: Rc<dyn Fn()>) -> Rc<Self> {
        let widget = adw::PreferencesGroup::new();
        widget.set_title("Weather");
        widget.set_description(Some(
            "Shown beside the clock in the panel. While there is a city, its position is sent to \
             Open-Meteo about every half hour.",
        ));
        let current = adw::ActionRow::new();
        current.set_title("City");
        let off = gtk::Button::with_label("Turn Off");
        off.set_valign(gtk::Align::Center);
        crate::bind::named(&off, "Turn off the weather");
        current.add_suffix(&off);
        let entry = adw::EntryRow::new();
        entry.set_title("Find a city");
        entry.set_show_apply_button(true);
        widget.add(&current);
        widget.add(&entry);
        let city = Rc::new(Self {
            widget,
            store: store.clone(),
            written,
            current,
            off: off.clone(),
            entry: entry.clone(),
            found: RefCell::default(),
            turn: Cell::new(0),
        });
        let weak = Rc::downgrade(&city);
        off.connect_clicked(move |_| {
            if let Some(city) = weak.upgrade() {
                city.change(&KEYS.map(|key| Edit::unset(key.iter().copied())));
            }
        });
        let weak = Rc::downgrade(&city);
        entry.connect_apply(move |_| {
            if let Some(city) = weak.upgrade() {
                city.search();
            }
        });
        city.show();
        city
    }

    pub fn show(&self) {
        let config = &self.store.loaded().config.weather;
        let some = config.place().is_some();
        self.off.set_visible(some);
        self.current.set_subtitle(&if some {
            markup_escape_text(&config.city).to_string()
        } else {
            "None: no weather is shown or asked for".into()
        });
    }

    fn change(&self, edits: &[Edit]) {
        match self.store.change(edits) {
            Ok(()) => (self.written)(),
            Err(error) => self.say(&error, ""),
        }
        self.show();
    }

    fn clear(&self) {
        for row in self.found.take() {
            self.widget.remove(&row);
        }
    }

    fn add(&self, title: &str, subtitle: &str) -> adw::ActionRow {
        let row = adw::ActionRow::new();
        row.set_title(&markup_escape_text(title));
        row.set_subtitle(&markup_escape_text(subtitle));
        self.widget.add(&row);
        self.found.borrow_mut().push(row.clone());
        row
    }

    fn say(&self, title: &str, subtitle: &str) {
        self.clear();
        self.add(title, subtitle);
    }

    fn search(self: &Rc<Self>) {
        let city = self.entry.text();
        self.turn.set(self.turn.get() + 1);
        if city.trim().is_empty() {
            self.clear();
            return;
        }
        self.say("Searching\u{2026}", "");
        let (weak, turn) = (Rc::downgrade(self), self.turn.get());
        weather::search(&city, move |answer| {
            let Some(city) = weak.upgrade().filter(|city| city.turn.get() == turn) else {
                return;
            };
            match answer {
                Ok(found) if found.is_empty() => city.say("No city of this name", ""),
                Ok(found) => city.offer(found),
                Err(error) => {
                    log::warn!("cannot look for a city: {error}");
                    city.say("No answer from Open-Meteo", "Is there a connection?");
                }
            }
        });
    }

    fn offer(self: &Rc<Self>, found: Vec<Candidate>) {
        self.clear();
        for candidate in found {
            let row = self.add(&candidate.place.name, &candidate.within);
            row.set_activatable(true);
            row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
            let weak = Rc::downgrade(self);
            row.connect_activated(move |_| {
                let Some(city) = weak.upgrade() else { return };
                let (place, candidate) = (candidate.place.clone(), candidate.clone());
                // Not from inside the row, which goes.
                gtk::glib::idle_add_local_once(move || {
                    city.clear();
                    city.entry.set_text("");
                    let name = if candidate.within.is_empty() {
                        place.name
                    } else {
                        format!("{}, {}", place.name, candidate.within)
                    };
                    let values = [
                        Scalar::Text(name),
                        Scalar::Float(place.latitude),
                        Scalar::Float(place.longitude),
                    ];
                    let edits: Vec<_> = KEYS
                        .iter()
                        .zip(values)
                        .map(|(key, value)| Edit::set(key.iter().copied(), value))
                        .collect();
                    city.change(&edits);
                });
            });
        }
    }
}

/// Who the data is from, as its license asks.
pub fn credit() -> adw::ActionRow {
    let row = adw::ActionRow::new();
    row.set_title("Weather data by Open-Meteo.com");
    row.set_subtitle("CC BY 4.0. Cities from GeoNames");
    row.set_activatable(true);
    row.add_suffix(&gtk::Image::from_icon_name("adw-external-link-symbolic"));
    row.connect_activated(|row| {
        let window = row.root().and_downcast::<gtk::Window>();
        gtk::UriLauncher::new(weather::SOURCE).launch(
            window.as_ref(),
            gio::Cancellable::NONE,
            |result| {
                if let Err(error) = result {
                    log::warn!("cannot open the link: {error}");
                }
            },
        );
    });
    row
}
