//! Which applications are started, how often and how lately. Kept in the state
//! directory, so that it outlives the shell.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::search::MOST_USAGE;

const FILE: &str = "launcher-usage.json";
/// The most applications remembered.
const MOST: usize = 200;
/// A launch counts half after this long.
const HALF_LIFE: f64 = 14.0 * 24.0 * 3600.0;
/// Larger than [`MOST`] records can be.
const LARGEST: u64 = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
struct Record {
    /// Launches, each worth less the longer ago, as of `last`.
    score: f64,
    /// Seconds since 1970.
    last: u64,
}

impl Record {
    fn at(self, now: u64) -> f64 {
        let age = now.saturating_sub(self.last) as f64;
        let value = self.score * 0.5_f64.powf(age / HALF_LIFE);
        if value.is_finite() {
            value.clamp(0.0, 1e9)
        } else {
            0.0
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Saved {
    applications: BTreeMap<String, Record>,
}

#[derive(Debug, Default)]
pub struct Usage {
    file: Option<PathBuf>,
    saved: Saved,
}

impl Usage {
    /// What is recorded in `state_dir`: nothing if there is nothing, or nothing
    /// readable.
    pub fn load(state_dir: Option<&Path>) -> Self {
        let file = state_dir.map(|dir| dir.join(FILE));
        let saved = file.as_deref().map(read).unwrap_or_default();
        Self { file, saved }
    }

    /// Worth of the past launches now; 0 if never launched.
    pub fn weight(&self, id: &str, now: u64) -> f64 {
        self.saved
            .applications
            .get(id)
            .map_or(0.0, |record| record.at(now))
    }

    /// What that adds to how well a search matches.
    pub fn boost(&self, id: &str, now: u64) -> u32 {
        let weight = self.weight(id, now);
        (f64::from(MOST_USAGE) * weight / (weight + 3.0)).round() as u32
    }

    /// Counts a launch, and writes the record.
    pub fn record(&mut self, id: &str, now: u64) {
        let score = self.weight(id, now) + 1.0;
        let applications = &mut self.saved.applications;
        applications.insert(id.to_owned(), Record { score, last: now });
        while applications.len() > MOST {
            let least = applications
                .iter()
                .filter(|(other, _)| *other != id)
                .min_by(|a, b| a.1.at(now).total_cmp(&b.1.at(now)))
                .map(|(other, _)| other.clone());
            match least {
                Some(least) => applications.remove(&least),
                None => break,
            };
        }
        if let Some(file) = &self.file
            && let Err(error) = write(file, &self.saved)
        {
            log::warn!("the launch will not be remembered: {error}");
        }
    }
}

fn read(file: &Path) -> Saved {
    let text = match fs::metadata(file) {
        Ok(metadata) if metadata.is_file() && metadata.len() <= LARGEST => fs::read(file),
        Ok(_) => Err(io::Error::other("not a record of launches")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Saved::default(),
        Err(error) => Err(error),
    };
    text.and_then(|text| Ok(serde_json::from_slice(&text)?))
        .unwrap_or_else(|error| {
            log::warn!("{}: {error}", file.display());
            Saved::default()
        })
}

/// Replaced in one step, so that a reader never sees half of it.
fn write(file: &Path, saved: &Saved) -> io::Result<()> {
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    let partial = file.with_extension("tmp");
    let mut to = fs::File::create(&partial)?;
    to.write_all(&serde_json::to_vec(saved)?)?;
    to.sync_all()?;
    fs::rename(partial, file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apps::fixtures::scratch;

    const DAY: u64 = 24 * 3600;

    #[test]
    fn often_and_lately_weigh_more_and_it_is_kept() {
        let dir = scratch("usage");
        let state = dir.join("state");
        let mut usage = Usage::load(Some(&state));
        assert_eq!(usage.weight("a", 0), 0.0);
        usage.record("a", 100 * DAY);
        usage.record("a", 100 * DAY);
        usage.record("b", 100 * DAY);
        let again = Usage::load(Some(&state));
        assert!(again.weight("a", 100 * DAY) > again.weight("b", 100 * DAY));
        assert!((again.weight("a", 114 * DAY) - 1.0).abs() < 1e-9);
        // An old habit gives way to a new one.
        usage.record("b", 200 * DAY);
        assert!(usage.weight("b", 200 * DAY) > usage.weight("a", 200 * DAY));
        assert!(usage.boost("b", 200 * DAY) <= MOST_USAGE);
        // Nothing is left beside it.
        assert_eq!(fs::read_dir(&state).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_record_is_capped() {
        let mut usage = Usage::default();
        usage.record("often", DAY);
        usage.record("often", DAY);
        for n in 0..MOST as u64 + 20 {
            usage.record(&format!("app{n}"), DAY + n);
        }
        assert_eq!(usage.saved.applications.len(), MOST);
        assert!(usage.weight("often", DAY) > 0.0);
        assert!(usage.weight(&format!("app{}", MOST + 19), DAY) > 0.0);
        assert_eq!(usage.weight("app0", DAY), 0.0);
    }

    #[test]
    fn a_broken_file_is_tolerated_and_replaced() {
        let dir = scratch("corrupt");
        let file = dir.join(FILE);
        for broken in [
            "nonsense",
            "{\"applications\":{\"a\":{\"score\":\"x\"}}}",
            "",
        ] {
            fs::write(&file, broken).unwrap();
            let mut usage = Usage::load(Some(&dir));
            assert_eq!(usage.weight("a", 0), 0.0);
            usage.record("a", 0);
            assert_eq!(Usage::load(Some(&dir)).weight("a", 0), 1.0);
        }
        // Absurd numbers do not spread.
        fs::write(
            &file,
            "{\"applications\":{\"a\":{\"score\":1e308,\"last\":0}}}",
        )
        .unwrap();
        assert!(Usage::load(Some(&dir)).weight("a", 0) <= 1e9);
        fs::remove_dir_all(dir).unwrap();
    }
}
