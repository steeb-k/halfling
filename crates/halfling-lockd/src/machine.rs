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
/// that the session is locked is taken instead. That is for another locker,
/// which leaves no note.
const HINT_AFTER: Duration = Duration::from_secs(2);
/// What of the limit before a sleep is kept for halfling's locker when a custom
/// one fails: it takes 0.3 s at rest and up to 2.5 s under extreme load.
const RESERVE: Duration = Duration::from_millis(2500);
/// How long the session has to stay locked after the custom command that locked
/// it has ended: after an unlock, logind's word is a moment late.
const ORPHANED: Duration = Duration::from_secs(1);
/// How long after a fallback halfling's locker is waited for, to tell the user.
const TELL_WITHIN: Duration = Duration::from_secs(60);

/// How long a custom lock command has before a sleep.
fn share(limit: Duration) -> Duration {
    limit.saturating_sub(RESERVE).max(limit / 4)
}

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
    /// logind's `Lock` signal, or a request on the socket. `custom`: the lock
    /// command as it is now is not halfling's own.
    Asked {
        custom: bool,
    },
    /// `PrepareForSleep(true)`, with `lock_before_sleep` as it is now.
    Sleeping {
        lock: bool,
        custom: bool,
    },
    Resumed,
    Tick,
    /// The custom command of the attempt `id` could not be started or ended
    /// with a failure; `hint` is logind's `LockedHint` asked after that.
    Failed {
        id: u64,
        hint: bool,
    },
    /// The same, for one that ended well.
    Ended {
        id: u64,
        hint: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    Failed,
    TooSlow,
    /// It locked and is gone, and the session is still locked.
    Gone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Run halfling's lock screen.
    Start,
    /// Run the custom lock command, as the attempt `id`.
    StartCustom { id: u64 },
    /// Kill the command of the attempt `id`, then run halfling's lock screen.
    Fallback { id: u64, why: Why },
    /// Halfling's lock screen is up in place of the custom one: note it, for
    /// the user to be told.
    Tell,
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
    /// The screen is to be locked.
    lock: bool,
    /// The lock command is a custom one.
    custom: bool,
    /// Halfling's own has taken its place.
    fell_back: bool,
    /// The inhibitor has been let go.
    released: bool,
    /// The lock was seen on screen before that.
    confirmed: bool,
    first_start: Option<Instant>,
    last_start: Option<Instant>,
    starts: u32,
}

impl Sleep {
    fn started(&mut self, now: Instant) {
        self.first_start.get_or_insert(now);
        self.last_start = Some(now);
        self.starts += 1;
    }

    fn start(&mut self, now: Instant) -> Action {
        self.started(now);
        Action::Start
    }
}

/// A custom lock command that has not been seen to lock.
#[derive(Debug, Clone, Copy)]
struct Custom {
    id: u64,
    until: Instant,
}

#[derive(Debug)]
pub struct Machine {
    /// The longest sleep is held back.
    limit: Duration,
    sleep: Option<Sleep>,
    restarts: Restarts,
    /// The last start because somebody asked.
    asked: Option<Instant>,
    custom: Option<Custom>,
    attempts: u64,
    /// The attempt that locked the session, until it has ended.
    holder: Option<u64>,
    /// One that has ended with the session locked, and when.
    orphaned: Option<(u64, Instant)>,
    /// A fallback, of which the user is still to be told.
    fell_back: Option<Instant>,
}

