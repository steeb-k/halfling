//! What a capture goes through: the delay, the request to niri, and the wait
//! for niri to say what came of it. Plain data; the clock is the `now` passed
//! in, and what niri does is told to it.
//!
//! niri says `ScreenshotCaptured` when there is a picture, and nothing at all
//! otherwise: not for a canceled picker, not for a window that is gone, not for
//! a refusal. So a picture that does not come is given up on. For the picker
//! there is one more sign: no window has the keyboard while it is up, so a
//! window getting it back with no picture following means it was canceled.

use std::time::{Duration, Instant};

use halfling_ipc::CAPTURE_PATIENCE;
use halfling_ipc::capture::{CaptureMode, Take};

/// How long niri has for a picture that needs no one's hand.
const PATIENCE: Duration = Duration::from_secs(10);
/// How long after the picker has gone its picture may still arrive: it is
/// encoded and written first.
const AFTER_PICKER: Duration = Duration::from_secs(8);

/// One capture that was asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    pub ticket: u64,
    pub take: Take,
    /// The window chosen when it was asked for; else the one in front when
    /// the time comes.
    pub window: Option<u64>,
    /// The output chosen when it was asked for.
    pub output: Option<String>,
}

/// Where the picture was asked to go.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Target {
    /// `None` when niri's own `screenshot-path` decides.
    pub path: Option<String>,
    /// The file is only there to be read and removed.
    pub temporary: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// niri wrote this file.
    File(String),
    /// niri took the picture and wrote no file.
    NoFile,
    Failed(String),
    /// Said nothing about.
    Canceled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Show this many seconds left.
    Countdown(u32),
    HideCountdown,
    /// The time has come: get out of the way, then call
    /// [`Machine::shooting`] and ask niri.
    Shoot(Job),
    Done(Job, Target, Outcome),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Picker {
    /// No window has had the keyboard yet.
    Unknown,
    /// A window has it.
    NotYet,
    Up,
    Gone(Instant),
}

#[derive(Debug)]
struct Waiting {
    job: Job,
    target: Target,
    since: Instant,
    picker: Picker,
    /// Where earlier region captures, which this one took the place of, were
    /// told to save: niri's picker may still be the first one's.
    also: Vec<Target>,
}

impl Waiting {
    fn region(&self) -> bool {
        self.job.take.mode == CaptureMode::Region
    }

    fn deadline(&self) -> Instant {
        match self.picker {
            Picker::Gone(at) => at + AFTER_PICKER,
            _ if self.region() => self.since + CAPTURE_PATIENCE,
            _ => self.since + PATIENCE,
        }
    }
}

#[derive(Debug, Default)]
pub struct Machine {
    countdown: Option<(Job, Instant)>,
    waiting: Vec<Waiting>,
}

fn seconds_left(until: Instant, now: Instant) -> u32 {
    let left = until.saturating_duration_since(now);
    left.as_secs() as u32 + u32::from(left.subsec_nanos() > 0)
}

impl Machine {
    /// Takes a new capture on. One still counting down gives way to it.
    pub fn start(&mut self, job: Job, now: Instant) -> Vec<Effect> {
        let mut effects = self.cancel_countdown();
        let delay = job.take.delay;
        if delay == 0 {
            effects.push(Effect::Shoot(job));
        } else {
            effects.push(Effect::Countdown(delay));
            self.countdown = Some((job, now + Duration::from_secs(delay.into())));
        }
        effects
    }

    #[cfg(test)]
    fn counting(&self) -> bool {
        self.countdown.is_some()
    }

    pub fn cancel_countdown(&mut self) -> Vec<Effect> {
        match self.countdown.take() {
            Some((job, _)) => vec![
                Effect::HideCountdown,
                Effect::Done(job, Target::default(), Outcome::Canceled),
            ],
            None => Vec::new(),
        }
    }

    /// Everything that has not happened yet is off, as when the session locks.
    pub fn cancel_all(&mut self) -> Vec<Effect> {
        let mut effects = self.cancel_countdown();
        effects.extend(
            self.waiting
                .drain(..)
                .map(|w| Effect::Done(w.job, w.target, Outcome::Canceled)),
        );
        effects
    }

