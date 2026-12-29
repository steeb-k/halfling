//! Screenshots: the toolbar and the countdown (surfaces), what was last chosen
//! (`options`), the files (`files`), what a capture goes through (`machine`) and
//! when niri's picker has gone (`sentinel`). niri takes the pictures.

mod countdown;
pub mod files;
pub mod machine;
pub mod options;
mod sentinel;
mod toolbar;

pub use countdown::Countdown;
pub use sentinel::Sentinel;
pub use toolbar::Toolbar;

use halfling_ipc::capture::CaptureMode;

use self::machine::{Job, Target};
use self::options::Options;

/// What happens around a capture, told to the shell.
#[derive(Debug)]
pub enum CaptureMsg {
    /// From the toolbar.
    Take(CaptureMode),
    Options(Options),
    Close,
    CancelCountdown,
    /// The surfaces are gone: niri can be asked.
    Cleared(Job),
    /// niri could not be asked.
    Refused(u64, String),
    /// niri has put its picker up for this capture.
    PickerUp(u64),
    PickerGone,
    /// A time the machine waits for has come.
    Tick,
    /// The file niri wrote has been read.
    Read(Job, Target, Result<files::Picture, String>),
    /// An action of the notification numbered `.0`.
    Action(u64, String),
}
