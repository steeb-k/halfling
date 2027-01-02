//! The weather beside the clock. Pressing it turns to the forecast, or opens the
//! settings the city is chosen in while there is none.

use std::cell::{Cell, RefCell};
use std::time::Duration;

use gtk::accessible::Property;
use gtk::prelude::*;
use halfling_services::weather::{Reading, State};

use super::units::Units;

/// From when on a reading says how old it is.
const OLD: Duration = Duration::from_secs(60 * 60);

/// What the card says.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Face {
    icon: &'static str,
    /// Large; empty where there is nothing to say.
    temperature: String,
    place: String,
    about: String,
    /// Whether something of Open-Meteo's is on show.
    credit: bool,
}

fn ago(age: Duration) -> String {
    let hours = age.as_secs() / 3600;
    if hours < 48 {
        format!("{} h ago", hours.max(1))
    } else {
        format!("{} days ago", hours / 24)
    }
}

/// How old a reading is, where that matters.
pub fn old(age: Duration) -> Option<String> {
    (age >= OLD).then(|| ago(age))
}

fn about(reading: &Reading, age: Duration, units: Units) -> String {
    let words = reading.sky.words();
    if let Some(ago) = old(age) {
        return format!("{words}, {ago}");
    }
    match (reading.high, reading.low) {
        (Some(high), Some(low)) => {
            format!("{words}, {} / {}", units.degrees(high), units.degrees(low))
        }
        _ => words.into(),
    }
}

fn face(state: &State, units: Units) -> Face {
    let nothing = |place: &str, about: &str| Face {
        icon: "weather-few-clouds-symbolic",
        temperature: String::new(),
        place: place.into(),
        about: about.into(),
        credit: false,
    };
    let Some(place) = &state.place else {
        return nothing("Weather", "Choose a location");
    };
    match &state.reading {
        Some(reading) => Face {
            icon: reading.sky.icon(reading.day),
            temperature: units.degrees(reading.temperature),
            place: place.clone(),
            about: about(reading, reading.at.elapsed(), units),
            credit: true,
        },
        None if state.failed => nothing(place, "Not known now"),
        None => nothing(place, "Asking\u{2026}"),
    }
}

pub struct WeatherCard {
    pub root: gtk::Button,
    icon: gtk::Image,
    temperature: gtk::Label,
    place: gtk::Label,
    about: gtk::Label,
    credit: gtk::Label,
    units: Cell<Units>,
    state: RefCell<State>,
}

impl WeatherCard {
    pub fn new() -> Self {
        let root = gtk::Button::new();
        root.add_css_class("card");
        root.add_css_class("cp-weather");
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        line.set_halign(gtk::Align::Center);
        let icon = gtk::Image::new();
        icon.set_pixel_size(32);
        let temperature = gtk::Label::new(None);
        temperature.add_css_class("cp-temperature");
        line.append(&icon);
        line.append(&temperature);
        let small = |classes: &[&str]| {
            let label = gtk::Label::new(None);
            label.set_ellipsize(gtk::pango::EllipsizeMode::End);
            label.set_css_classes(classes);
            label
        };
        let place = small(&[]);
        let about = small(&["caption", "dim-label"]);
        let credit = small(&["caption", "dim-label"]);
        credit.set_text("Open-Meteo.com");
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.set_valign(gtk::Align::Center);
        content.append(&line);
        for label in [&place, &about, &credit] {
            content.append(label);
        }
        root.set_child(Some(&content));
        let card = Self {
            root,
            icon,
            temperature,
            place,
            about,
            credit,
            units: Cell::default(),
            state: RefCell::default(),
        };
        card.redraw();
        card
    }

    pub fn configure(&self, units: Units) {
        self.units.set(units);
        self.redraw();
    }

    pub fn show(&self, state: &State) {
        self.state.replace(state.clone());
        self.redraw();
    }

    /// Also when nothing but the age has changed.
    pub fn redraw(&self) {
        let face = face(&self.state.borrow(), self.units.get());
        self.icon.set_icon_name(Some(face.icon));
        self.temperature.set_text(&face.temperature);
        self.temperature.set_visible(!face.temperature.is_empty());
        self.place.set_text(&face.place);
        self.about.set_text(&face.about);
        self.credit.set_visible(face.credit);
        let words = [&face.place, &face.temperature, &face.about]
            .into_iter()
            .filter(|part| !part.is_empty())
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        let (short, opens) = if self.state.borrow().place.is_some() {
            ("Forecast", "Shows the forecast")
        } else {
            ("Weather settings", "Opens the weather settings")
        };
        self.root.set_tooltip_text(Some(short));
        self.root
            .update_property(&[Property::Label(&words), Property::Description(opens)]);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use halfling_services::weather::Sky;

    use super::*;

    #[test]
    fn the_card_says_what_is_known() {
        let mut state = State::default();
        assert_eq!(face(&state, Units::Metric).about, "Choose a location");
        state.place = Some("Springfield".into());
        assert_eq!(face(&state, Units::Metric).about, "Asking\u{2026}");
        state.failed = true;
        assert_eq!(face(&state, Units::Metric).about, "Not known now");
        let reading = Reading {
            temperature: -0.4,
            high: Some(3.0),
            low: Some(-10.0),
            sky: Sky::Clear,
            day: true,
            apparent: None,
            humidity: None,
            wind: None,
            wind_from: None,
            pressure: None,
            visibility: None,
            offset: chrono::TimeDelta::zero(),
            hours: Vec::new(),
            days: Vec::new(),
            at: Instant::now(),
        };
        state.reading = Some(reading.clone());
        // The last reading stays when there is no newer one.
        let shown = face(&state, Units::Metric);
        assert_eq!(
            (shown.temperature.as_str(), shown.about.as_str()),
            ("0\u{b0}", "Clear, 3\u{b0} / -10\u{b0}")
        );
        assert!(shown.credit);
        assert_eq!(face(&state, Units::American).temperature, "31\u{b0}");
        let old = Duration::from_secs(2 * 3600 + 60);
        assert_eq!(about(&reading, old, Units::Metric), "Clear, 2 h ago");
        assert_eq!(ago(Duration::from_secs(50 * 3600)), "2 days ago");
        let reading = Reading {
            low: None,
            ..reading
        };
        assert_eq!(about(&reading, Duration::ZERO, Units::Metric), "Clear");
    }
}
