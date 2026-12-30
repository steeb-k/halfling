//! What a recording goes through: the selector, the delay, preparing, the
//! recorder running and being stopped. The recorder is behind a trait and the
//! clock is the `now` passed in, so that all of it can be tried without either.

use std::time::{Duration, Instant};

use halfling_ipc::capture::RecordMode;

use super::{Job, Spec};

/// How long a recorder has to finish its file before it is killed.
pub const PATIENCE: Duration = Duration::from_secs(8);
/// A hardware encoder that ends by itself this soon did not work.
const EARLY: Duration = Duration::from_secs(8);

/// A running recorder.
pub trait Handle {
    /// Asks it to finish its file and end.
    fn interrupt(&mut self);
    fn kill(&mut self);
}

/// A program that records. Its end is told to [`Machine::exited`].
pub trait Recorder {
    type Handle: Handle;
    fn start(&mut self, spec: &Spec) -> Result<Self::Handle, String>;
}

/// Why a recording was stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    User,
    Locked,
    OutputLost,
    /// Its mode, scale or rotation: the recorder ends, or records a part of it.
    OutputChanged,
    DiskFull,
    MaxLength,
    Shutdown,
}

#[derive(Debug)]
pub enum Effect {
    /// Show the region selector.
    Select(Job),
    HideSelector,
    /// Show this many seconds left.
    Countdown(u32),
    HideCountdown,
    /// Get out of the picture, prepare, and call [`Machine::prepared`].
    Prepare(Job),
    /// The recorder is running.
    Began(Box<Spec>),
    /// The hardware encoder did not work; software is being used.
    HardwareFailed(Box<Spec>),
    /// The recorder has ended: look at what it wrote. `None` if it was not
    /// asked to.
    Finished(Box<Spec>, Option<Reason>),
    /// No recording came of this ticket: canceled, or why it failed.
    Abandoned(u64, Option<String>),
    /// Prepared for a recording that is no longer wanted.
    Unwanted(Box<Spec>),
}

enum State<H> {
    Idle,
    Selecting(Job),
    Counting(Job, Instant),
    Preparing(Job),
    Running(Box<Running<H>>),
}

struct Running<H> {
    spec: Spec,
    handle: H,
    since: Instant,
    /// Why and when it was asked to end.
    stop: Option<(Reason, Instant)>,
    killed: bool,
}

/// What `record status` and the indicator show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub state: &'static str,
    pub what: String,
    pub seconds: u64,
    pub path: Option<std::path::PathBuf>,
}

pub struct Machine<R: Recorder> {
    recorder: R,
    state: State<R::Handle>,
}

fn seconds_left(until: Instant, now: Instant) -> u32 {
    let left = until.saturating_duration_since(now);
    left.as_secs() as u32 + u32::from(left.subsec_nanos() > 0)
}

impl<R: Recorder> Machine<R> {
    pub fn new(recorder: R) -> Self {
        Self {
            recorder,
            state: State::Idle,
        }
    }

    /// Whether another recording would be one too many.
    pub fn busy(&self) -> bool {
        !matches!(self.state, State::Idle)
    }

    pub fn recorder(&mut self) -> &mut R {
        &mut self.recorder
    }

    /// The running recorder.
    pub fn handle(&self) -> Option<&R::Handle> {
        match &self.state {
            State::Running(running) => Some(&running.handle),
            _ => None,
        }
    }

    /// The running recording, stopping included.
    pub fn running(&self) -> Option<&Spec> {
        match &self.state {
            State::Running(running) => Some(&running.spec),
            _ => None,
        }
    }

    pub fn status(&self, now: Instant) -> Option<Status> {
        let waiting = |state, job: &Job| Status {
            state,
            what: format!("on {}", job.output),
            seconds: 0,
            path: None,
        };
        match &self.state {
            State::Idle => None,
            State::Selecting(job) | State::Counting(job, _) => Some(waiting("waiting", job)),
            State::Preparing(job) => Some(waiting("starting", job)),
            State::Running(running) => Some(Status {
                state: if running.stop.is_some() {
                    "stopping"
                } else {
                    "recording"
                },
                what: running.spec.what(),
                seconds: now.saturating_duration_since(running.since).as_secs(),
                path: Some(running.spec.path.clone()),
            }),
        }
    }

    /// Takes a recording on. `None` while there is another.
    pub fn start(&mut self, job: Job, now: Instant) -> Option<Vec<Effect>> {
        if self.busy() {
            return None;
        }
        if job.record.mode == RecordMode::Region && job.region.is_none() {
            self.state = State::Selecting(job.clone());
            return Some(vec![Effect::Select(job)]);
        }
        Some(self.wait(job, now))
    }

    fn wait(&mut self, job: Job, now: Instant) -> Vec<Effect> {
        let delay = job.record.delay;
        if delay == 0 {
            self.state = State::Preparing(job.clone());
            return vec![Effect::Prepare(job)];
        }
        self.state = State::Counting(job, now + Duration::from_secs(delay.into()));
        vec![Effect::Countdown(delay)]
    }

