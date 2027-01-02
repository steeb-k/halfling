//! The weather in the panel behind the clock.

use serde::{Deserialize, Deserializer, Serialize};

use crate::niri::number_in;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Weather {
    /// Whether the weather is shown at all. Off, nothing is asked of anybody,
    /// and the place stays for when it is turned on again.
    pub enabled: bool,
    /// Use this computer's location, through GeoClue, in place of the one
    /// below. Off unless the user turns it on: until then nothing is asked of
    /// GeoClue. The location itself is never kept in the config file.
    pub automatic: bool,
    /// What the place is called; only to be read.
    pub city: String,
    /// Where it is, in degrees. Without both there is no weather, and nothing
    /// is asked of anybody.
    #[serde(deserialize_with = "latitude")]
    pub latitude: Option<f64>,
    #[serde(deserialize_with = "longitude")]
    pub longitude: Option<f64>,
    pub units: WeatherUnits,
}

impl Default for Weather {
    fn default() -> Self {
        Self {
            enabled: true,
            automatic: false,
            city: String::new(),
            latitude: None,
            longitude: None,
            units: WeatherUnits::default(),
        }
    }
}

impl Weather {
    /// The latitude and longitude, if a place is chosen.
    pub fn place(&self) -> Option<(f64, f64)> {
        self.latitude.zip(self.longitude)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WeatherUnits {
    /// As the locale has it.
    #[default]
    Auto,
    Celsius,
    Fahrenheit,
}

fn latitude<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<f64>, D::Error> {
    number_in(deserializer, "latitude", -90.0..=90.0)
}

fn longitude<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<f64>, D::Error> {
    number_in(deserializer, "longitude", -180.0..=180.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_has_both_numbers() {
        let read = |text: &str| toml::from_str::<Weather>(text);
        assert_eq!(read("").unwrap().place(), None);
        assert_eq!(read("latitude = 1.5").unwrap().place(), None);
        let both = read("latitude = 1.5\nlongitude = -2").unwrap();
        assert_eq!(both.place(), Some((1.5, -2.0)));
        assert!(read("latitude = 91").is_err());
        assert!(read("longitude = \"x\"").is_err());
        assert!(read("units = \"kelvin\"").is_err());
    }

    #[test]
    fn the_weather_is_on_and_the_location_is_manual_by_default() {
        let weather = Weather::default();
        assert!(weather.enabled);
        assert!(!weather.automatic);
        let off: Weather = toml::from_str("enabled = false\nautomatic = true").unwrap();
        assert!(!off.enabled && off.automatic);
    }
}