    /// niri is about to be asked. `keyboard` is the window that has it now.
    /// A region capture takes the place of one still waiting.
    pub fn shooting(
        &mut self,
        job: Job,
        target: Target,
        keyboard: Option<u64>,
        now: Instant,
    ) -> Vec<Effect> {
        let mut effects = Vec::new();
        let mut also = Vec::new();
        if job.take.mode == CaptureMode::Region
            && let Some(at) = self.waiting.iter().position(Waiting::region)
        {
            let old = self.waiting.remove(at);
            also = old.also;
            also.push(old.target.clone());
            effects.push(Effect::Done(old.job, old.target, Outcome::Canceled));
        }
        self.waiting.push(Waiting {
            job,
            target,
            since: now,
            also,
            picker: match keyboard {
                Some(_) => Picker::NotYet,
                None => Picker::Unknown,
            },
        });
        effects
    }

    fn finish(&mut self, at: usize, outcome: Outcome) -> Effect {
        let done = self.waiting.remove(at);
        Effect::Done(done.job, done.target, outcome)
    }

    /// niri could not be asked, or said no.
    pub fn refused(&mut self, ticket: u64, why: String) -> Vec<Effect> {
        match self.waiting.iter().position(|w| w.job.ticket == ticket) {
            Some(at) => vec![self.finish(at, Outcome::Failed(why))],
            None => Vec::new(),
        }
    }

    /// niri has taken a picture, of its own accord or ours.
    pub fn captured(&mut self, path: Option<&str>) -> Vec<Effect> {
        // A picker that was already up saves where it was first told to.
        if let Some(path) = path {
            let earlier = self.waiting.iter().enumerate().find_map(|(at, w)| {
                let is = |t: &&Target| t.path.as_deref() == Some(path);
                Some((at, w.also.iter().find(is)?.clone()))
            });
            if let Some((at, target)) = earlier
                && !self
                    .waiting
                    .iter()
                    .any(|w| w.target.path.as_deref() == Some(path))
            {
                self.waiting[at].target = target;
                return vec![self.finish(at, Outcome::File(path.to_owned()))];
            }
        }
        let waiting = &self.waiting;
        let at = match path {
            // The file asked for, or one whose name niri chose.
            Some(path) => waiting
                .iter()
                .position(|w| w.target.path.as_deref() == Some(path))
                .or_else(|| waiting.iter().position(|w| w.target.path.is_none())),
            // Nothing to know it by: what needs no hand was asked for last.
            None => waiting
                .iter()
                .position(|w| !w.region())
                .or(if waiting.is_empty() { None } else { Some(0) }),
        };
        let Some(at) = at else { return Vec::new() };
        let outcome = match path {
            Some(path) => Outcome::File(path.to_owned()),
            None => Outcome::NoFile,
        };
        vec![self.finish(at, outcome)]
    }

    /// The window with the keyboard has changed.
    pub fn keyboard(&mut self, window: Option<u64>, now: Instant) {
        for waiting in self.waiting.iter_mut().filter(|w| w.region()) {
            waiting.picker = match (waiting.picker, window) {
                (Picker::Unknown | Picker::NotYet, Some(_)) => Picker::NotYet,
                (Picker::NotYet | Picker::Up, None) => Picker::Up,
                (Picker::Up, Some(_)) => Picker::Gone(now),
                (other, _) => other,
            };
        }
    }

    pub fn tick(&mut self, now: Instant) -> Vec<Effect> {
        let mut effects = Vec::new();
        if let Some((_, until)) = self.countdown {
            if now >= until {
                if let Some((job, _)) = self.countdown.take() {
                    effects.push(Effect::HideCountdown);
                    effects.push(Effect::Shoot(job));
                }
            } else {
                effects.push(Effect::Countdown(seconds_left(until, now)));
            }
        }
        while let Some(at) = self.waiting.iter().position(|w| now >= w.deadline()) {
            let outcome = if self.waiting[at].region() {
                Outcome::Canceled
            } else {
                Outcome::Failed("niri did not take the picture".into())
            };
            effects.push(self.finish(at, outcome));
        }
        effects
    }

    /// When `tick` next has something to do.
    pub fn deadline(&self, now: Instant) -> Option<Instant> {
        let count = self.countdown.as_ref().map(|(_, until)| {
            // The next whole second left.
            let below = seconds_left(*until, now).saturating_sub(1);
            *until - Duration::from_secs(below.into())
        });
        self.waiting
            .iter()
            .map(Waiting::deadline)
            .chain(count)
            .min()
    }

    /// The captures niri has been asked for and not answered.
    pub fn targets(&self) -> impl Iterator<Item = &Target> {
        self.waiting
            .iter()
            .flat_map(|w| std::iter::once(&w.target).chain(&w.also))
    }
}

#[cfg(test)]
mod tests;
