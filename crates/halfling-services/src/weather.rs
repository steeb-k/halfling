//! The weather at a chosen place, from Open-Meteo. Nothing is asked while no
//! place is chosen, and then only for that place.
//!
//! curl does the asking: it is a program of its own, so that neither its
//! answer nor its cryptography is the shell's concern until there is a short
//! text to read.

use std::cell::{Cell, RefCell};
use std::ffi::OsStr;
use std::rc::Rc;
use std::time::{Duration, Instant};

use chrono::{NaiveDate, NaiveDateTime, TimeDelta, Utc};
use serde::Deserialize;

use crate::store::Store;
use crate::{Subscription, plain};

/// How old a reading gets before there is a new one.
const FRESH: Duration = Duration::from_secs(30 * 60);
/// After a failure, for the panel being opened again and again.
const PATIENCE: Duration = Duration::from_secs(60);
/// The longest answer read, in bytes.
const MOST: usize = 128 * 1024;
const MOST_TEXT: usize = 80;
/// How far ahead to ask for.
const HOURS: usize = 24;
const DAYS: usize = 7;
/// What to credit, and where it is.
pub const SOURCE: &str = "https://open-meteo.com/";

#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub name: String,
    pub latitude: f64,
    pub longitude: f64,
}

/// Temperatures are in degrees Celsius.
#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    pub temperature: f64,
    pub high: Option<f64>,
    pub low: Option<f64>,
    pub sky: Sky,
    pub day: bool,
    /// What it feels like.
    pub apparent: Option<f64>,
    /// In percent.
    pub humidity: Option<f64>,
    /// In kilometers an hour.
    pub wind: Option<f64>,
    /// Where the wind comes from, in degrees from north.
    pub wind_from: Option<f64>,
    /// At sea level, in hectopascals.
    pub pressure: Option<f64>,
    /// In meters.
    pub visibility: Option<f64>,
    /// How far the clocks of the place are ahead of UTC.
    pub offset: TimeDelta,
    /// The next day, hour by hour, by the clocks of the place.
    pub hours: Vec<Hour>,
    /// From the day it was asked for, in order.
    pub days: Vec<Day>,
    /// When it was asked for.
    pub at: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hour {
    pub at: NaiveDateTime,
    pub temperature: f64,
    pub sky: Sky,
    pub day: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Day {
    pub date: NaiveDate,
    pub sky: Sky,
    pub high: Option<f64>,
    pub low: Option<f64>,
    /// How likely rain or snow is, in percent.
    pub chance: Option<f64>,
    /// How much of it comes down, in millimeters.
    pub precipitation: Option<f64>,
    pub uv: Option<f64>,
    /// Sunrise and sunset, where the sun does both.
    pub sun: Option<(NaiveDateTime, NaiveDateTime)>,
}

impl Reading {
    /// What the clocks of the place show.
    pub fn now_there(&self) -> NaiveDateTime {
        Utc::now().naive_utc() + self.offset
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    /// The name of the place chosen.
    pub place: Option<String>,
    pub reading: Option<Reading>,
    /// Whether the last time it was asked for there was no answer.
    pub failed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sky {
    Clear,
    FewClouds,
    Overcast,
    Fog,
    Drizzle,
    Rain,
    Showers,
    Snow,
    Storm,
    Unknown,
}

impl Sky {
    /// From the WMO's weather codes, as Open-Meteo uses them.
    fn from_code(code: u32) -> Self {
        match code {
            0 => Self::Clear,
            1 | 2 => Self::FewClouds,
            3 => Self::Overcast,
            45 | 48 => Self::Fog,
            51..=57 => Self::Drizzle,
            61..=67 => Self::Rain,
            80..=82 => Self::Showers,
            71..=77 | 85 | 86 => Self::Snow,
            95..=99 => Self::Storm,
            _ => Self::Unknown,
        }
    }

    pub fn words(self) -> &'static str {
        match self {
            Self::Clear => "Clear",
            Self::FewClouds => "Partly cloudy",
            Self::Overcast => "Overcast",
            Self::Fog => "Fog",
            Self::Drizzle => "Drizzle",
            Self::Rain => "Rain",
            Self::Showers => "Showers",
            Self::Snow => "Snow",
            Self::Storm => "Thunderstorm",
            Self::Unknown => "Unknown",
        }
    }

    pub fn icon(self, day: bool) -> &'static str {
        match (self, day) {
            (Self::Clear, true) => "weather-clear-symbolic",
            (Self::Clear, false) => "weather-clear-night-symbolic",
            (Self::FewClouds, true) => "weather-few-clouds-symbolic",
            (Self::FewClouds, false) => "weather-few-clouds-night-symbolic",
            (Self::Overcast, _) => "weather-overcast-symbolic",
            (Self::Fog, _) => "weather-fog-symbolic",
            (Self::Drizzle | Self::Showers, _) => "weather-showers-scattered-symbolic",
            (Self::Rain, _) => "weather-showers-symbolic",
            (Self::Snow, _) => "weather-snow-symbolic",
            (Self::Storm, _) => "weather-storm-symbolic",
            (Self::Unknown, _) => "weather-severe-alert-symbolic",
        }
    }
}

pub fn fahrenheit(celsius: f64) -> f64 {
    celsius * 9.0 / 5.0 + 32.0
}

/// Gets a text, or why there is none. `url` is one made here, of nothing that
/// needs quoting.
fn get(url: &str, then: impl FnOnce(Result<String, String>) + 'static) {
    let arguments = [
        // Nobody's settings, and a user agent that says nothing of the user.
        "curl",
        "--disable",
        "--silent",
        "--show-error",
        "--fail",
        "--compressed",
        "--proto",
        "=https",
        "--connect-timeout",
        "10",
        "--max-time",
        "20",
        "--max-filesize",
        "131072",
        "--user-agent",
        "halfling",
        // The address by the input: arguments can be read by other users.
        "--config",
        "-",
    ]
    .map(OsStr::new);
    let flags = gio::SubprocessFlags::STDIN_PIPE
        | gio::SubprocessFlags::STDOUT_PIPE
        | gio::SubprocessFlags::STDERR_PIPE;
    let process = match gio::Subprocess::newv(&arguments, flags) {
        Ok(process) => process,
        Err(error) => return then(Err(format!("cannot run curl: {error}"))),
    };
    let input = format!("url = \"{url}\"\n");
    let running = process.clone();
    process.communicate_utf8_async(Some(input), gio::Cancellable::NONE, move |answer| {
        then(match answer {
            Ok((Some(text), _)) if running.is_successful() && text.len() <= MOST => Ok(text.into()),
            Ok((_, errors)) => Err(errors.map_or_else(String::new, |text| text.trim().into())),
            Err(error) => Err(error.to_string()),
        });
    });
}

#[derive(Deserialize)]
struct Forecast {
    current: Current,
    #[serde(default)]
    hourly: Hourly,
    #[serde(default)]
    daily: Daily,
    #[serde(default)]
    utc_offset_seconds: i32,
}

#[derive(Deserialize)]
struct Current {
    temperature_2m: f64,
    weather_code: u32,
    is_day: u8,
    apparent_temperature: Option<f64>,
    relative_humidity_2m: Option<f64>,
    wind_speed_10m: Option<f64>,
    wind_direction_10m: Option<f64>,
    pressure_msl: Option<f64>,
    visibility: Option<f64>,
}

/// A list for each thing, all in the order of `time`.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Hourly {
    time: Vec<String>,
    temperature_2m: Vec<Option<f64>>,
    weather_code: Vec<Option<u32>>,
    is_day: Vec<Option<u8>>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Daily {
    time: Vec<String>,
    weather_code: Vec<Option<u32>>,
    temperature_2m_max: Vec<Option<f64>>,
    temperature_2m_min: Vec<Option<f64>>,
    precipitation_probability_max: Vec<Option<f64>>,
    precipitation_sum: Vec<Option<f64>>,
    uv_index_max: Vec<Option<f64>>,
    sunrise: Vec<Option<String>>,
    sunset: Vec<Option<String>>,
}

/// As it writes times: without seconds or zone.
fn time(text: &str) -> Option<NaiveDateTime> {
    NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M").ok()
}

fn nth<T: Clone>(list: &[Option<T>], at: usize) -> Option<T> {
    list.get(at).cloned().flatten()
}

impl Hourly {
    fn read(&self) -> Vec<Hour> {
        let hour = |(at, text): (usize, &String)| {
            Some(Hour {
                at: time(text)?,
                temperature: nth(&self.temperature_2m, at)?,
                sky: Sky::from_code(nth(&self.weather_code, at)?),
                day: nth(&self.is_day, at) != Some(0),
            })
        };
        let hours = self.time.iter().enumerate().take(HOURS);
        hours.filter_map(hour).collect()
    }
}

impl Daily {
    fn read(&self) -> Vec<Day> {
        let day = |(at, text): (usize, &String)| {
            let date: NaiveDate = text.parse().ok()?;
            let sun = |list: &[Option<String>]| {
                // There is a made up time of another day where it does not.
                time(&nth(list, at)?).filter(|time| time.date() == date)
            };
            Some(Day {
                date,
                sky: Sky::from_code(nth(&self.weather_code, at)?),
                high: nth(&self.temperature_2m_max, at),
                low: nth(&self.temperature_2m_min, at),
                chance: nth(&self.precipitation_probability_max, at),
                precipitation: nth(&self.precipitation_sum, at),
                uv: nth(&self.uv_index_max, at),
                sun: sun(&self.sunrise)
                    .zip(sun(&self.sunset))
                    .filter(|(up, down)| up < down),
            })
        };
        let days = self.time.iter().enumerate().take(DAYS);
        days.filter_map(day).collect()
    }
}

/// To about a kilometer: the weather is no finer.
fn forecast_url(place: &Place) -> String {
    format!(
        "https://api.open-meteo.com/v1/forecast?latitude={:.2}&longitude={:.2}\
         &current=temperature_2m,weather_code,is_day,apparent_temperature,\
         relative_humidity_2m,wind_speed_10m,wind_direction_10m,pressure_msl,visibility\
         &hourly=temperature_2m,weather_code,is_day&forecast_hours={HOURS}\
         &daily=weather_code,temperature_2m_max,temperature_2m_min,\
         precipitation_probability_max,precipitation_sum,uv_index_max,sunrise,sunset\
         &forecast_days={DAYS}&timezone=auto",
        place.latitude, place.longitude
    )
}

fn read_forecast(text: &str, at: Instant) -> Result<Reading, String> {
    let forecast: Forecast = serde_json::from_str(text).map_err(|error| error.to_string())?;
    let first = |days: &[Option<f64>]| days.first().copied().flatten();
    Ok(Reading {
        temperature: forecast.current.temperature_2m,
        high: first(&forecast.daily.temperature_2m_max),
        low: first(&forecast.daily.temperature_2m_min),
        sky: Sky::from_code(forecast.current.weather_code),
        day: forecast.current.is_day != 0,
        apparent: forecast.current.apparent_temperature,
        humidity: forecast.current.relative_humidity_2m,
        wind: forecast.current.wind_speed_10m,
        wind_from: forecast.current.wind_direction_10m,
        pressure: forecast.current.pressure_msl,
        visibility: forecast.current.visibility,
        offset: TimeDelta::seconds(forecast.utc_offset_seconds.into()),
        hours: forecast.hourly.read(),
        days: forecast.daily.read(),
        at,
    })
}

#[derive(Deserialize)]
struct Found {
    #[serde(default)]
    results: Vec<FoundPlace>,
}

#[derive(Deserialize)]
struct FoundPlace {
    name: String,
    latitude: f64,
    longitude: f64,
    admin1: Option<String>,
    country: Option<String>,
}

/// A place by its city alone, and where that is.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub place: Place,
    pub within: String,
}

