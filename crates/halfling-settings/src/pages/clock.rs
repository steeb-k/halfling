//! The Info Panel: the clock on the bar, and the calendar and weather in the
//! panel behind it.

use std::rc::Rc;

use adw::prelude::*;

use halfling_config::WeatherUnits;

use super::View;
use super::clock_format::{self, ClockFormat};
use super::clock_weather::{self, Rows};
use crate::bind::{Group, Kind, Options, Setting};
use crate::store::Store;

pub const SETTINGS: &[Setting] = &[Setting {
    key: &["bar", "clock", "timezone"],
    title: "Time zone",
    subtitle: "In the Info Panel. The bar always has the system\u{2019}s time",
    kind: Kind::Choice {
        options: Options::TimeZones,
        get: |config| config.bar.clock.timezone.clone(),
    },
}];

pub const UNITS: &[Setting] = &[Setting {
    key: &["weather", "units"],
    title: "Units",
    subtitle: "Automatic is what the region uses",
    kind: Kind::Choice {
        options: Options::Fixed(&[
            ("auto", "Automatic"),
            ("celsius", "Celsius, metric"),
            ("fahrenheit", "Fahrenheit, miles and inches"),
        ]),
        get: |config| {
            match config.weather.units {
                WeatherUnits::Auto => "auto",
                WeatherUnits::Celsius => "celsius",
                WeatherUnits::Fahrenheit => "fahrenheit",
            }
            .into()
        },
    },
}];

pub fn keys() -> Vec<Vec<&'static str>> {
    let mut keys = super::listed(SETTINGS.iter().chain(UNITS));
    keys.extend(clock_weather::KEYS.map(<[_]>::to_vec));
    keys.extend(clock_format::KEYS.map(<[_]>::to_vec));
    keys
}

pub fn build(store: &Rc<Store>, written: Rc<dyn Fn()>) -> View {
    let page = adw::PreferencesPage::new();
    // Under the weather, whose card in the panel opens this page.
    let weather = Group::new(store, "Weather", written.clone());
    let rows = Rows::new(store, written.clone(), &weather.widget);
    let units = weather.add(UNITS[0]);
    rows.follow(&units);
    weather.widget.add(&clock_weather::credit());
    page.add(&weather.widget);

    let clock = Group::new(store, "Clock", written.clone());
    clock
        .widget
        .set_description(Some("A bar on the side shows the time only."));
    let format = ClockFormat::new(store, written, &clock.widget);
    clock.add_all(SETTINGS);
    page.add(&clock.widget);

    let mut view = View::groups(&page, vec![weather, clock]);
    view.also_apply(move || {
        rows.show();
        format.show();
    });
    view
}
