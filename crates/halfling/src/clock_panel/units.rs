//! How the weather's numbers are written: as the region the user lives in does
//! it, unless the config says otherwise.

use std::ffi::CStr;

use halfling_config::WeatherUnits;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Units {
    #[default]
    Metric,
    /// Metric, but for distances and speeds.
    British,
    American,
}

const KILOMETERS: f64 = 1.609_344;

/// By glibc's number of the system of measurement, 2 being the American one,
/// and the locale's name, as `en_GB.UTF-8`.
fn regional(system: u8, locale: &str) -> Units {
    let name = locale.split(['.', '@']).next().unwrap_or_default();
    if system == 2 {
        Units::American
    } else if name.ends_with("_GB") {
        Units::British
    } else {
        Units::Metric
    }
}

fn of_locale() -> Units {
    // glibc's, which its headers do not name for programs.
    const MEASUREMENT: libc::nl_item = 0xB_0000;
    // SAFETY: the item is there in every glibc locale, and points to a byte.
    let system = unsafe { *libc::nl_langinfo(MEASUREMENT) } as u8;
    // SAFETY: without a name this only asks; the text is copied before anything
    // could set another locale.
    let name = unsafe {
        let name = libc::setlocale(libc::LC_MEASUREMENT, std::ptr::null());
        if name.is_null() {
            String::new()
        } else {
            CStr::from_ptr(name).to_string_lossy().into_owned()
        }
    };
    regional(system, &name)
}

/// With `digits` after the point, and never "-0".
fn rounded(value: f64, digits: usize) -> String {
    let scale = 10f64.powi(digits as i32);
    format!("{:.digits$}", (value * scale).round() / scale + 0.0)
}

impl Units {
    pub fn of(wanted: WeatherUnits) -> Self {
        match wanted {
            WeatherUnits::Auto => of_locale(),
            WeatherUnits::Celsius => Self::Metric,
            WeatherUnits::Fahrenheit => Self::American,
        }
    }

    pub fn degrees(self, celsius: f64) -> String {
        let value = match self {
            Self::American => halfling_services::weather::fahrenheit(celsius),
            _ => celsius,
        };
        format!("{}\u{b0}", rounded(value, 0))
    }

    pub fn speed(self, kilometers: f64) -> String {
        match self {
            Self::Metric => format!("{} km/h", rounded(kilometers, 0)),
            _ => format!("{} mph", rounded(kilometers / KILOMETERS, 0)),
        }
    }

    /// Rain, or snow as the water it is.
    pub fn amount(self, millimeters: f64) -> String {
        match self {
            Self::American => {
                let inches = millimeters / 25.4;
                // Less than is written is not nothing.
                format!(
                    "{} in",
                    rounded(inches.max(0.01), if inches < 0.1 { 2 } else { 1 })
                )
            }
            _ if millimeters < 1.0 => format!("{} mm", rounded(millimeters.max(0.1), 1)),
            _ => format!("{} mm", rounded(millimeters, 0)),
        }
    }

    pub fn pressure(self, hectopascals: f64) -> String {
        match self {
            Self::American => format!("{} inHg", rounded(hectopascals / 33.863_89, 2)),
            _ => format!("{} hPa", rounded(hectopascals, 0)),
        }
    }

    pub fn distance(self, meters: f64) -> String {
        let (value, unit) = match self {
            Self::Metric => (meters / 1000.0, "km"),
            _ => (meters / 1000.0 / KILOMETERS, "mi"),
        };
        format!("{} {unit}", rounded(value, if value < 3.0 { 1 } else { 0 }))
    }
}

/// The point of the compass nearest to `degrees` from north, short and in
/// words.
pub fn compass(degrees: f64) -> (&'static str, &'static str) {
    const POINTS: [(&str, &str); 8] = [
        ("N", "north"),
        ("NE", "northeast"),
        ("E", "east"),
        ("SE", "southeast"),
        ("S", "south"),
        ("SW", "southwest"),
        ("W", "west"),
        ("NW", "northwest"),
    ];
    POINTS[(degrees.rem_euclid(360.0) / 45.0).round() as usize % 8]
}

/// What the numbers of the UV index are called.
pub fn sunburn(index: f64) -> &'static str {
    match index.round() as i64 {
        ..=2 => "Low",
        3..=5 => "Moderate",
        6..=7 => "High",
        8..=10 => "Very high",
        _ => "Extreme",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_region_decides() {
        assert_eq!(regional(2, "en_US.UTF-8"), Units::American);
        assert_eq!(regional(1, "en_GB.UTF-8"), Units::British);
        assert_eq!(regional(1, "cy_GB"), Units::British);
        assert_eq!(regional(1, "de_DE@euro"), Units::Metric);
        assert_eq!(regional(1, "C"), Units::Metric);
    }

    #[test]
    fn numbers_are_written_as_people_there_do() {
        use Units::{American, British, Metric};
        assert_eq!(Metric.degrees(-0.4), "0\u{b0}");
        assert_eq!(American.degrees(-0.4), "31\u{b0}");
        assert_eq!(British.degrees(21.5), "22\u{b0}");
        assert_eq!(Metric.speed(16.1), "16 km/h");
        assert_eq!(British.speed(16.1), "10 mph");
        assert_eq!(American.amount(0.1), "0.01 in");
        assert_eq!(American.amount(12.0), "0.5 in");
        assert_eq!(Metric.amount(0.3), "0.3 mm");
        assert_eq!(British.amount(12.4), "12 mm");
        assert_eq!(American.pressure(1013.25), "29.92 inHg");
        assert_eq!(British.pressure(1013.25), "1013 hPa");
        assert_eq!(Metric.distance(400.0), "0.4 km");
        assert_eq!(American.distance(24140.0), "15 mi");
    }

    #[test]
    fn words_for_wind_and_sun() {
        for (degrees, point) in [
            (0.0, "N"),
            (22.0, "N"),
            (23.0, "NE"),
            (315.0, "NW"),
            (350.0, "N"),
            (360.0, "N"),
        ] {
            assert_eq!(compass(degrees).0, point, "{degrees}");
        }
        assert_eq!(sunburn(0.0), "Low");
        assert_eq!(sunburn(5.6), "High");
        assert_eq!(sunburn(12.0), "Extreme");
    }
}