    /// The region has been confirmed.
    pub fn selected(
        &mut self,
        region: super::Rect,
        origin: (i32, i32),
        now: Instant,
    ) -> Vec<Effect> {
        match std::mem::replace(&mut self.state, State::Idle) {
            State::Selecting(mut job) => {
                job.region = Some((region, origin));
                let mut effects = vec![Effect::HideSelector];
                effects.extend(self.wait(job, now));
                effects
            }
            other => {
                self.state = other;
                Vec::new()
            }
        }
    }

    fn begin(&mut self, spec: Spec, now: Instant) -> Vec<Effect> {
        match self.recorder.start(&spec) {
            Ok(handle) => {
                self.state = State::Running(Box::new(Running {
                    spec: spec.clone(),
                    handle,
                    since: now,
                    stop: None,
                    killed: false,
                }));
                vec![Effect::Began(Box::new(spec))]
            }
            Err(why) => {
                self.state = State::Idle;
                let ticket = spec.ticket;
                vec![
                    Effect::Unwanted(Box::new(spec)),
                    Effect::Abandoned(ticket, Some(why)),
                ]
            }
        }
    }

    pub fn prepared(
        &mut self,
        ticket: u64,
        spec: Result<Spec, String>,
        now: Instant,
    ) -> Vec<Effect> {
        let wanted = matches!(&self.state, State::Preparing(job) if job.ticket == ticket);
        match spec {
            Ok(spec) if wanted => self.begin(spec, now),
            Ok(spec) => vec![Effect::Unwanted(Box::new(spec))],
            Err(why) if wanted => {
                self.state = State::Idle;
                vec![Effect::Abandoned(ticket, Some(why))]
            }
            Err(_) => Vec::new(),
        }
    }

    /// Stops the recording, or calls off one that has not begun.
    pub fn stop(&mut self, reason: Reason, now: Instant) -> Vec<Effect> {
        if let State::Running(running) = &mut self.state {
            if running.stop.is_none() {
                running.stop = Some((reason, now));
                running.handle.interrupt();
            }
            return Vec::new();
        }
        match std::mem::replace(&mut self.state, State::Idle) {
            State::Selecting(job) => {
                vec![Effect::HideSelector, Effect::Abandoned(job.ticket, None)]
            }
            State::Counting(job, _) => {
                vec![Effect::HideCountdown, Effect::Abandoned(job.ticket, None)]
            }
            State::Preparing(job) => vec![Effect::Abandoned(job.ticket, None)],
            State::Idle | State::Running(_) => Vec::new(),
        }
    }

    /// Calls off a recording that has not begun; a running one is left.
    pub fn cancel(&mut self, now: Instant) -> Vec<Effect> {
        if self.running().is_some() {
            return Vec::new();
        }
        self.stop(Reason::User, now)
    }

    /// The output with this connector name is gone.
    pub fn output_gone(&mut self, present: &[String], now: Instant) -> Vec<Effect> {
        let output = match &self.state {
            State::Idle => return Vec::new(),
            State::Selecting(job) | State::Counting(job, _) | State::Preparing(job) => &job.output,
            State::Running(running) => &running.spec.output,
        };
        if present.iter().any(|name| name == output) {
            return Vec::new();
        }
        self.stop(Reason::OutputLost, now)
    }

    /// The recorder of this ticket has ended. `changed`: its output is no longer
    /// as it was at the start.
    pub fn exited(&mut self, ticket: u64, changed: bool, now: Instant) -> Vec<Effect> {
        match std::mem::replace(&mut self.state, State::Idle) {
            State::Running(running) if running.spec.ticket == ticket => {
                let early = now.saturating_duration_since(running.since) < EARLY;
                let spec = running.spec;
                if running.stop.is_none() && !changed && early && spec.encoder.hardware {
                    let mut again = spec.clone();
                    again.encoder = spec.software.clone();
                    let mut effects = vec![Effect::HardwareFailed(Box::new(spec))];
                    effects.extend(self.begin(again, now));
                    return effects;
                }
                let reason = running
                    .stop
                    .map(|(reason, _)| reason)
                    .or(changed.then_some(Reason::OutputChanged));
                vec![Effect::Finished(Box::new(spec), reason)]
            }
            other => {
                self.state = other;
                Vec::new()
            }
        }
    }

    /// `free` is the room left where the file is written, if that is known.
    pub fn tick(&mut self, free: Option<u64>, now: Instant) -> Vec<Effect> {
        match &mut self.state {
            State::Counting(job, until) => {
                if now < *until {
                    return vec![Effect::Countdown(seconds_left(*until, now))];
                }
                let job = job.clone();
                self.state = State::Preparing(job.clone());
                vec![Effect::HideCountdown, Effect::Prepare(job)]
            }
            State::Running(running) => {
                if let Some((_, asked)) = running.stop {
                    if now.saturating_duration_since(asked) >= PATIENCE && !running.killed {
                        running.killed = true;
                        running.handle.kill();
                    }
                    return Vec::new();
                }
                let long = now.saturating_duration_since(running.since);
                let spec = &running.spec;
                if spec.most.is_some_and(|most| long >= most) {
                    self.stop(Reason::MaxLength, now)
                } else if free.is_some_and(|free| free < spec.floor) {
                    self.stop(Reason::DiskFull, now)
                } else {
                    Vec::new()
                }
            }
            _ => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests;
