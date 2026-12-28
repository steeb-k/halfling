//! A value that was just asked for and has not been reported back yet.
//!
//! Without this, rapid key presses would each step from the old value, and a
//! late report of an earlier press would undo a later one.

use std::time::{Duration, Instant};

/// How long a request outranks what is being reported.
pub(crate) const PATIENCE: Duration = Duration::from_millis(500);

pub(crate) struct Pending<T>(Option<(T, Instant)>);

impl<T> Default for Pending<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T: Copy> Pending<T> {
    pub fn set(&mut self, value: T, now: Instant) {
        self.0 = Some((value, now));
    }

    pub fn clear(&mut self) {
        self.0 = None;
    }

    /// What to show, given what is reported. The request stands until the
    /// report agrees with it or `PATIENCE` runs out.
    pub fn resolve(&mut self, reported: T, now: Instant, agrees: impl Fn(T, T) -> bool) -> T {
        match self.0 {
            Some((wanted, since)) if now.duration_since(since) < PATIENCE => {
                if agrees(wanted, reported) {
                    self.0 = None;
                    reported
                } else {
                    wanted
                }
            }
            _ => {
                self.0 = None;
                reported
            }
        }
    }
}

/// Levels are stored coarsely by the hardware and PipeWire.
pub(crate) fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.006
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_stands_until_confirmed_or_too_old() {
        let start = Instant::now();
        let later = |ms| start + Duration::from_millis(ms);
        let mut pending = Pending::default();
        assert_eq!(pending.resolve(0.3, start, close), 0.3);

        pending.set(0.5, start);
        // A late report of an earlier value.
        assert_eq!(pending.resolve(0.45, later(10), close), 0.5);
        assert_eq!(pending.resolve(0.501, later(20), close), 0.501);
        // Confirmed, so a later outside change shows at once.
        assert_eq!(pending.resolve(0.2, later(30), close), 0.2);

        pending.set(0.5, start);
        assert_eq!(pending.resolve(0.45, later(600), close), 0.45);
    }
}
