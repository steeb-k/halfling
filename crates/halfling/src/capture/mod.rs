//! Screenshots and screen recording: the toolbar and the countdown (surfaces),
//! what was last chosen (`options`), the files (`files`), what a screenshot
//! goes through (`machine`). niri takes the pictures. Recording is in `record`, with
//! its region (`region`, `selector`).

mod countdown;
pub mod files;
pub mod hold;
pub mod machine;
pub mod options;
pub mod record;
pub mod region;
mod selector;
mod toolbar;

pub use countdown::Countdown;
pub use selector::Selector;
pub use toolbar::Toolbar;

use halfling_ipc::capture::{CaptureMode, RecordMode};

use self::machine::{Job, Target};
use self::options::Options;

/// What happens around a capture, told to the shell.
#[derive(Debug)]
pub enum CaptureMsg {
    /// From the toolbar.
    Take(CaptureMode),
    /// From the toolbar.
    Record(RecordMode),
    /// From the toolbar.
    StopRecording,
    Options(Options),
    Close,
    CancelCountdown,
    /// The surfaces are gone: niri can be asked.
    Cleared(Job),
    /// niri could not be asked.
    Refused(u64, String),
    /// niri's answer to the request made under this ticket.
    Result(u64, halfling_niri::ShotResult),
    /// A time the machine waits for has come.
    Tick,
    /// The file niri wrote has been read.
    Read(Job, Target, Result<files::Picture, String>),
    /// An action of the notification numbered `.0`.
    Action(u64, String),
}
