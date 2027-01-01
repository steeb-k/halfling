//! The weather in the panel behind the clock.

use serde::{Deserialize, Deserializer, Serialize};

use crate::niri::number_in;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Weather {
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
}
