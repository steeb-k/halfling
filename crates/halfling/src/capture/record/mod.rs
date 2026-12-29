//! Screen recording. halfling does not encode: it runs a recorder (`wf`) and
//! supervises it through `machine`. `prepare` chooses names, sound and
//! `encoder` beforehand, `finalize` turns what was written into the file asked
//! for, and `left` deals with what an earlier shell left behind.

pub mod encoder;
pub mod finalize;
pub mod left;
pub mod machine;
pub mod prepare;
pub mod tools;
pub mod wf;

use std::path::PathBuf;
use std::time::Duration;

use halfling_config::VideoFormat;
use halfling_ipc::capture::{Record, Sound};
use halfling_services::audio::Mix;

use self::encoder::Encoder;
pub use super::region::Rect;

/// A recording is stopped with less than this left on the disk, and none is
/// started.
pub const DISK_FLOOR: u64 = 500 * 1024 * 1024;

/// One recording asked for.
#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    pub ticket: u64,
    pub record: Record,
    /// The connector it is made on.
    pub output: String,
    /// The part of it, once chosen: logical pixels from the output's corner,
    /// and where that corner is among all outputs.
    pub region: Option<(Rect, (i32, i32))>,
}

/// Everything the recorder is told.
#[derive(Debug, Clone)]
pub struct Spec {
    pub ticket: u64,
    pub output: String,
    pub region: Option<(Rect, (i32, i32))>,
    pub sound: Sound,
    /// The sound source, by the server's name.
    pub source: Option<String>,
    /// The mixed source made for it, to be removed afterward.
    pub mix: Option<Mix>,
    pub pointer: bool,
    /// The recorder has a way to leave the pointer out.
    pub can_hide_pointer: bool,
    pub fps: u32,
    pub format: VideoFormat,
    pub encoder: Encoder,
    /// What to fall back on if a hardware encoder fails.
    pub software: Encoder,
    /// What the recorder writes: Matroska, which plays even when cut short.
    pub working: PathBuf,
    /// The file it is to become.
    pub path: PathBuf,
    /// Stopped after this long.
    pub most: Option<Duration>,
    pub floor: u64,
}

impl Spec {
    /// In words, for the indicator and `record status`.
    pub fn what(&self) -> String {
        let picture = match self.region {
            None => format!("screen {}", self.output),
            Some((rect, _)) => format!("region {}×{} of {}", rect.width, rect.height, self.output),
        };
        let sound = match self.sound {
            Sound::None => "",
            Sound::Output => " with system sound",
            Sound::Mic => " with the microphone",
            Sound::Both => " with system sound and the microphone",
        };
        picture + sound
    }
}
