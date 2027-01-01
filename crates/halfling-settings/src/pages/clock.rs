//! The clock on the bar, and the weather in the panel behind it.

use std::rc::Rc;

use adw::prelude::*;

use halfling_config::WeatherUnits;

use super::View;
use super::clock_weather::{self, City};
use crate::bind::{Group, Kind, Options, Setting};
use crate::store::Store;

pub const SETTINGS: &[Setting] = &[
    Setting {
        key: &["bar", "clock", "timezone"],
        title: "Second time in the panel",
        subtitle: "Under the system\u{2019}s time, such as UTC",
        kind: Kind::Choice {
            options: Options::TimeZones,
            get: |config| config.bar.clock.timezone.clone(),
        },
    },
    Setting {
        key: &["bar", "clock", "format"],
        title: "Clock format",
        subtitle: "strftime, on a horizontal bar",
        kind: Kind::Text {
            get: |config| config.bar.clock.format.clone(),
        },
    },
    Setting {
        key: &["bar", "clock", "format_vertical"],
        title: "Clock format on a side bar",
        subtitle: "strftime; %n starts a new line",
        kind: Kind::Text {
            get: |config| config.bar.clock.format_vertical.clone(),
        },
    },
];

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
    keys
}

pub fn build(store: &Rc<Store>, written: Rc<dyn Fn()>) -> View {
    let page = adw::PreferencesPage::new();
    let clock = Group::new(store, "Clock", written.clone());
    clock.add_all(SETTINGS);
    let city = City::new(store, written.clone());
    page.add(&city.widget);
    let units = Group::new(store, "", written);
    units.add_all(UNITS);
    units.widget.add(&clock_weather::credit());
    page.add(&units.widget);
    // Under the weather, whose card in the panel opens this page.
    page.add(&clock.widget);
    let mut view = View::groups(&page, vec![clock, units]);
    view.also_apply(move || city.show());
    view
}