impl Machine {
    pub fn new(limit: Duration) -> Self {
        Self {
            limit,
            sleep: None,
            restarts: Restarts::default(),
            asked: None,
            custom: None,
            attempts: 0,
            holder: None,
            orphaned: None,
            fell_back: None,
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
            || self.custom.is_some()
            || self.orphaned.is_some()
            || self.fell_back.is_some()
    }

    /// Halfling's locker was started in place of a custom one a moment ago:
    /// the custom one is not to be run beside it.
    fn falling_back(&self, now: Instant) -> bool {
        self.fell_back
            .is_some_and(|at| now.saturating_duration_since(at) < self.limit)
    }

    fn attempt(&mut self, now: Instant, within: Duration) -> Action {
        self.attempts += 1;
        self.fell_back = None;
        self.orphaned = None;
        let id = self.attempts;
        self.custom = Some(Custom {
            id,
            until: now + within,
        });
        Action::StartCustom { id }
    }

    fn fall_back(&mut self, id: u64, why: Why, now: Instant) -> Action {
        self.custom = None;
        self.fell_back = Some(now);
        if let Some(sleep) = self.sleep.as_mut() {
            sleep.fell_back = true;
            // Halfling's locker has its tries and its time from here.
            sleep.first_start = Some(now);
            sleep.last_start = Some(now);
            sleep.starts = 1;
        }
        Action::Fallback { id, why }
    }

    pub fn handle(&mut self, event: Event, seen: Seen, now: Instant) -> Vec<Action> {
        match event {
            // A second locker is turned away by the file lock, but there is no
            // use in starting one.
            Event::Asked { custom } => {
                let same = self
                    .asked
                    .is_some_and(|at| now.saturating_duration_since(at) < SAME);
                // One that sleep waits for, or a custom command that is at it,
                // is seen to already.
                if seen.locker == Status::Locked || same || self.waiting() || self.custom.is_some()
                {
                    return Vec::new();
                }
                self.asked = Some(now);
                // A lock that lost its locker is halfling's.
                if custom && seen.locker != Status::Abandoned && !self.falling_back(now) {
                    vec![self.attempt(now, self.limit)]
                } else {
                    vec![Action::Start]
                }
            }
            Event::Sleeping { lock, custom } => self.sleeps(lock, custom, seen, now),
            Event::Resumed => self.resumed(seen, now),
            Event::Tick => self.tick(seen, now),
            Event::Failed { id, hint } => {
                let trying = self.custom.is_some_and(|custom| custom.id == id);
                if trying && !seen.confirmed() && !hint {
                    return vec![self.fall_back(id, Why::Failed, now)];
                }
                if trying {
                    // Locked all the same: a second start of a locker that was
                    // up already, say.
                    self.custom = None;
                }
                self.ended(id, hint, now);
                Vec::new()
            }
            Event::Ended { id, hint } => {
                self.ended(id, hint, now);
                Vec::new()
            }
        }
    }

    /// The command of the attempt `id` has ended, with all it started.
    fn ended(&mut self, id: u64, hint: bool, now: Instant) {
        if self.holder == Some(id) {
            self.holder = None;
            self.orphaned = hint.then_some((id, now));
        }
    }

    fn sleeps(&mut self, lock: bool, custom: bool, seen: Seen, now: Instant) -> Vec<Action> {
        // Said twice: the wait is not started over. One that is over belongs to
        // an earlier sleep, whose wake was missed.
        if self.waiting() {
            return Vec::new();
        }
        let mut sleep = Sleep {
            since: now,
            lock,
            custom,
            fell_back: false,
            released: false,
            confirmed: false,
            first_start: None,
            last_start: None,
            starts: 0,
        };
        let mut actions = Vec::new();
        if !lock || seen.confirmed() {
            sleep.released = true;
            sleep.confirmed = lock;
            actions.push(Action::Release);
        }
        // Also for a lock that lost its locker: somebody has to be there to
        // unlock it.
        if lock && seen.locker != Status::Locked {
            let share = share(self.limit);
            if let Some(running) = self.custom.as_mut() {
                // Asked for a moment ago: it has no longer than a new one.
                running.until = running.until.min(now + share);
                sleep.started(now);
            } else if custom && seen.locker != Status::Abandoned && !self.falling_back(now) {
                sleep.started(now);
                actions.push(self.attempt(now, share));
            } else {
                sleep.fell_back = custom;
                actions.push(sleep.start(now));
            }
        }
        self.sleep = Some(sleep);
        actions
    }

    fn resumed(&mut self, seen: Seen, now: Instant) -> Vec<Action> {
        let mut actions = vec![Action::Inhibit];
        // Once more for a machine that went to sleep without it. Not for one
        // that was seen locked: it may have been unlocked by now.
        if let Some(sleep) = self.sleep.take()
            && sleep.lock
            && !sleep.confirmed
            && seen.locker != Status::Locked
            && self.custom.is_none()
        {
            if sleep.custom && !sleep.fell_back {
                actions.push(self.attempt(now, self.limit));
            } else {
                actions.push(Action::Start);
            }
        }
        actions
    }

    fn tick(&mut self, seen: Seen, now: Instant) -> Vec<Action> {
        let mut actions = Vec::new();
        // Another locker leaves no note: only logind's word.
        let by_word = seen.hint && seen.locker != Status::Locked;
        if let Some(at) = self.fell_back {
            if seen.confirmed() {
                self.fell_back = None;
                actions.push(Action::Tell);
            } else if now.saturating_duration_since(at) >= TELL_WITHIN {
                self.fell_back = None;
            }
        }
        if let Some(custom) = self.custom {
            if seen.confirmed() || by_word {
                self.custom = None;
                if by_word {
                    self.holder.get_or_insert(custom.id);
                }
            } else if now >= custom.until {
                actions.push(self.fall_back(custom.id, Why::TooSlow, now));
            }
        }
        if let Some((id, at)) = self.orphaned {
            if !by_word {
                self.orphaned = None;
            } else if now.saturating_duration_since(at) >= ORPHANED {
                self.orphaned = None;
                actions.push(self.fall_back(id, Why::Gone, now));
            }
        }

        let Some(sleep) = self.sleep.as_mut().filter(|sleep| !sleep.released) else {
            if self.restarts.check(seen.locker, now) {
                actions.push(Action::Start);
            }
            return actions;
        };
        let since = |at: Option<Instant>| at.map(|at| now.saturating_duration_since(at));
        // A custom command is believed at once. Halfling's own is given its
        // chance to show itself first.
        let by_hint = by_word
            && ((sleep.custom && !sleep.fell_back)
                || since(sleep.first_start).is_some_and(|since| since >= HINT_AFTER));
        if seen.confirmed() || by_hint {
            sleep.released = true;
            sleep.confirmed = true;
            actions.push(Action::Release);
        } else if now.saturating_duration_since(sleep.since) >= self.limit {
            sleep.released = true;
            actions.extend([Action::GaveUp, Action::Release]);
        } else if self.custom.is_none()
            && seen.locker != Status::Locked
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
