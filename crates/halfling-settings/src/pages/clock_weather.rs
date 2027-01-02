//! Where the weather in the panel is for: a place that is chosen in a window
//! that searches as one types, or this computer's own, if the user wants it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::gio;
use gtk::glib::{self, markup_escape_text};
use halfling_config::Weather;
use halfling_config::edit::{Edit, Scalar};
use halfling_ipc::state::AutoLocation;
use halfling_ipc::{Request, Response};
use halfling_services::weather::{self, Candidate};

use super::location_dialog;
use crate::shell;
use crate::store::Store;

pub const KEYS: [&[&str]; 5] = [
    &["weather", "enabled"],
    &["weather", "automatic"],
    &["weather", "city"],
    &["weather", "latitude"],
    &["weather", "longitude"],
];

const PLACE: [&[&str]; 3] = [KEYS[2], KEYS[3], KEYS[4]];

/// How often the shell is asked how it is getting on, and how many times.
const EVERY: Duration = Duration::from_secs(2);
const TRIES: u32 = 10;

/// What the Location row says. `auto` is what the shell reports, if it does.
fn location_text(weather: &Weather, auto: Option<&AutoLocation>) -> String {
    let chosen = weather
        .place()
        .is_some()
        .then(|| weather.city.trim())
        .filter(|city| !city.is_empty());
    if !weather.automatic {
        return chosen.unwrap_or("Not set").into();
    }
    match auto {
        Some(AutoLocation::Found { name }) if !name.is_empty() => format!("Automatic: {name}"),
        Some(AutoLocation::Found { .. }) | None => "Automatic".into(),
        Some(AutoLocation::Unavailable) => match chosen {
            Some(city) => format!("Automatic location is not available. Using {city}."),
            None => "Automatic location is not available".into(),
        },
        // The shell may not have read the switch yet.
        Some(AutoLocation::Off | AutoLocation::Finding) => "Automatic: finding\u{2026}".into(),
    }
}

/// Whether the shell is still to be asked: the location is being looked for.
fn keeps_asking(weather: &Weather, auto: Option<&AutoLocation>) -> bool {
    weather.enabled
        && weather.automatic
        && matches!(auto, Some(AutoLocation::Off | AutoLocation::Finding))
}

pub struct Rows {
    store: Rc<Store>,
    written: Rc<dyn Fn()>,
    group: adw::PreferencesGroup,
    enabled: adw::SwitchRow,
    location: adw::ActionRow,
    choose: gtk::Button,
    automatic: adw::SwitchRow,
    /// Rows of the group that have nothing to say while the weather is off.
    follow: RefCell<Vec<adw::PreferencesRow>>,
    /// What the shell said last.
    auto: RefCell<Option<AutoLocation>>,
    /// The rows are being brought up to date; that is not the user changing
    /// them.
    syncing: Cell<bool>,
    /// Counts the questions to the shell, to drop an answer to an older one.
    turn: Cell<u64>,
    tries: Cell<u32>,
}

impl Rows {
    /// Adds its rows to `group`.
    pub fn new(
        store: &Rc<Store>,
        written: Rc<dyn Fn()>,
        group: &adw::PreferencesGroup,
    ) -> Rc<Self> {
        let enabled = adw::SwitchRow::new();
        enabled.set_title("Show the weather");
        let location = adw::ActionRow::new();
        location.set_title("Location");
        let choose = gtk::Button::with_label("Set Location");
        choose.set_valign(gtk::Align::Center);
        crate::bind::named(&choose, "Set the location");
        location.add_suffix(&choose);
        let automatic = adw::SwitchRow::new();
        automatic.set_title("Automatic location");
        automatic.set_subtitle("Uses this computer\u{2019}s location");
        for row in [
            enabled.upcast_ref::<gtk::Widget>(),
            location.upcast_ref(),
            automatic.upcast_ref(),
        ] {
            group.add(row);
        }
        let rows = Rc::new(Self {
            store: store.clone(),
            written,
            group: group.clone(),
            enabled,
            location,
            choose: choose.clone(),
            automatic,
            follow: RefCell::default(),
            auto: RefCell::default(),
            syncing: Cell::new(true),
            turn: Cell::new(0),
            tries: Cell::new(0),
        });
        for (row, key) in [(&rows.enabled, KEYS[0]), (&rows.automatic, KEYS[1])] {
            let weak = Rc::downgrade(&rows);
            row.connect_active_notify(move |row| {
                if let Some(rows) = weak.upgrade()
                    && !rows.syncing.get()
                {
                    let on = Scalar::Bool(row.is_active());
                    rows.change(&[Edit::set(key.iter().copied(), on)]);
                }
            });
        }
        let weak = Rc::downgrade(&rows);
        choose.connect_clicked(move |button| {
            let weak = weak.clone();
            location_dialog::open(button, move |candidate| {
                if let Some(rows) = weak.upgrade() {
                    rows.pick(&candidate);
                }
            });
        });
        rows.show();
        rows
    }

    /// A row that is dim while the weather is off.
    pub fn follow(&self, row: &adw::PreferencesRow) {
        self.follow.borrow_mut().push(row.clone());
        row.set_sensitive(self.store.loaded().config.weather.enabled);
    }

