//! The rule by which the shell keeps a locked session supplied with a locker.

use std::time::{Duration, Instant};

use crate::marker::{Files, Marker};

/// The longest wait between two tries. It never gives up: the alternative is a
/// session that cannot be unlocked.
const LONGEST: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Unlocked,
    Locked,
    /// Locked, and the locker is gone.
    Abandoned,
}

pub fn status(marker: Option<&Marker>, alive: bool, niri: &str) -> Status {
    match marker {
        // A note left by an earlier run of niri means nothing now.
        Some(marker) if marker.niri == niri => {
            if alive {
                Status::Locked
            } else {
                Status::Abandoned
            }
        }
        _ => Status::Unlocked,
    }
}

impl Files {
    pub fn status(&self, niri: &str) -> Status {
        // The note is read again when nobody holds the lock: a locker removes
        // it before letting go, so one that has just unlocked is not taken for
        // one that died.
        let marker = self.read();
        let alive = self.alive();
        let marker = if alive { marker } else { self.read() };
        status(marker.as_ref(), alive, niri)
    }
}

/// When to start the locker again.
#[derive(Debug, Default)]
pub struct Restarts {
    tries: u32,
    next: Option<Instant>,
}

impl Restarts {
    /// Called with each look at the session. True if a locker should be started
    /// now.
    pub fn check(&mut self, status: Status, now: Instant) -> bool {
        match status {
            Status::Unlocked => {
                *self = Self::default();
                false
            }
            // Staying up for a while earns a quick restart again.
            Status::Locked => {
                if self.next.is_some_and(|next| now >= next + LONGEST) {
                    *self = Self::default();
                }
                false
            }
            Status::Abandoned => {
                if self.next.is_some_and(|next| now < next) {
                    return false;
                }
                let wait = Duration::from_secs(1 << self.tries.min(5)).min(LONGEST);
                self.tries = self.tries.saturating_add(1);
                self.next = Some(now + wait);
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marker() -> Marker {
        Marker {
            niri: "a".into(),
            pid: 1,
            shown: true,
            tries: Default::default(),
        }
    }

    #[test]
    fn only_a_note_from_this_niri_counts() {
        let marker = marker();
        assert_eq!(status(Some(&marker), true, "a"), Status::Locked);
        assert_eq!(status(Some(&marker), false, "a"), Status::Abandoned);
        assert_eq!(status(Some(&marker), false, "b"), Status::Unlocked);
        assert_eq!(status(None, true, "a"), Status::Unlocked);
    }

    #[test]
    fn restarts_back_off_and_never_stop() {
        let start = Instant::now();
        let mut restarts = Restarts::default();
        let mut started = Vec::new();
        for second in 0..200 {
            let now = start + Duration::from_secs(second);
            if restarts.check(Status::Abandoned, now) {
                started.push(second);
            }
        }
        assert_eq!(&started[..7], &[0, 1, 3, 7, 15, 31, 61]);
        assert_eq!(started.last(), Some(&181));
    }

    #[test]
    fn unlocking_resets_the_wait() {
        let start = Instant::now();
        let mut restarts = Restarts::default();
        assert!(restarts.check(Status::Abandoned, start));
        assert!(!restarts.check(Status::Unlocked, start));
        assert!(restarts.check(Status::Abandoned, start));
    }
}
