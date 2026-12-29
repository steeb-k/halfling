//! Who logged in last, and which session each user chose, in the login screen's
//! own state directory.

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::accounts::usable_name;

pub const STATE_DIR: &str = "/var/lib/halfling-greeter";
const FILE: &str = "state.json";
const LONGEST: u64 = 256 * 1024;
/// Users whose sessions are kept.
const MOST: usize = 500;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Memory {
    pub last_user: Option<String>,
    /// The session's name, by user.
    pub sessions: BTreeMap<String, String>,
}

impl Memory {
    /// Whatever cannot be read is as if nothing had been remembered.
    pub fn load(dir: &Path) -> Self {
        let path = dir.join(FILE);
        let small =
            std::fs::metadata(&path).is_ok_and(|found| found.is_file() && found.len() <= LONGEST);
        let mut memory: Self = small
            .then(|| std::fs::read(&path).ok())
            .flatten()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        memory.last_user = memory.last_user.filter(|name| usable_name(name));
        memory
    }

    pub fn note(&mut self, user: &str, session: &str) {
        self.last_user = Some(user.into());
        if self.sessions.len() >= MOST && !self.sessions.contains_key(user) {
            self.sessions.pop_first();
        }
        self.sessions.insert(user.into(), session.into());
    }

    pub fn save(&self, dir: &Path) -> io::Result<()> {
        let new = dir.join("state.json.new");
        let _ = std::fs::remove_file(&new);
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&new)?;
        file.write_all(&serde_json::to_vec(self)?)?;
        file.sync_all()?;
        std::fs::rename(&new, dir.join(FILE))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_noted_comes_back_and_garbage_is_nothing() {
        let dir = std::env::temp_dir().join(format!("halfling-memory-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(Memory::load(&dir), Memory::default());
        let mut memory = Memory::default();
        memory.note("ada", "niri");
        memory.note("bob", "halfling");
        memory.note("ada", "halfling");
        memory.save(&dir).unwrap();
        assert_eq!(Memory::load(&dir), memory);
        assert_eq!(memory.last_user.as_deref(), Some("ada"));

        for junk in [&b"\xff\x00"[..], b"[1]", b"{\"sessions\": 4}", b""] {
            std::fs::write(dir.join(FILE), junk).unwrap();
            assert_eq!(Memory::load(&dir), Memory::default());
        }
        std::fs::write(dir.join(FILE), "{\"last_user\": \"../x\"}").unwrap();
        assert_eq!(Memory::load(&dir).last_user, None);
        std::fs::remove_file(dir.join(FILE)).unwrap();
        std::fs::create_dir(dir.join(FILE)).unwrap();
        assert_eq!(Memory::load(&dir), Memory::default());
        assert!(memory.save(&dir).is_err());
        assert!(memory.save(&dir.join("missing")).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