    fn change(self: &Rc<Self>, edits: &[Edit]) {
        match self.store.change(edits) {
            Ok(()) => {
                self.group.set_description(None);
                (self.written)();
            }
            Err(error) => self
                .group
                .set_description(Some(&markup_escape_text(&error))),
        }
        self.show();
    }

    /// The place chosen in the window: where it is, and what it is called.
    fn pick(self: &Rc<Self>, candidate: &Candidate) {
        let place = &candidate.place;
        let name = if candidate.within.is_empty() {
            place.name.clone()
        } else {
            format!("{}, {}", place.name, candidate.within)
        };
        let values = [
            Scalar::Text(name),
            Scalar::Float(place.latitude),
            Scalar::Float(place.longitude),
        ];
        let edits: Vec<_> = PLACE
            .iter()
            .zip(values)
            .map(|(key, value)| Edit::set(key.iter().copied(), value))
            .collect();
        self.change(&edits);
    }

    /// Follows the config, and asks the shell what it makes of it.
    pub fn show(self: &Rc<Self>) {
        self.tries.set(0);
        self.draw();
        self.ask();
    }

    fn draw(&self) {
        let loaded = self.store.loaded();
        let weather = &loaded.config.weather;
        self.syncing.set(true);
        self.enabled.set_active(weather.enabled);
        self.automatic.set_active(weather.automatic);
        self.syncing.set(false);
        self.location
            .set_subtitle(&markup_escape_text(&location_text(
                weather,
                self.auto.borrow().as_ref(),
            )));
        self.location.set_sensitive(weather.enabled);
        self.automatic.set_sensitive(weather.enabled);
        self.choose
            .set_sensitive(weather.enabled && !weather.automatic);
        for row in &*self.follow.borrow() {
            row.set_sensitive(weather.enabled);
        }
    }

    /// Asks the shell how the automatic location is getting on, if it is
    /// wanted, and again a little later while it is not settled.
    fn ask(self: &Rc<Self>) {
        let wanted = {
            let loaded = self.store.loaded();
            loaded.config.weather.enabled && loaded.config.weather.automatic
        };
        if !wanted {
            self.auto.replace(None);
            self.draw();
            return;
        }
        self.turn.set(self.turn.get() + 1);
        let (weak, turn) = (Rc::downgrade(self), self.turn.get());
        shell::background(
            || shell::ask(&Request::Location),
            move |answer| {
                let Some(rows) = weak.upgrade().filter(|rows| rows.turn.get() == turn) else {
                    return;
                };
                // Without a shell there is nothing to say of it.
                let state = match answer {
                    Ok(Response::Location(state)) => Some(state),
                    _ => None,
                };
                rows.auto.replace(state);
                rows.draw();
                let again = {
                    let loaded = rows.store.loaded();
                    keeps_asking(&loaded.config.weather, rows.auto.borrow().as_ref())
                };
                if again && rows.tries.get() < TRIES {
                    rows.tries.set(rows.tries.get() + 1);
                    let weak = Rc::downgrade(&rows);
                    glib::timeout_add_local_once(EVERY, move || {
                        if let Some(rows) = weak.upgrade().filter(|rows| rows.turn.get() == turn) {
                            rows.ask();
                        }
                    });
                }
            },
        );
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

#[cfg(test)]
mod tests {
    use super::*;

    fn weather(automatic: bool, city: &str) -> Weather {
        Weather {
            automatic,
            city: city.into(),
            latitude: (!city.is_empty()).then_some(39.7),
            longitude: (!city.is_empty()).then_some(-105.0),
            ..Weather::default()
        }
    }

    #[test]
    fn the_row_says_where_the_weather_is_for() {
        let denver = "Denver, Colorado, United States";
        assert_eq!(location_text(&weather(false, denver), None), denver);
        assert_eq!(location_text(&weather(false, ""), None), "Not set");
        let found = AutoLocation::Found {
            name: "Denver".into(),
        };
        assert_eq!(
            location_text(&weather(true, denver), Some(&found)),
            "Automatic: Denver"
        );
        let unnamed = AutoLocation::Found {
            name: String::new(),
        };
        assert_eq!(
            location_text(&weather(true, ""), Some(&unnamed)),
            "Automatic"
        );
        for waiting in [AutoLocation::Off, AutoLocation::Finding] {
            assert_eq!(
                location_text(&weather(true, ""), Some(&waiting)),
                "Automatic: finding\u{2026}"
            );
        }
        assert_eq!(
            location_text(&weather(true, ""), Some(&AutoLocation::Unavailable)),
            "Automatic location is not available"
        );
        assert_eq!(
            location_text(&weather(true, denver), Some(&AutoLocation::Unavailable)),
            format!("Automatic location is not available. Using {denver}.")
        );
    }

    #[test]
    fn the_shell_is_asked_again_only_while_it_looks() {
        let auto = weather(true, "");
        assert!(keeps_asking(&auto, Some(&AutoLocation::Finding)));
        assert!(keeps_asking(&auto, Some(&AutoLocation::Off)));
        assert!(!keeps_asking(&auto, Some(&AutoLocation::Unavailable)));
        assert!(!keeps_asking(&auto, None));
        assert!(!keeps_asking(
            &weather(false, ""),
            Some(&AutoLocation::Finding)
        ));
        let off = Weather {
            enabled: false,
            ..auto
        };
        assert!(!keeps_asking(&off, Some(&AutoLocation::Finding)));
    }
}
