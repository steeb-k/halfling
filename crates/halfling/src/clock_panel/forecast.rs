//! The page the weather card opens: today in detail and the days after it, in
//! the place of the clock, the calendar and the media.

use std::cell::{Cell, RefCell};

use chrono::NaiveDateTime;
use gtk::accessible::Property;
use gtk::prelude::*;
use halfling_services::weather::{Day, Reading, State};

use super::units::{Units, compass, sunburn};
use super::{SPACING, TARGET};
use crate::app::Msg;

/// Of the hours, one in so many, and how many of those.
const EVERY: usize = 3;
const HOURS: usize = 6;
/// Of a line of the details.
const COLUMNS: i32 = 3;

/// An hour or a day, from top to bottom.
#[derive(Debug, Clone, PartialEq)]
struct Column {
    name: String,
    icon: &'static str,
    value: String,
    /// The night's temperature, and how likely rain is; only of days.
    low: Option<String>,
    chance: Option<String>,
    words: String,
}

#[derive(Debug, Clone, PartialEq)]
struct Detail {
    name: &'static str,
    value: String,
    /// For who cannot see it, where the value has short forms.
    words: Option<String>,
}

/// What the page says.
#[derive(Debug, Clone, Default, PartialEq)]
struct Page {
    place: String,
    /// In the place of everything else, where nothing is known.
    nothing: Option<&'static str>,
    icon: &'static str,
    temperature: String,
    sky: String,
    about: String,
    hours: Vec<Column>,
    days: Vec<Column>,
    details: Vec<Detail>,
}

fn clock(at: NaiveDateTime, half_days: bool, short: bool) -> String {
    let format = match (half_days, short) {
        (true, true) => "%-I %p",
        (true, false) => "%-I:%M %p",
        (false, _) => "%H:%M",
    };
    at.format(format).to_string()
}

fn percent(value: f64) -> String {
    format!("{}%", value.round().clamp(0.0, 100.0) as i64)
}

fn day_column(day: &Day, today: bool, units: Units) -> Column {
    let degrees = |value: Option<f64>| value.map(|value| units.degrees(value));
    let (high, low) = (degrees(day.high), degrees(day.low));
    // Ten percent and less is a dry day.
    let chance = day.chance.filter(|chance| *chance > 10.0).map(percent);
    let mut words = if today {
        "Today".to_owned()
    } else {
        day.date.format("%A, %B %-d").to_string()
    };
    words = format!("{words}: {}", day.sky.words());
    for (what, value) in [("high", &high), ("low", &low), ("chance of rain", &chance)] {
        if let Some(value) = value {
            words = format!("{words}, {what} {value}");
        }
    }
    Column {
        name: if today {
            "Today".into()
        } else {
            day.date.format("%a").to_string()
        },
        icon: day.sky.icon(true),
        value: high.unwrap_or_else(|| "\u{2013}".into()),
        low,
        chance,
        words,
    }
}

