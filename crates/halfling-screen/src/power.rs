//! A power menu that asks before the actions that end things.

use std::time::{Duration, Instant};

/// How soon after a confirmation appears its button is believed, so that a
/// double click on the menu does not go straight through.
pub const ARMING: Duration = Duration::from_millis(400);

/// Where a power menu is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PowerMenu<A> {
    #[default]
    Closed,
    Open,
    /// Asking "are you sure", since when.
    Confirming(A, Instant),
}

/// An action of the menu.
pub trait Confirmable: Copy + PartialEq {
    fn needs_confirmation(self) -> bool;
}

impl<A: Confirmable> PowerMenu<A> {
    /// The header's Power button.
    pub fn toggle(&mut self) {
        *self = match self {
            Self::Closed => Self::Open,
            _ => Self::Closed,
        };
    }

    /// A row of the menu. Returns the action if it is to happen now. The rows
    /// are still there while the menu slides shut, but no longer do anything.
    pub fn choose(&mut self, action: A, now: Instant) -> Option<A> {
        if *self != Self::Open {
            return None;
        }
        if action.needs_confirmation() {
            *self = Self::Confirming(action, now);
            None
        } else {
            *self = Self::Closed;
            Some(action)
        }
    }

    /// Returns what was being asked about.
    pub fn cancel(&mut self) -> Option<A> {
        let asked = match *self {
            Self::Confirming(action, _) => Some(action),
            _ => None,
        };
        *self = Self::Open;
        asked
    }

    /// The confirmation's own button.
    pub fn confirm(&mut self, now: Instant) -> Option<A> {
        match *self {
            Self::Confirming(action, since) if now.duration_since(since) >= ARMING => {
                *self = Self::Closed;
                Some(action)
            }
            _ => None,
        }
    }
}