fn text(value: &str) -> String {
    plain(&value.trim().chars().take(MOST_TEXT).collect::<String>())
}

fn read_places(answer: &str) -> Result<Vec<Candidate>, String> {
    let found: Found = serde_json::from_str(answer).map_err(|error| error.to_string())?;
    let candidate = |found: FoundPlace| {
        let within: Vec<_> = [found.admin1, found.country]
            .into_iter()
            .flatten()
            .map(|part| text(&part))
            .filter(|part| !part.is_empty())
            .collect();
        Candidate {
            place: Place {
                name: text(&found.name),
                latitude: found.latitude,
                longitude: found.longitude,
            },
            within: within.join(", "),
        }
    };
    Ok(found.results.into_iter().take(10).map(candidate).collect())
}

fn search_url(city: &str) -> String {
    let city: String = city.trim().chars().take(MOST_TEXT).collect();
    let name = glib::Uri::escape_string(&city, None, false);
    format!(
        "https://geocoding-api.open-meteo.com/v1/search?name={name}&count=10&language=en&format=json"
    )
}

/// Looks for cities of this name.
pub fn search(city: &str, then: impl FnOnce(Result<Vec<Candidate>, String>) + 'static) {
    get(&search_url(city), |answer| {
        then(answer.and_then(|answer| read_places(&answer)));
    });
}