fn details(reading: &Reading, today: Option<&Day>, units: Units, half_days: bool) -> Vec<Detail> {
    let plain = |name, value: Option<String>| {
        value.map(|value| Detail {
            name,
            value,
            words: None,
        })
    };
    let wind = reading.wind.map(|speed| {
        let speed = units.speed(speed);
        let (short, words) = reading.wind_from.map(compass).unzip();
        Detail {
            name: "Wind",
            value: short.map_or(speed.clone(), |from| format!("{speed} {from}")),
            words: words.map(|from| format!("{speed} from the {from}")),
        }
    });
    let rain = today.and_then(|day| {
        let amount = day.precipitation.filter(|amount| *amount > 0.0);
        let parts: Vec<_> = [day.chance.map(percent), amount.map(|a| units.amount(a))]
            .into_iter()
            .flatten()
            .collect();
        (!parts.is_empty()).then(|| parts.join(", "))
    });
    let uv = today.and_then(|day| day.uv).map(|index| {
        let index = index.max(0.0);
        format!("{} {}", index.round() as i64, sunburn(index))
    });
    let sun = today.and_then(|day| day.sun);
    let sun = sun.map(|(up, down)| (clock(up, half_days, false), clock(down, half_days, false)));
    let (up, down) = sun.unzip();
    [
        plain("Feels like", reading.apparent.map(|t| units.degrees(t))),
        wind,
        plain("Humidity", reading.humidity.map(percent)),
        plain("Precipitation", rain),
        plain("UV index", uv),
        plain("Pressure", reading.pressure.map(|p| units.pressure(p))),
        plain("Visibility", reading.visibility.map(|v| units.distance(v))),
        plain("Sunrise", up),
        plain("Sunset", down),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// `now` is by the clocks of the place.
fn page(state: &State, now: NaiveDateTime, units: Units, half_days: bool) -> Page {
    let place = state.place.clone().unwrap_or_default();
    let Some(reading) = &state.reading else {
        return Page {
            place,
            nothing: Some(if state.failed {
                "The weather is not known now"
            } else {
                "Asking for the weather\u{2026}"
            }),
            ..Page::default()
        };
    };
    // What is over by now does not show, if there has been no answer for long.
    let days: Vec<_> = reading
        .days
        .iter()
        .filter(|day| day.date >= now.date())
        .collect();
    let today = days.first().filter(|day| day.date == now.date()).copied();
    let hours = reading.hours.iter().filter(|hour| hour.at > now);
    let hours: Vec<_> = hours
        .step_by(EVERY)
        .take(HOURS)
        .map(|hour| {
            let (at, value) = (
                clock(hour.at, half_days, true),
                units.degrees(hour.temperature),
            );
            Column {
                words: format!("{at}: {}, {value}", hour.sky.words()),
                name: at,
                icon: hour.sky.icon(hour.day),
                value,
                low: None,
                chance: None,
            }
        })
        .collect();
    let old = super::weather::old(reading.at.elapsed());
    let about = old.or_else(|| {
        let (high, low) = today.and_then(|day| day.high.zip(day.low))?;
        Some(format!(
            "High {}, low {}",
            units.degrees(high),
            units.degrees(low)
        ))
    });
    Page {
        place,
        nothing: None,
        icon: reading.sky.icon(reading.day),
        temperature: units.degrees(reading.temperature),
        sky: reading.sky.words().into(),
        about: about.unwrap_or_default(),
        // Fewer would be too little to tell anything.
        hours: if hours.len() > 2 { hours } else { Vec::new() },
        days: days
            .iter()
            .map(|day| day_column(day, day.date == now.date(), units))
            .collect(),
        details: details(reading, today, units, half_days),
    }
}

fn label(text: &str, classes: &[&str]) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_css_classes(classes);
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    label
}

/// A card, or what is in one, that is read out as one thing.
fn group(orientation: gtk::Orientation, words: &str) -> gtk::Box {
    let root = gtk::Box::builder()
        .orientation(orientation)
        .accessible_role(gtk::AccessibleRole::Group)
        .build();
    root.update_property(&[Property::Label(words)]);
    root
}

fn columns(name: &str, columns: &[Column]) -> gtk::Box {
    let card = group(gtk::Orientation::Horizontal, name);
    card.add_css_class("card");
    card.add_css_class("cp-forecast");
    card.set_homogeneous(true);
    // A line for it only where some day has it.
    let rainy = columns.iter().any(|column| column.chance.is_some());
    for column in columns {
        let root = group(gtk::Orientation::Vertical, &column.words);
        root.set_spacing(4);
        root.append(&label(&column.name, &["caption", "dim-label"]));
        let icon = gtk::Image::from_icon_name(column.icon);
        icon.set_pixel_size(20);
        root.append(&icon);
        root.append(&label(&column.value, &["numeric"]));
        if let Some(low) = &column.low {
            root.append(&label(low, &["numeric", "dim-label"]));
        }
        if rainy {
            let chance = column.chance.as_deref().unwrap_or_default();
            root.append(&label(chance, &["caption", "numeric", "cp-chance"]));
        }
        card.append(&root);
    }
    card
}

pub struct ForecastPage {
    pub root: gtk::Box,
    pub back: gtk::Button,
    title: gtk::Label,
    scrolled: gtk::ScrolledWindow,
    content: gtk::Box,
    credit: gtk::Button,
    units: Cell<Units>,
    half_days: Cell<bool>,
    state: RefCell<State>,
    shown: RefCell<Option<Page>>,
}

impl ForecastPage {
    pub fn new(shell: &relm4::Sender<Msg>) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, SPACING);
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        let button = |icon: &str, name: &str| {
            let button = gtk::Button::from_icon_name(icon);
            button.add_css_class("flat");
            button.add_css_class("circular");
            button.set_size_request(TARGET, TARGET);
            button.set_tooltip_text(Some(name));
            button.update_property(&[Property::Label(name)]);
            button
        };
        let back = button("go-previous-symbolic", "Back");
        let settings = button("emblem-system-symbolic", "Weather settings");
        let to_shell = shell.clone();
        settings.connect_clicked(move |_| {
            // Fails only during shutdown.
            let _ = to_shell.send(Msg::WeatherSettings);
        });
        let title = label("", &["heading"]);
        title.set_hexpand(true);
        header.append(&back);
        header.append(&title);
        header.append(&settings);
        root.append(&header);

        let credit = gtk::Button::with_label("Weather data by Open-Meteo.com");
        credit.set_css_classes(&["flat", "link", "cp-credit"]);
        credit.set_halign(gtk::Align::Center);
        credit.set_accessible_role(gtk::AccessibleRole::Link);
        credit.set_tooltip_text(Some(halfling_services::weather::SOURCE));
        let to_shell = shell.clone();
        credit.connect_clicked(move |_| {
            let _ = to_shell.send(Msg::WeatherSource);
        });
        let content = gtk::Box::new(gtk::Orientation::Vertical, SPACING);
        let inside = gtk::Box::new(gtk::Orientation::Vertical, 4);
        inside.append(&content);
        inside.append(&credit);
        // As tall as the other page: what does not fit scrolls.
        let scrolled = gtk::ScrolledWindow::new();
        scrolled.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scrolled.set_vexpand(true);
        scrolled.set_child(Some(&inside));
        root.append(&scrolled);
        Self {
            root,
            back,
            title,
            scrolled,
            content,
            credit,
            units: Cell::default(),
            half_days: Cell::new(false),
            state: RefCell::default(),
            shown: RefCell::default(),
        }
    }

    pub fn configure(&self, units: Units, half_days: bool) {
        self.units.set(units);
        self.half_days.set(half_days);
        self.redraw();
    }

    pub fn show(&self, state: &State) {
        self.state.replace(state.clone());
        self.redraw();
    }

    pub fn to_top(&self) {
        self.scrolled.vadjustment().set_value(0.0);
    }

    /// Also when nothing but the time has changed.
    pub fn redraw(&self) {
        let page = {
            let state = self.state.borrow();
            let now = state.reading.as_ref().map(Reading::now_there);
            page(
                &state,
                now.unwrap_or_default(),
                self.units.get(),
                self.half_days.get(),
            )
        };
        if self.shown.borrow().as_ref() == Some(&page) {
            return;
        }
        self.fill(&page);
        self.shown.replace(Some(page));
    }

    fn fill(&self, page: &Page) {
        self.title.set_text(&page.place);
        while let Some(child) = self.content.first_child() {
            self.content.remove(&child);
        }
        self.credit.set_visible(page.nothing.is_none());
        if let Some(words) = page.nothing {
            let words = label(words, &["dim-label"]);
            words.set_margin_top(SPACING);
            self.content.append(&words);
            return;
        }

        let parts = [&page.temperature, &page.sky, &page.about].map(String::as_str);
        let said: Vec<_> = parts.into_iter().filter(|part| !part.is_empty()).collect();
        let now = group(
            gtk::Orientation::Horizontal,
            &format!("Now: {}", said.join(", ")),
        );
        now.set_spacing(SPACING);
        now.set_halign(gtk::Align::Center);
        let icon = gtk::Image::from_icon_name(page.icon);
        icon.set_pixel_size(48);
        now.append(&icon);
        now.append(&label(&page.temperature, &["cp-time"]));
        let words = gtk::Box::new(gtk::Orientation::Vertical, 2);
        words.set_valign(gtk::Align::Center);
        for (text, classes) in [
            (&page.sky, &[][..]),
            (&page.about, &["caption", "dim-label"]),
        ] {
            if !text.is_empty() {
                let label = label(text, classes);
                label.set_xalign(0.0);
                words.append(&label);
            }
        }
        now.append(&words);
        self.content.append(&now);

        if !page.hours.is_empty() {
            self.content.append(&columns("Next hours", &page.hours));
        }
        if !page.days.is_empty() {
            self.content.append(&columns("Next days", &page.days));
        }
        if !page.details.is_empty() {
            let grid = gtk::Grid::builder()
                .column_homogeneous(true)
                .row_spacing(8)
                .column_spacing(4)
                .build();
            grid.add_css_class("card");
            grid.add_css_class("cp-details");
            for (at, detail) in (0..).zip(&page.details) {
                let words = detail.words.as_ref().unwrap_or(&detail.value);
                let cell = group(
                    gtk::Orientation::Vertical,
                    &format!("{}: {words}", detail.name),
                );
                cell.append(&label(detail.name, &["caption", "dim-label"]));
                cell.append(&label(&detail.value, &["numeric"]));
                grid.attach(&cell, at % COLUMNS, at / COLUMNS, 1, 1);
            }
            self.content.append(&grid);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use chrono::TimeDelta;
    use halfling_services::weather::{Hour, Sky};

    use super::*;

    fn at(text: &str) -> NaiveDateTime {
        text.parse().unwrap()
    }

    fn state() -> State {
        let start = at("2027-01-01T16:00:00");
        let day = |n: i64| Day {
            date: start.date() + TimeDelta::days(n),
            sky: Sky::Rain,
            high: Some(5.0),
            low: (n != 1).then_some(-4.0),
            chance: Some(if n == 0 { 60.0 } else { 5.0 }),
            precipitation: Some(2.5),
            uv: Some(1.6),
            sun: Some((at("2027-01-01T07:20:00"), at("2027-01-01T16:45:00"))),
        };
        State {
            place: Some("Springfield".into()),
            reading: Some(Reading {
                temperature: 4.0,
                high: Some(5.0),
                low: Some(-4.0),
                sky: Sky::Overcast,
                day: true,
                apparent: Some(1.0),
                humidity: Some(40.0),
                wind: Some(16.1),
                wind_from: Some(315.0),
                pressure: None,
                visibility: Some(24140.0),
                offset: TimeDelta::hours(-7),
                hours: (0..24)
                    .map(|n| Hour {
                        at: start + TimeDelta::hours(n),
                        temperature: n as f64,
                        sky: Sky::Clear,
                        day: false,
                    })
                    .collect(),
                days: (0..7).map(day).collect(),
                at: Instant::now(),
            }),
            failed: false,
        }
    }

    #[test]
    fn today_and_the_days_after_it() {
        let page = page(&state(), at("2027-01-01T16:20:00"), Units::American, true);
        assert_eq!(page.temperature, "39\u{b0}");
        assert_eq!(page.about, "High 41\u{b0}, low 25\u{b0}");
        let hours: Vec<_> = page.hours.iter().map(|hour| hour.name.as_str()).collect();
        assert_eq!(hours, ["5 PM", "8 PM", "11 PM", "2 AM", "5 AM", "8 AM"]);
        let days: Vec<_> = page.days.iter().map(|day| day.name.as_str()).collect();
        assert_eq!(days, ["Today", "Sat", "Sun", "Mon", "Tue", "Wed", "Thu"]);
        assert_eq!(
            page.days[0].words,
            "Today: Rain, high 41\u{b0}, low 25\u{b0}, chance of rain 60%"
        );
        assert_eq!(
            page.days[1].words,
            "Saturday, January 2: Rain, high 41\u{b0}"
        );
        let detail = |name: &str| {
            let detail = page.details.iter().find(|detail| detail.name == name);
            detail.map(|detail| detail.value.as_str())
        };
        assert_eq!(detail("Wind"), Some("10 mph NW"));
        assert_eq!(detail("Precipitation"), Some("60%, 0.10 in"));
        assert_eq!(detail("UV index"), Some("2 Low"));
        assert_eq!(detail("Sunrise"), Some("7:20 AM"));
        // What is not known is not there.
        assert_eq!(detail("Pressure"), None);
    }

    #[test]
    fn what_is_over_does_not_show() {
        let of = |now: &str| page(&state(), at(now), Units::Metric, false);
        let later = of("2027-01-02T03:00:00");
        assert_eq!(later.days.len(), 6);
        assert_eq!(later.days[0].name, "Today");
        assert_eq!(later.hours[0].name, "04:00");
        assert_eq!(later.hours.len(), 4);
        let much_later = of("2027-01-20T03:00:00");
        assert!(much_later.days.is_empty() && much_later.hours.is_empty());
        assert!(much_later.about.is_empty());
        assert!(
            much_later
                .details
                .iter()
                .all(|detail| detail.name != "Sunset")
        );
    }

    #[test]
    fn without_a_reading_it_says_so() {
        let mut state = State {
            reading: None,
            ..state()
        };
        let words = |state: &State| {
            page(state, NaiveDateTime::default(), Units::Metric, false)
                .nothing
                .unwrap()
        };
        assert!(words(&state).starts_with("Asking"));
        state.failed = true;
        assert!(words(&state).contains("not known"));
    }
}
