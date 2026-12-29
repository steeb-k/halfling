//! What a capture goes through: the delay, the request to niri, and the wait
//! for niri to say what came of it. Plain data; the clock is the `now` passed
//! in, and what niri does is told to it.
//!
//! niri says `ScreenshotCaptured` when there is a picture, and nothing at all
//! otherwise: not for a canceled picker, not for a window that is gone, not for
//! a refusal. So a picture that does not come is given up on. For the picker
//! the shell finds out when it has gone (see `sentinel`), and a picture not
//! following soon after means that it was canceled.

use std::time::{Duration, Instant};

use halfling_ipc::CAPTURE_PATIENCE;
use halfling_ipc::capture::{CaptureMode, Take};

/// How long niri has for a picture that needs no one's hand.
const PATIENCE: Duration = Duration::from_secs(10);
/// How long after the picker has gone its picture may still arrive: it is
/// encoded and written first.
const AFTER_PICKER: Duration = Duration::from_secs(3);
/// niri told of a picture without a file. That may be someone else's, so ours
/// has this long to come.
const SETTLE: Duration = Duration::from_secs(1);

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
    pub path: String,
    /// The file is only there to be read and removed.
    pub temporary: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// niri wrote the file asked for.
    File,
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

#[derive(Debug)]
struct Waiting {
    job: Job,
    target: Target,
    since: Instant,
    /// When niri's picker went away.
    gone: Option<Instant>,
    /// When niri last told of a picture without a file.
    unsaved: Option<Instant>,
    /// Where earlier region captures, which this one took the place of, were
    /// told to save: niri's picker may still be the first one's.
    also: Vec<Target>,
}

impl Waiting {
    fn region(&self) -> bool {
        self.job.take.mode == CaptureMode::Region
    }

    /// When the picture without a file is taken to be this one's. One that was
    /// made while the picker was up is not.
    fn settled(&self) -> Option<Instant> {
        let unsaved = self.unsaved?;
        if !self.region() {
            return Some(unsaved + SETTLE);
        }
        let gone = self.gone?;
        (unsaved + SETTLE >= gone).then(|| unsaved.max(gone) + SETTLE)
    }

    /// When it is over if nothing more is heard, and how.
    fn end(&self) -> (Instant, Outcome) {
        if let Some(settled) = self.settled() {
            return (settled, Outcome::NoFile);
        }
        match (self.region(), self.gone) {
            (true, Some(gone)) => (gone + AFTER_PICKER, Outcome::Canceled),
            (true, None) => (self.since + CAPTURE_PATIENCE, Outcome::Canceled),
            (false, _) => (
                self.since + PATIENCE,
                Outcome::Failed("niri did not take the picture".into()),
            ),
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

    /// niri is about to be asked. A region capture takes the place of one
    /// still waiting.
    pub fn shooting(&mut self, job: Job, target: Target, now: Instant) -> Vec<Effect> {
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
            gone: None,
            unsaved: None,
            also,
        });
        effects
    }

    /// Whether the region capture `ticket` is still open.
    pub fn choosing(&self, ticket: u64) -> bool {
        self.waiting
            .iter()
            .any(|w| w.region() && w.job.ticket == ticket)
    }

    /// Whether any region capture is waiting for niri's picker to go.
    pub fn picker_up(&self) -> bool {
        self.waiting.iter().any(|w| w.region() && w.gone.is_none())
    }

    /// niri's picker is not there, or no longer.
    pub fn picker_gone(&mut self, now: Instant) {
        for waiting in self.waiting.iter_mut().filter(|w| w.region()) {
            waiting.gone.get_or_insert(now);
        }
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

    /// niri has taken a picture, of its own accord or ours. Only the file
    /// asked for says whose it is.
    pub fn captured(&mut self, path: Option<&str>, now: Instant) -> Vec<Effect> {
        let Some(path) = path else {
            for waiting in &mut self.waiting {
                waiting.unsaved = Some(now);
            }
            return Vec::new();
        };
        if let Some(at) = self.waiting.iter().position(|w| w.target.path == path) {
            return vec![self.finish(at, Outcome::File)];
        }
        // A picker that was already up saves where it was first told to.
        let earlier = self.waiting.iter().enumerate().find_map(|(at, w)| {
            let target = w.also.iter().find(|target| target.path == path)?;
            Some((at, target.clone()))
        });
        match earlier {
            Some((at, target)) => {
                self.waiting[at].target = target;
                vec![self.finish(at, Outcome::File)]
            }
            None => Vec::new(),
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
        while let Some(at) = self.waiting.iter().position(|w| now >= w.end().0) {
            let (_, outcome) = self.waiting[at].end();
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
        self.waiting.iter().map(|w| w.end().0).chain(count).min()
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
