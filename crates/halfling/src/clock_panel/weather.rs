//! The weather beside the clock. Pressing it opens the settings the city is
//! chosen in, whether there is one or not.

use std::cell::{Cell, RefCell};
use std::time::Duration;

use gtk::accessible::Property;
use gtk::prelude::*;
use halfling_config::WeatherUnits;
use halfling_services::weather::{Reading, State, fahrenheit};

use crate::app::Msg;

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

fn degrees(celsius: f64, in_fahrenheit: bool) -> String {
    let value = if in_fahrenheit {
        fahrenheit(celsius)
    } else {
        celsius
    };
    // No "-0".
    format!("{}\u{b0}", value.round() as i64)
}

fn ago(age: Duration) -> String {
    let hours = age.as_secs() / 3600;
    if hours < 48 {
        format!("{} h ago", hours.max(1))
    } else {
        format!("{} days ago", hours / 24)
    }
}

fn about(reading: &Reading, age: Duration, in_fahrenheit: bool) -> String {
    let words = reading.sky.words();
    if age >= OLD {
        return format!("{words}, {}", ago(age));
    }
    match (reading.high, reading.low) {
        (Some(high), Some(low)) => format!(
            "{words}, {} / {}",
            degrees(high, in_fahrenheit),
            degrees(low, in_fahrenheit)
        ),
        _ => words.into(),
    }
}

fn face(state: &State, in_fahrenheit: bool) -> Face {
    let nothing = |place: &str, about: &str| Face {
        icon: "weather-few-clouds-symbolic",
        temperature: String::new(),
        place: place.into(),
        about: about.into(),
        credit: false,
    };
    let Some(place) = &state.place else {
        return nothing("Weather", "Choose a city");
    };
    match &state.reading {
        Some(reading) => Face {
            icon: reading.sky.icon(reading.day),
            temperature: degrees(reading.temperature, in_fahrenheit),
            place: place.clone(),
            about: about(reading, reading.at.elapsed(), in_fahrenheit),
            credit: true,
        },
        None if state.failed => nothing(place, "Not known now"),
        None => nothing(place, "Asking\u{2026}"),
    }
}

/// Whether temperatures are in Fahrenheit where the user lives.
fn locale_has_fahrenheit() -> bool {
    // glibc's, which its headers do not name for programs.
    const MEASUREMENT: libc::nl_item = 0xB_0000;
    // SAFETY: the item is there in every glibc locale, and points to a byte.
    let system = unsafe { *libc::nl_langinfo(MEASUREMENT) };
    // 1 is metric, 2 what the United States use.
    system == 2
}

pub struct WeatherCard {
    pub root: gtk::Button,
    icon: gtk::Image,
    temperature: gtk::Label,
    place: gtk::Label,
    about: gtk::Label,
    credit: gtk::Label,
    fahrenheit: Cell<bool>,
    state: RefCell<State>,
}

impl WeatherCard {
    pub fn new(shell: &relm4::Sender<Msg>) -> Self {
        let root = gtk::Button::new();
        root.add_css_class("card");
        root.add_css_class("cp-weather");
        let shell = shell.clone();
        root.connect_clicked(move |_| {
            // Fails only during shutdown.
            let _ = shell.send(Msg::WeatherClicked);
        });
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        line.set_halign(gtk::Align::Center);
        line.set_vexpand(true);
        line.set_valign(gtk::Align::End);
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
        about.set_valign(gtk::Align::Start);
        credit.set_vexpand(true);
        credit.set_valign(gtk::Align::Start);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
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
            fahrenheit: Cell::new(false),
            state: RefCell::default(),
        };
        card.redraw();
        card
    }

    pub fn configure(&self, units: WeatherUnits) {
        self.fahrenheit.set(match units {
            WeatherUnits::Auto => locale_has_fahrenheit(),
            WeatherUnits::Celsius => false,
            WeatherUnits::Fahrenheit => true,
        });
        self.redraw();
    }

    pub fn show(&self, state: &State) {
        self.state.replace(state.clone());
        self.redraw();
    }

    /// Also when nothing but the age has changed.
    pub fn redraw(&self) {
        let face = face(&self.state.borrow(), self.fahrenheit.get());
        self.icon.set_icon_name(Some(face.icon));
        self.temperature.set_text(&face.temperature);
        self.temperature.set_visible(!face.temperature.is_empty());
        self.place.set_text(&face.place);
        self.about.set_text(&face.about);
        // Keeps its place, so that the card does not change its height.
        self.credit.set_opacity(if face.credit { 1.0 } else { 0.0 });
        let words = [&face.place, &face.temperature, &face.about]
            .into_iter()
            .filter(|part| !part.is_empty())
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        self.root.set_tooltip_text(Some("Weather settings"));
        self.root.update_property(&[
            Property::Label(&words),
            Property::Description("Opens the weather settings"),
        ]);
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
        assert_eq!(face(&state, false).about, "Choose a city");
        state.place = Some("Springfield".into());
        assert_eq!(face(&state, false).about, "Asking\u{2026}");
        state.failed = true;
        assert_eq!(face(&state, false).about, "Not known now");
        let mut reading = Reading {
            temperature: -0.4,
            high: Some(3.0),
            low: Some(-10.0),
            sky: Sky::Clear,
            day: true,
            at: Instant::now(),
        };
        state.reading = Some(reading);
        // The last reading stays when there is no newer one.
        let shown = face(&state, false);
        assert_eq!(
            (shown.temperature.as_str(), shown.about.as_str()),
            ("0\u{b0}", "Clear, 3\u{b0} / -10\u{b0}")
        );
        assert!(shown.credit);
        assert_eq!(face(&state, true).temperature, "31\u{b0}");
        let old = Duration::from_secs(2 * 3600 + 60);
        assert_eq!(about(&reading, old, false), "Clear, 2 h ago");
        assert_eq!(ago(Duration::from_secs(50 * 3600)), "2 days ago");
        reading.low = None;
        assert_eq!(about(&reading, Duration::ZERO, false), "Clear");
    }
}
