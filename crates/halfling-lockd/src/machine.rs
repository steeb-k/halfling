//! When the lock daemon starts a locker, and when it lets the machine sleep.
//! Plain Rust: what is seen goes in, what is to be done comes out.

use std::time::{Duration, Instant};

use halfling_lockinfo::supervise::{Restarts, Status};

/// How long after a start that brought no locker another is tried.
const RETRY: Duration = Duration::from_secs(1);
/// The most tries before one sleep.
const TRIES: u32 = 3;
/// Requests this close together are one: the shell passes logind's on, which the
/// daemon has heard itself, and the locker takes a moment to be seen.
const SAME: Duration = Duration::from_millis(500);
/// How long halfling's own locker is given to show itself before logind's word
/// that the session is locked is taken instead. That is for a lock that
/// something else made, which leaves no note.
const HINT_AFTER: Duration = Duration::from_secs(2);

/// The session as it is at the moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    /// halfling's locker, by its file lock and note.
    pub locker: Status,
    /// Its note says that the compositor has confirmed the lock.
    pub shown: bool,
    /// logind's `LockedHint`, as last asked.
    pub hint: bool,
}

impl Seen {
    /// halfling's lock is on screen. It stays there if the locker dies.
    fn confirmed(&self) -> bool {
        self.locker != Status::Unlocked && self.shown
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// logind's `Lock` signal, or a request on the socket.
    Asked,
    /// `PrepareForSleep(true)`. The screen is always locked before a sleep.
    Sleeping,
    Resumed,
    Tick,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Run halfling's lock screen.
    Start,
    /// Let the machine sleep: close the inhibitor.
    Release,
    /// Ask for the inhibitor again.
    Inhibit,
    /// The machine sleeps without the lock screen having been seen.
    GaveUp,
}

#[derive(Debug)]
struct Sleep {
    since: Instant,
    /// The inhibitor has been let go.
    released: bool,
    /// The lock was seen on screen before that.
    confirmed: bool,
    first_start: Option<Instant>,
    last_start: Option<Instant>,
    starts: u32,
}

impl Sleep {
    fn start(&mut self, now: Instant) -> Action {
        self.first_start.get_or_insert(now);
        self.last_start = Some(now);
        self.starts += 1;
        Action::Start
    }
}

#[derive(Debug)]
pub struct Machine {
    /// The longest sleep is held back.
    limit: Duration,
    sleep: Option<Sleep>,
    restarts: Restarts,
    /// The last start because somebody asked.
    asked: Option<Instant>,
}

impl Machine {
    pub fn new(limit: Duration) -> Self {
        Self {
            limit,
            sleep: None,
            restarts: Restarts::default(),
            asked: None,
        }
    }

    pub fn set_limit(&mut self, limit: Duration) {
        self.limit = limit;
    }

    /// Between word of a sleep and word of the wake.
    pub fn sleeping(&self) -> bool {
        self.sleep.is_some()
    }

    /// Sleep is being held back.
    pub fn waiting(&self) -> bool {
        self.sleep.as_ref().is_some_and(|sleep| !sleep.released)
    }

    /// Something is being waited for: look often, at `LockedHint` too.
    pub fn watching(&self) -> bool {
        self.waiting()
    }

    pub fn handle(&mut self, event: Event, seen: Seen, now: Instant) -> Vec<Action> {
        match event {
            // A second locker is turned away by the file lock, but there is no
            // use in starting one.
            Event::Asked => {
                let same = self
                    .asked
                    .is_some_and(|at| now.saturating_duration_since(at) < SAME);
                // One that sleep waits for is seen to already.
                if seen.locker == Status::Locked || same || self.waiting() {
                    return Vec::new();
                }
                self.asked = Some(now);
                vec![Action::Start]
            }
            Event::Sleeping => self.sleeps(seen, now),
            Event::Resumed => self.resumed(seen),
            Event::Tick => self.tick(seen, now),
        }
    }

    fn sleeps(&mut self, seen: Seen, now: Instant) -> Vec<Action> {
        // Said twice: the wait is not started over. One that is over belongs to
        // an earlier sleep, whose wake was missed.
        if self.waiting() {
            return Vec::new();
        }
        let mut sleep = Sleep {
            since: now,
            released: false,
            confirmed: false,
            first_start: None,
            last_start: None,
            starts: 0,
        };
        let mut actions = Vec::new();
        if seen.confirmed() {
            sleep.released = true;
            sleep.confirmed = true;
            actions.push(Action::Release);
        }
        // Also for a lock that lost its locker: somebody has to be there to
        // unlock it.
        if seen.locker != Status::Locked {
            actions.push(sleep.start(now));
        }
        self.sleep = Some(sleep);
        actions
    }

    fn resumed(&mut self, seen: Seen) -> Vec<Action> {
        let mut actions = vec![Action::Inhibit];
        // Once more for a machine that went to sleep without it. Not for one
        // that was seen locked: it may have been unlocked by now.
        if let Some(sleep) = self.sleep.take()
            && !sleep.confirmed
            && seen.locker != Status::Locked
        {
            actions.push(Action::Start);
        }
        actions
    }

    fn tick(&mut self, seen: Seen, now: Instant) -> Vec<Action> {
        let Some(sleep) = self.sleep.as_mut().filter(|sleep| !sleep.released) else {
            return if self.restarts.check(seen.locker, now) {
                vec![Action::Start]
            } else {
                Vec::new()
            };
        };
        let mut actions = Vec::new();
        let since = |at: Option<Instant>| at.map(|at| now.saturating_duration_since(at));
        // A lock of somebody else's leaves no note: only logind's word, which
        // is taken after halfling's own locker has had its chance.
        let by_hint = seen.hint
            && seen.locker != Status::Locked
            && since(sleep.first_start).is_some_and(|since| since >= HINT_AFTER);
        if seen.confirmed() || by_hint {
            sleep.released = true;
            sleep.confirmed = true;
            actions.push(Action::Release);
        } else if now.saturating_duration_since(sleep.since) >= self.limit {
            sleep.released = true;
            actions.extend([Action::GaveUp, Action::Release]);
        } else if seen.locker != Status::Locked
            && sleep.starts < TRIES
            && since(sleep.last_start).is_none_or(|since| since >= RETRY)
        {
            actions.push(sleep.start(now));
        }
        actions
    }
}

#[cfg(test)]
mod tests;