struct Inner {
    store: Store<State>,
    place: RefCell<Option<Place>>,
    state: RefCell<State>,
    /// When it was last asked for, answered or not.
    asked: Cell<Option<Instant>>,
    /// Counts the places, so that an answer for an earlier one is dropped.
    turn: Cell<u64>,
    timer: RefCell<Option<glib::SourceId>>,
}

#[derive(Clone)]
pub struct Weather(Rc<Inner>);

/// Whether to ask, by how long ago that was last done.
fn due(asked: Option<Duration>, failed: bool) -> bool {
    asked.is_none_or(|ago| ago >= if failed { PATIENCE } else { FRESH })
}

fn ask(inner: &Rc<Inner>) {
    let Some(url) = inner.place.borrow().as_ref().map(forecast_url) else {
        return;
    };
    let now = Instant::now();
    inner.asked.set(Some(now));
    let (weak, turn) = (Rc::downgrade(inner), inner.turn.get());
    get(&url, move |answer| {
        let Some(inner) = weak.upgrade().filter(|inner| inner.turn.get() == turn) else {
            return;
        };
        {
            let mut state = inner.state.borrow_mut();
            match answer.and_then(|answer| read_forecast(&answer, now)) {
                Ok(reading) => {
                    state.reading = Some(reading);
                    state.failed = false;
                }
                Err(error) => {
                    log::info!("no weather: {error}");
                    state.failed = true;
                }
            }
        }
        inner.store.refresh();
    });
}

