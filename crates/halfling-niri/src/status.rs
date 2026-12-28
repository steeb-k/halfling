//! The record of the last generation, so `halflingctl niri status` can report
//! what the running shell saw.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::install::Outcome;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// Local time, RFC 3339.
    pub time: String,
    /// Who generated: `halfling` or `halflingctl`.
    pub source: String,
    #[serde(flatten)]
    pub outcome: Outcome,
}

fn file(state_dir: &Path) -> PathBuf {
    state_dir.join("niri-status.json")
}

/// Records `outcome` in halfling's state directory.
pub fn record(state_dir: &Path, source: &str, outcome: &Outcome) -> io::Result<()> {
    let record = Record {
        time: chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
        source: source.into(),
        outcome: outcome.clone(),
    };
    fs::create_dir_all(state_dir)?;
    // Written whole: a reader never sees half a record.
    let partial = state_dir.join(format!(".niri-status.{}", std::process::id()));
    fs::write(&partial, serde_json::to_vec_pretty(&record)?)?;
    fs::rename(partial, file(state_dir))
}

/// The last record, if there is a readable one.
pub fn last_record(state_dir: &Path) -> Option<Record> {
    serde_json::from_slice(&fs::read(file(state_dir)).ok()?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_reads_back() {
        let dir = std::env::temp_dir().join(format!("halfling-status-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(last_record(&dir), None);
        let outcome = Outcome::UserError {
            changed: vec!["a".into()],
            error: "line\nline".into(),
        };
        record(&dir, "halfling", &outcome).unwrap();
        let read = last_record(&dir).unwrap();
        assert_eq!((read.source.as_str(), read.outcome), ("halfling", outcome));
        fs::remove_dir_all(&dir).unwrap();
    }
}
