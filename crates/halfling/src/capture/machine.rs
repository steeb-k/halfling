//! What a capture goes through: the delay, the request to niri, and the wait
//! for niri to say what came of it. Plain data; the clock is the `now` passed
//! in, and what niri does is told to it.
//!
//! A patched niri answers the request itself with what came of it (see
//! [`Machine::answered`] and [`Machine::result`]). An unpatched one says
//! `ScreenshotCaptured` when there is a picture, and nothing at all
//! otherwise: not for a canceled picker, not for a window that is gone, not for
//! a refusal. So a picture that does not come is given up on. For the picker
//! the shell finds out when it has gone (see `sentinel`), and a picture not
//! following soon after means that it was canceled.

use std::time::{Duration, Instant};

use halfling_ipc::CAPTURE_PATIENCE;
use halfling_ipc::capture::{CaptureMode, Take};
use halfling_niri::ShotResult;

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
    /// niri will answer the request made under this ticket; its events say
    /// nothing about this capture.
    asked: Option<u64>,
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

    /// niri is about to be asked, which `answers` tells whether it answers with
    /// what comes of it. Without that, a region capture takes the place of one
    /// still waiting; with it, niri says whether its picker was up already.
    pub fn shooting(
        &mut self,
        job: Job,
        target: Target,
        answers: bool,
        now: Instant,
    ) -> Vec<Effect> {
        let earlier = if answers || job.take.mode != CaptureMode::Region {
            None
        } else {
            self.waiting.iter().position(Waiting::region)
        };
        self.waiting.push(Waiting {
            asked: answers.then_some(job.ticket),
            job,
            target,
            since: now,
            gone: None,
            unsaved: None,
            also: Vec::new(),
        });
        earlier
            .map(|at| self.take_over(at, self.waiting.len() - 1))
            .into_iter()
            .collect()
    }

    /// Puts the region capture at `new` in the place of the earlier one at
    /// `at`, whose picker is the one that is up.
    fn take_over(&mut self, at: usize, new: usize) -> Effect {
        let old = self.waiting.remove(at);
        let new = &mut self.waiting[new - 1];
        new.also = old.also;
        new.also.push(old.target.clone());
        // The answer to come is the old request's, and the picker does what
        // that one asked.
        if old.asked.is_some() {
            new.asked = old.asked;
            new.job.take.copy = old.job.take.copy;
        }
        Effect::Done(old.job, old.target, Outcome::Canceled)
    }

    fn asked_as(&self, ticket: u64) -> Option<usize> {
        self.waiting
            .iter()
            .position(|w| w.asked.unwrap_or(w.job.ticket) == ticket)
    }

    /// Where niri may have been told to write for the request `ticket`.
    pub fn paths(&self, ticket: u64) -> Vec<String> {
        self.asked_as(ticket).map_or_else(Vec::new, |at| {
            let waiting = &self.waiting[at];
            std::iter::once(&waiting.target)
                .chain(&waiting.also)
                .map(|target| target.path.clone())
                .collect()
        })
    }

    /// niri's answer to the request made under `ticket`.
    pub fn result(&mut self, ticket: u64, result: &ShotResult) -> Vec<Effect> {
        let Some(at) = self.asked_as(ticket) else {
            return Vec::new();
        };
        if result.picker_was_up()
            && let Some(standing) = self.waiting[..at].iter().rposition(Waiting::region)
        {
            return vec![self.take_over(standing, at)];
        }
        let outcome = match result {
            ShotResult::Saved { path } => {
                let waiting = &mut self.waiting[at];
                if waiting.target.path != *path {
                    // A picker that was already up saves where it was first
                    // told to.
                    waiting.target = waiting
                        .also
                        .iter()
                        .find(|target| target.path == *path)
                        .cloned()
                        .unwrap_or_else(|| Target {
                            path: path.clone(),
                            temporary: false,
                        });
                }
                Outcome::File
            }
            ShotResult::NotSaved => Outcome::NoFile,
            ShotResult::Canceled => Outcome::Canceled,
            ShotResult::Failed { message } => Outcome::Failed(message.clone()),
        };
        vec![self.finish(at, outcome)]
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
        match self.asked_as(ticket) {
            Some(at) => vec![self.finish(at, Outcome::Failed(why))],
            None => Vec::new(),
        }
    }

    /// niri has taken a picture, of its own accord or ours. Only the file
    /// asked for says whose it is.
    pub fn captured(&mut self, path: Option<&str>, now: Instant) -> Vec<Effect> {
        let Some(path) = path else {
            for waiting in self.waiting.iter_mut().filter(|w| w.asked.is_none()) {
                waiting.unsaved = Some(now);
            }
            return Vec::new();
        };
        let unasked = |w: &Waiting| w.asked.is_none();
        if let Some(at) = self
            .waiting
            .iter()
            .position(|w| unasked(w) && w.target.path == path)
        {
            return vec![self.finish(at, Outcome::File)];
        }
        // A picker that was already up saves where it was first told to.
        let earlier = self.waiting.iter().enumerate().find_map(|(at, w)| {
            let target = w.also.iter().find(|target| target.path == path);
            let target = target.filter(|_| unasked(w))?;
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