impl Weather {
    pub(crate) fn new() -> Self {
        let inner = Rc::new(Inner {
            store: Store::new(),
            place: RefCell::default(),
            state: RefCell::default(),
            asked: Cell::new(None),
            turn: Cell::new(0),
            timer: RefCell::default(),
        });
        let weak = Rc::downgrade(&inner);
        inner.store.set_reader(move || {
            weak.upgrade()
                .map(|inner| inner.state.borrow().clone())
                .unwrap_or_default()
        });
        Self(inner)
    }

    pub fn state(&self) -> State {
        self.0.store.get()
    }

    pub fn subscribe(&self, callback: impl Fn(&State) + 'static) -> Subscription {
        self.0.store.subscribe(callback)
    }

    /// The place to tell the weather of, if any.
    pub fn set_place(&self, place: Option<Place>) {
        let inner = &self.0;
        if *inner.place.borrow() == place {
            return;
        }
        inner.turn.set(inner.turn.get() + 1);
        inner.asked.set(None);
        if let Some(timer) = inner.timer.take() {
            timer.remove();
        }
        inner.state.replace(State {
            place: place.as_ref().map(|place| text(&place.name)),
            ..State::default()
        });
        let some = place.is_some();
        inner.place.replace(place);
        inner.store.refresh();
        if some {
            ask(inner);
            let weak = Rc::downgrade(inner);
            inner
                .timer
                .replace(Some(glib::timeout_add_local(FRESH, move || {
                    let Some(inner) = weak.upgrade() else {
                        return glib::ControlFlow::Break;
                    };
                    ask(&inner);
                    glib::ControlFlow::Continue
                })));
        }
    }

