//! What the PAM modules say, as far as the lock screen reacts to it.
//!
//! None of this decides success or failure, which is the return code's job. An
//! unknown or changed text is shown as it is.
//!
//! fingerprint strings: fprintd 1.94.5, `pam/fingerprint-strings.h` and
//! `pam/pam_fprintd.c`. Face strings: Gaze v0.7.0, `pam_gaze`. The helper runs
//! in the C locale, so neither is translated.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Finger {
    /// Waiting for a finger; the text says which and on what.
    Ready,
    /// The scan could not be read; try again.
    Retry,
    NoMatch,
    TimedOut,
    Other,
}

const RETRIES: [&str; 10] = [
    "Place your finger on the reader again",
    "Swipe your finger again",
    "Swipe was too short, try again",
    "Your finger was not centered, try swiping your finger again",
    "Your finger was not centered, try touching the sensor again",
    "Remove your finger, and try swiping your finger again",
    "Remove your finger, and try touching the sensor again",
    "Swipe was too fast, try again",
    "Finger scan was too fast, try again",
    "An unexpected error happened during finger verification",
];

pub fn finger(text: &str) -> Finger {
    let text = text.trim();
    match text {
        "Failed to match fingerprint" => Finger::NoMatch,
        "Verification timed out" => Finger::TimedOut,
        _ if RETRIES.contains(&text) => Finger::Retry,
        // "Place your finger on the fingerprint reader", "Place your right
        // index finger on <device>", "Swipe your finger across …".
        _ if (text.starts_with("Place your ") && text.contains(" on "))
            || (text.starts_with("Swipe your ") && text.contains(" across ")) =>
        {
            Finger::Ready
        }
        _ => Finger::Other,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Face {
    Looking,
    Verified,
    NotRecognized,
    TooDark,
    NotDetected,
    TimedOut,
    Unavailable,
    Other,
}

pub fn face(text: &str) -> Face {
    let text = text.trim();
    if text.contains("look at the camera") {
        return Face::Looking;
    }
    let first = |start: &str| text.starts_with(start);
    if first("Face Verified") {
        Face::Verified
    } else if first("Face not recognized") {
        Face::NotRecognized
    } else if first("Too dark for face authentication") {
        Face::TooDark
    } else if first("Face not detected") {
        Face::NotDetected
    } else if first("Face authentication timed out") {
        Face::TimedOut
    } else if first("Face authentication unavailable") {
        Face::Unavailable
    } else {
        Face::Other
    }
}

/// The answer to Gaze's request to confirm a recognized face, or `None` if the
/// prompt is something else. Nothing is sent until the user says so.
pub fn confirmation(prompt: &str) -> Option<&'static str> {
    let prompt = prompt.trim();
    if !prompt.starts_with("Face Verified") {
        None
    } else if prompt.contains("Type 'yes' to confirm") {
        Some("yes")
    } else if prompt.contains("Press Enter to confirm") {
        Some("")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fprintd_strings() {
        for ready in [
            "Place your finger on the fingerprint reader",
            "Place your right index finger on the fingerprint reader",
            "Place your left little finger on Goodix MOC Fingerprint Sensor",
            "Swipe your finger across the fingerprint reader",
            "Swipe your right thumb across Upek TouchChip",
        ] {
            assert_eq!(finger(ready), Finger::Ready, "{ready}");
        }
        for retry in RETRIES {
            assert_eq!(finger(retry), Finger::Retry, "{retry}");
        }
        assert_eq!(finger("Failed to match fingerprint"), Finger::NoMatch);
        assert_eq!(finger("Verification timed out"), Finger::TimedOut);
        assert_eq!(finger("An unknown error occurred"), Finger::Other);
        assert_eq!(finger("Something new"), Finger::Other);
    }

    #[test]
    fn gaze_strings() {
        for (text, expected) in [
            ("Please look at the camera", Face::Looking),
            ("Please look at the camera or enter password", Face::Looking),
            (
                "Password incorrect. Please look at the camera",
                Face::Looking,
            ),
            ("Face Verified.", Face::Verified),
            (
                "Face not recognized. Enter your password.",
                Face::NotRecognized,
            ),
            ("Face not detected. Enter your password.", Face::NotDetected),
            (
                "Too dark for face authentication. Enter your password.",
                Face::TooDark,
            ),
            (
                "Face authentication timed out. Enter your password.",
                Face::TimedOut,
            ),
            (
                "Face authentication unavailable. Enter your password.",
                Face::Unavailable,
            ),
            (
                "Keyring unlock unavailable. Enter your password.",
                Face::Other,
            ),
        ] {
            assert_eq!(face(text), expected, "{text}");
        }
    }

    #[test]
    fn gaze_confirmation_prompts() {
        assert_eq!(
            confirmation("Face Verified. Type 'yes' to confirm."),
            Some("yes")
        );
        assert_eq!(
            confirmation("Face Verified. Press Enter to confirm."),
            Some("")
        );
        assert_eq!(
            confirmation("Face Verified. Press Enter to confirm, Esc to cancel."),
            Some("")
        );
        assert_eq!(confirmation("Password: "), None);
        assert_eq!(confirmation("Face Verified."), None);
    }
}
