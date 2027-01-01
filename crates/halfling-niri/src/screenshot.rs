//! niri's screenshot actions, and what a patched niri (`nix/niri`) adds to
//! them. `niri_ipc` does not know the additions, so they are spoken as plain
//! JSON beside it; an unpatched niri is sent only what `niri_ipc` knows.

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

/// What the running niri offers beyond an unpatched one. The default is none.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Features {
    /// A screenshot can be left off the clipboard.
    pub copy_option: bool,
    /// A screenshot action can be answered with what came of it.
    pub result: bool,
    /// The gesture settings ([`crate::gestures`]).
    pub swipes: bool,
    /// The progress of a swipe can be followed.
    pub swipe_progress: bool,
    /// Swipes can be ignored while locked (patch `0008`).
    pub swipe_lock: bool,
    /// And the section can say that unlocked swipes stay as upstream (patch
    /// `0009`).
    pub swipe_lock_only: bool,
    /// A window's maximize request can fill its column (patch `0012`).
    pub maximize_request: bool,
    /// Typing in the overview reaches a surface only while nothing has asked
    /// for the keyboard since the user opened it, and niri says when that is
    /// so (patch `0013`).
    pub overview_guard: bool,
    /// Windows can open at the size they were last given (patch
    /// `0016`).
    pub window_memory: bool,
}

impl Features {
    fn named(names: &[String]) -> Self {
        let has = |wanted: &str| names.iter().any(|name| name == wanted);
        Self {
            copy_option: has("screenshot-copy-option"),
            result: has("screenshot-result"),
            swipes: has("swipe-gestures"),
            swipe_lock: has("swipe-lock"),
            swipe_lock_only: has("swipe-lock-only"),
            swipe_progress: has("swipe-progress"),
            maximize_request: has("maximize-request-column"),
            overview_guard: has("overview-search-state"),
            window_memory: has("window-memory"),
        }
    }
}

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
    /// Offer it as the clipboard selection. Only a niri with
    /// [`Features::copy_option`] can be told not to.
    pub copy: bool,
}

/// What came of a screenshot, as a niri with [`Features::result`] tells it.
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
    fn action(&self, features: Features) -> io::Result<Value> {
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
        if features.copy_option {
            fields.insert("copy_to_clipboard".into(), self.copy.into());
        }
        Ok(action)
    }
}

/// What niri at `socket` offers. An unpatched one does not know the question.
pub(crate) fn features(socket: &std::path::Path) -> io::Result<Features> {
    Ok(
        match socket::send::<Value>(socket, &json!("Features"), PATIENCE)? {
            Ok(mut reply) => {
                let names = serde_json::from_value::<Vec<String>>(reply["Features"].take())?;
                log::info!("niri offers: {}", names.join(", "));
                Features::named(&names)
            }
            Err(refusal) => {
                log::debug!("niri offers nothing of its own: {refusal}");
                Features::default()
            }
        },
    )
}

impl Niri {
    /// What the running niri offers. Blocks.
    pub fn features(&self) -> io::Result<Features> {
        features(self.path()?)
    }

    /// Asks for `screenshot`. With [`Features::result`] this blocks until niri
    /// says what came of it, which for the picker is when it has gone.
    /// Without, `None` once niri has the request: the picker is then up, or
    /// will not be.
    pub fn screenshot(
        &self,
        screenshot: &Screenshot,
        features: Features,
    ) -> io::Result<Option<ShotResult>> {
        let action = screenshot.action(features)?;
        let (request, patience) = match (features.result, screenshot.shot) {
            (false, _) => (json!({ "Action": action }), PATIENCE),
            (true, Shot::Region) => (
                json!({ "ScreenshotWithResult": action }),
                CAPTURE_PATIENCE + MARGIN,
            ),
            (true, _) => (json!({ "ScreenshotWithResult": action }), AT_ONCE),
        };
        let mut reply: Value =
            socket::send(self.path()?, &request, patience)?.map_err(io::Error::other)?;
        if !features.result {
            return Ok(None);
        }
        Ok(Some(serde_json::from_value(reply["Screenshot"].take())?))
    }
}

#[cfg(test)]
mod tests;
