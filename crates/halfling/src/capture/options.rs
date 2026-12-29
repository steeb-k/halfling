//! What the toolbar was last set to. State, not config.

use std::fs;
use std::io;
use std::path::Path;

use halfling_ipc::capture::{CaptureMode, Take};
use serde::{Deserialize, Serialize};

const FILE: &str = "capture.json";

/// The delays the toolbar offers, in seconds.
pub const DELAYS: [u32; 4] = [0, 3, 5, 10];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    pub mode: CaptureMode,
    pub delay: u32,
    pub pointer: bool,
    pub save: bool,
    pub copy: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            mode: CaptureMode::Region,
            delay: 0,
            pointer: false,
            save: true,
            copy: true,
        }
    }
}

impl Options {
    /// Brought within the rules: a delay that is offered, and a picture that
    /// goes somewhere.
    pub fn checked(mut self) -> Self {
        if !DELAYS.contains(&self.delay) {
            self.delay = 0;
        }
        if !self.save && !self.copy {
            self.copy = true;
        }
        self
    }

    pub fn take(&self, mode: CaptureMode) -> Take {
        Take {
            mode,
            delay: self.delay,
            pointer: self.pointer,
            save: self.save,
            copy: self.copy,
        }
    }

    /// The defaults if there is nothing saved, or nothing readable.
    pub fn load(state_dir: Option<&Path>) -> Self {
        let Some(dir) = state_dir else {
            return Self::default();
        };
        let text = match fs::read(dir.join(FILE)) {
            Ok(text) => text,
            Err(error) => {
                if error.kind() != io::ErrorKind::NotFound {
                    log::warn!("cannot read the capture options: {error}");
                }
                return Self::default();
            }
        };
        serde_json::from_slice::<Self>(&text)
            .unwrap_or_else(|error| {
                log::warn!("the capture options are unreadable: {error}");
                Self::default()
            })
            .checked()
    }

    pub fn save_to(&self, state_dir: Option<&Path>) -> io::Result<()> {
        let Some(dir) = state_dir else {
            return Ok(());
        };
        fs::create_dir_all(dir)?;
        let partial = dir.join("capture.tmp");
        fs::write(&partial, serde_json::to_vec(self)?)?;
        fs::rename(partial, dir.join(FILE))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_always_goes_somewhere() {
        let neither = Options {
            save: false,
            copy: false,
            delay: 7,
            ..Options::default()
        }
        .checked();
        assert!(neither.copy && !neither.save);
        assert_eq!(neither.delay, 0);
        let take = neither.take(CaptureMode::Screen);
        assert_eq!(
            (take.mode, take.save, take.copy),
            (CaptureMode::Screen, false, true)
        );
    }

    #[test]
    fn the_choices_are_remembered() {
        let dir = std::env::temp_dir().join(format!("halfling-capture-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(Options::load(Some(&dir)), Options::default());
        let chosen = Options {
            mode: CaptureMode::Window,
            delay: 5,
            pointer: true,
            save: false,
            copy: true,
        };
        chosen.save_to(Some(&dir)).unwrap();
        assert_eq!(Options::load(Some(&dir)), chosen);
        fs::write(dir.join(FILE), "nonsense").unwrap();
        assert_eq!(Options::load(Some(&dir)), Options::default());
        fs::remove_dir_all(&dir).unwrap();
    }
}
