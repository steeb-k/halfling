//! Time zones other than the system's, from the system's own zone files.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use chrono::{DateTime, FixedOffset, Local, Offset, Utc};

const LOCALTIME: &str = "/etc/localtime";

/// The time somewhere, and the zone's short name there and then: `UTC`, `CET`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Time {
    pub at: DateTime<FixedOffset>,
    pub zone: String,
}

/// The zone in a path to its file, as `/usr/share/zoneinfo/Europe/Berlin`.
fn in_path(path: &Path) -> Option<String> {
    let path = path.to_str()?;
    let (_, name) = path.rsplit_once("zoneinfo/")?;
    (!name.is_empty()).then(|| name.to_owned())
}

/// The name of the system's zone, if it can be told.
fn system() -> Option<String> {
    in_path(&std::fs::read_link(LOCALTIME).ok()?)
}

fn known(name: &str) -> Option<glib::TimeZone> {
    (!name.is_empty())
        .then(|| glib::TimeZone::from_identifier(Some(name)))
        .flatten()
}

fn time_in(zone: &glib::TimeZone) -> Option<Time> {
    let now = glib::DateTime::now(zone).ok()?;
    let offset = FixedOffset::east_opt(i32::try_from(now.utc_offset().as_seconds()).ok()?)?;
    Some(Time {
        at: Utc::now().with_timezone(&offset),
        zone: now.timezone_abbreviation().to_string(),
    })
}

/// The system's time.
pub fn here() -> Time {
    let now = Local::now();
    let offset = now.offset().fix();
    // The name only if it goes with the time.
    let zone = system()
        .and_then(|name| known(&name))
        .and_then(|zone| time_in(&zone))
        .filter(|time| *time.at.offset() == offset)
        .map(|time| time.zone);
    Time {
        at: now.with_timezone(&offset),
        zone: zone.unwrap_or_else(|| "Local".into()),
    }
}

/// The time in the zone of this name. `None` if there is no such zone, or it is
/// the system's.
pub fn elsewhere(name: &str) -> Option<Time> {
    let time = time_in(&known(name)?)?;
    let same = system().is_some_and(|system| system == name)
        && time.at.offset() == &Local::now().offset().fix();
    (!same).then_some(time)
}

pub fn exists(name: &str) -> bool {
    known(name).is_some()
}

fn directories() -> Vec<PathBuf> {
    let set = std::env::var_os("TZDIR").map(PathBuf::from);
    let usual = ["/etc/zoneinfo", "/usr/share/zoneinfo"].map(PathBuf::from);
    set.into_iter().chain(usual).collect()
}

/// The names in the system's table of zones, which has a line for each: where
/// it is, by country and position, then the name.
fn in_table(table: &str) -> BTreeSet<String> {
    table
        .lines()
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| line.split('\t').nth(2))
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .collect()
}

/// Every zone to choose from, UTC first.
pub fn names() -> Vec<String> {
    let table = directories()
        .iter()
        .find_map(|dir| std::fs::read_to_string(dir.join("zone.tab")).ok())
        .unwrap_or_default();
    std::iter::once("UTC".to_owned())
        .chain(in_table(&table))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_is_known_and_nonsense_is_not() {
        let utc = time_in(&known("UTC").unwrap()).unwrap();
        assert_eq!(utc.at.offset().local_minus_utc(), 0);
        assert_eq!(utc.zone, "UTC");
        assert!(exists("UTC"));
        for name in ["", "Nowhere/Town"] {
            assert!(!exists(name), "{name:?}");
            assert_eq!(elsewhere(name), None);
        }
        assert_eq!(names()[0], "UTC");
    }

    #[test]
    fn zones_are_read_from_paths_and_the_table() {
        let zone = |path: &str| in_path(Path::new(path));
        assert_eq!(
            zone("/etc/zoneinfo/America/Denver").as_deref(),
            Some("America/Denver")
        );
        assert_eq!(
            zone("../usr/share/zoneinfo/UTC").as_deref(),
            Some("UTC")
        );
        assert_eq!(zone("/etc/elsewhere"), None);
        let table = "# a comment\nDE\t+5230+01322\tEurope/Berlin\tmost of it\nAD\t+4230+00131\tEurope/Andorra\nbad\n";
        let names: Vec<_> = in_table(table).into_iter().collect();
        assert_eq!(names, ["Europe/Andorra", "Europe/Berlin"]);
    }
}
