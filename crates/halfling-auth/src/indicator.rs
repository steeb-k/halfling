//! What a fingerprint or face indicator shows, from what the PAM modules say.
//! The lock screen and the login screen show the same things.

use crate::messages::{self, Face, Finger};

/// What an indicator looks like.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Ready,
    Busy,
    Retry,
    Failed,
    /// Not trying any more.
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Indicator {
    pub look: Look,
    pub text: String,
}

impl Indicator {
    pub fn new(look: Look, text: impl Into<String>) -> Self {
        Self {
            look,
            text: text.into(),
        }
    }
}

/// The indicator for something `pam_fprintd` said that does not end the scan.
/// `None` for a time-out, which changes nothing by itself.
pub fn finger(said: Finger, text: &str) -> Option<Indicator> {
    match said {
        Finger::Ready => Some(Indicator::new(Look::Ready, text)),
        Finger::Retry => Some(Indicator::new(Look::Retry, text)),
        Finger::NoMatch => Some(Indicator::new(Look::Failed, "Fingerprint not recognized")),
        Finger::TimedOut => None,
        Finger::Other => Some(Indicator::new(Look::Busy, text)),
    }
}

/// The indicator for something `pam_gaze` said.
pub fn face(said: Face, text: &str) -> Indicator {
    let (look, text) = match said {
        Face::Looking => (Look::Busy, "Looking for your face"),
        Face::Verified => (Look::Ready, "Face recognized"),
        Face::NotRecognized => (Look::Failed, "Face not recognized"),
        Face::TooDark => (Look::Retry, "Too dark for face unlock"),
        Face::NotDetected => (Look::Retry, "No face detected"),
        Face::TimedOut => (Look::Retry, "Face unlock timed out"),
        Face::Unavailable => (Look::Stopped, "Face unlock unavailable"),
        Face::Other => (Look::Busy, text),
    };
    Indicator::new(look, text)
}

/// The indicator while Gaze waits for the confirmation its prompt `text` asks
/// for, or the prompt itself if it asks for something else.
pub fn face_prompt(text: &str) -> Indicator {
    match messages::confirmation(text) {
        Some(_) => Indicator::new(Look::Ready, "Face recognized. Press Enter to confirm"),
        None => Indicator::new(Look::Busy, text),
    }
}
