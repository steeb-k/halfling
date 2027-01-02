//! niri's screenshot actions, and what halfling's patched niri (`nix/niri`)
//! adds to them. `niri_ipc` does not know the additions, so they are spoken as
//! plain JSON beside it.

use std::io;
use std::time::Duration;

use halfling_ipc::CAPTURE_PATIENCE;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{Niri, PATIENCE, socket};

/// How long past the capture's own patience the answer is waited for, so that
/// the capture gives up first.
const MARGIN: Duration = Duration::from_secs(5);
/// For a picture that needs no one's hand, as long as the capture waits and
/// [`MARGIN`].
const AT_ONCE: Duration = Duration::from_secs(15);

/// What the patched niri names in its answer to `Features`, for everything
/// halfling uses of it.
const REQUIRED: [&str; 9] = [
    "screenshot-copy-option",
    "screenshot-result",
    "swipe-gestures",
    "swipe-lock",
    "swipe-lock-only",
    "swipe-progress",
    "maximize-request-column",
    "overview-search-state",
    "window-memory",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shot {
    /// niri's picker.
    Region,
    /// The focused output.
    Screen,
    /// The window with this id.
    Window(u64),
}

/// One screenshot to ask niri for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Screenshot {
    pub shot: Shot,
    pub pointer: bool,
    /// Where niri is to write it.
    pub path: Option<String>,
    /// Offer it as the clipboard selection.
    pub copy: bool,
}

/// What came of a screenshot, as niri tells it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub enum ShotResult {
    Saved {
        path: String,
    },
    /// Taken, and no file was asked for: Ctrl+C in the picker.
    NotSaved,
    /// The picker was closed without confirming.
    Canceled,
    Failed {
        message: String,
    },
}

impl ShotResult {
    /// Whether the picker was refused because it is up already, for this
    /// program or another. The words are those of the patch (`0004`).
    pub fn picker_was_up(&self) -> bool {
        matches!(self, Self::Failed { message } if message == "the screenshot UI is already open")
    }
}

impl Screenshot {
    /// The action as niri reads it. niri's own notification is left out:
    /// halfling says what came of a capture itself.
    fn action(&self) -> io::Result<Value> {
        let (pointer, path) = (self.pointer, self.path.clone());
        let action = match self.shot {
            Shot::Region => niri_ipc::Action::Screenshot {
                show_pointer: pointer,
                send_notification: false,
                path,
            },
            Shot::Screen => niri_ipc::Action::ScreenshotScreen {
                write_to_disk: true,
                show_pointer: pointer,
                send_notification: false,
                path,
            },
            Shot::Window(id) => niri_ipc::Action::ScreenshotWindow {
                id: Some(id),
                write_to_disk: true,
                show_pointer: pointer,
                send_notification: false,
                path,
            },
        };
        let mut action = serde_json::to_value(action)?;
        let fields = action
            .as_object_mut()
            .and_then(|variant| variant.values_mut().next())
            .and_then(Value::as_object_mut)
            .ok_or_else(|| io::Error::other("unexpected form of a niri action"))?;
        fields.insert("copy_to_clipboard".into(), self.copy.into());
        Ok(action)
    }
}

/// What of halfling's additions the niri at `socket` lacks. An unpatched one
/// does not know the question, and lacks all.
pub(crate) fn missing(socket: &std::path::Path) -> io::Result<Vec<&'static str>> {
    let names = match socket::send::<Value>(socket, &json!("Features"), PATIENCE)? {
        Ok(mut reply) => serde_json::from_value::<Vec<String>>(reply["Features"].take())?,
        Err(refusal) => {
            log::debug!("niri does not answer Features: {refusal}");
            Vec::new()
        }
    };
    log::info!("niri offers: {}", names.join(", "));
    Ok(REQUIRED
        .into_iter()
        .filter(|wanted| !names.iter().any(|name| name == wanted))
        .collect())
}

/// Logs an error if the niri at `socket` lacks what halfling needs of it.
/// Nothing else changes: halfling carries on.
pub(crate) fn verify(socket: &std::path::Path) -> io::Result<()> {
    let missing = missing(socket)?;
    if !missing.is_empty() {
        log::error!(
            "this niri lacks halfling's patches (missing: {}); only the patched niri is supported",
            missing.join(", ")
        );
    }
    Ok(())
}

impl Niri {
    /// [`verify`] for the running niri. Blocks. A niri that is not there says
    /// nothing, since there is nothing to blame.
    pub fn verify_patched(&self) {
        if let Ok(path) = self.path()
            && let Err(error) = verify(path)
        {
            log::debug!("cannot ask niri what it offers: {error}");
        }
    }

    /// Asks for `screenshot` and blocks until niri says what came of it, which
    /// for the picker is when it has gone.
    pub fn screenshot(&self, screenshot: &Screenshot) -> io::Result<ShotResult> {
        let action = screenshot.action()?;
        let patience = match screenshot.shot {
            Shot::Region => CAPTURE_PATIENCE + MARGIN,
            _ => AT_ONCE,
        };
        let request = json!({ "ScreenshotWithResult": action });
        let mut reply: Value =
            socket::send(self.path()?, &request, patience)?.map_err(io::Error::other)?;
        Ok(serde_json::from_value(reply["Screenshot"].take())?)
    }
}

#[cfg(test)]
mod tests;