    /// Somebody looks at it: asks anew if what there is has become old.
    pub fn look(&self) {
        let asked = self.0.asked.get().map(|at| at.elapsed());
        if due(asked, self.0.state.borrow().failed) {
            ask(&self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_forecast_is_read() {
        let now = Instant::now();
        let text = r#"{"latitude":1.5,"current":{"time":"2027-01-01T09:00","interval":900,
            "temperature_2m":-3.4,"weather_code":71,"is_day":0},
            "daily":{"time":["2027-01-01"],"temperature_2m_max":[1.2],"temperature_2m_min":[null]}}"#;
        let reading = read_forecast(text, now).unwrap();
        assert_eq!(
            reading,
            Reading {
                temperature: -3.4,
                high: Some(1.2),
                low: None,
                sky: Sky::Snow,
                day: false,
                apparent: None,
                humidity: None,
                wind: None,
                wind_from: None,
                pressure: None,
                visibility: None,
                offset: TimeDelta::zero(),
                hours: Vec::new(),
                days: Vec::new(),
                at: now,
            }
        );
        // Without the day's extremes it still is one.
        let text = r#"{"current":{"temperature_2m":20,"weather_code":1234,"is_day":1}}"#;
        assert_eq!(read_forecast(text, now).unwrap().sky, Sky::Unknown);
        for text in ["", "{}", "<html>", r#"{"error":true,"reason":"no"}"#] {
            assert!(read_forecast(text, now).is_err(), "{text}");
        }
    }

    #[test]
    fn the_days_and_hours_are_read() {
        let text = r#"{"utc_offset_seconds":-25200,
            "current":{"temperature_2m":4,"weather_code":3,"is_day":1,"apparent_temperature":1.5,
                "relative_humidity_2m":40,"wind_speed_10m":12.3,"wind_direction_10m":315,
                "pressure_msl":1013.2,"visibility":24140},
            "hourly":{"time":["2027-01-01T16:00","2027-01-01T17:00","?"],
                "temperature_2m":[4,null,3],"weather_code":[3,3,3],"is_day":[1,0,0]},
            "daily":{"time":["2027-01-01","2027-01-02","2027-01-03"],"weather_code":[3,71,null],
                "temperature_2m_max":[5,1],"temperature_2m_min":[-4,-9],
                "precipitation_probability_max":[10,null],"precipitation_sum":[0,2.5],
                "uv_index_max":[1.9,2],
                "sunrise":["2027-01-01T07:20","2027-01-02T00:00"],
                "sunset":["2027-01-01T16:45","2027-01-03T00:00"]}}"#;
        let reading = read_forecast(text, Instant::now()).unwrap();
        assert_eq!(reading.offset, TimeDelta::hours(-7));
        assert_eq!(reading.visibility, Some(24140.0));
        // What has a gap in what matters is left out.
        assert_eq!(reading.hours.len(), 1);
        assert_eq!(reading.hours[0].at, time("2027-01-01T16:00").unwrap());
        assert_eq!(reading.days.len(), 2);
        assert_eq!(
            reading.days[0].sun.unwrap().0,
            time("2027-01-01T07:20").unwrap()
        );
        let second = &reading.days[1];
        assert_eq!((second.sky, second.low), (Sky::Snow, Some(-9.0)));
        // A day on which the sun does not set.
        assert_eq!((second.chance, second.sun), (None, None));
    }

    #[test]
    fn cities_are_read() {
        let text = r#"{"results":[{"id":1,"name":"Springfield","latitude":39.8,"longitude":-89.64,
            "admin1":"Illinois","country":"United States"},
            {"name":"A\nB","latitude":1,"longitude":2}]}"#;
        let found = read_places(text).unwrap();
        assert_eq!(found[0].place.name, "Springfield");
        assert_eq!(found[0].within, "Illinois, United States");
        assert_eq!(
            (found[1].place.name.as_str(), found[1].within.as_str()),
            ("A\u{fffd}B", "")
        );
        // What it answers when it knows of none.
        assert_eq!(read_places(r#"{"generationtime_ms":0.5}"#).unwrap(), []);
    }

    #[test]
    fn addresses_hold_nothing_but_the_place() {
        let url = forecast_url(&Place {
            name: "Somewhere".into(),
            latitude: 39.73915,
            longitude: -104.9847,
        });
        assert!(url.contains("latitude=39.74&longitude=-104.98&"));
        assert!(!url.contains("Somewhere"));
        // Nothing typed gets out of the quotes or into another parameter.
        let url = search_url(" São \"a\"\n&x=\\1 ");
        assert!(url.contains("name=S%C3%A3o%20%22a%22%0A%26x%3D%5C1&count"));
    }

    #[test]
    fn it_is_asked_for_rarely() {
        assert!(due(None, false));
        assert!(!due(Some(Duration::from_secs(1700)), false));
        assert!(due(Some(FRESH), false));
        assert!(!due(Some(Duration::from_secs(30)), true));
        assert!(due(Some(PATIENCE), true));
    }
}
