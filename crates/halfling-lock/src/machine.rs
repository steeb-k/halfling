//! The authentication state machine: which helpers run, what the screen says,
//! and when to unlock. Plain Rust: it is told what happened and what time it is,
//! and answers with what to do. It never sees a password.
//!
//! The one rule that matters: [`Action::Unlock`] comes only from a helper
//! reporting PAM's success for the run that is current, or from an explicit
//! request to unlock (`SIGUSR1`, logind).
//!
//! One helper per factor at most. The three factors know nothing of each other
//! except that the first success ends them all.

use std::time::{Duration, Instant};

use crate::messages::{self, Finger};
use crate::pam;
use crate::proto::FromHelper;
use halfling_lockinfo::marker::Tries;

/// After a lock the face factor waits for this long without input, so that the
/// person who locked the screen is not let straight back in.
pub const SETTLE: Duration = Duration::from_secs(3);
/// Between a failed try and the next.
const PAUSE: Duration = Duration::from_secs(1);
const FACE_PAUSE: Duration = Duration::from_secs(2);
/// After resume, before the daemons are asked again.
const RESUME_PAUSE: Duration = Duration::from_secs(1);
/// How long after a wake the camera may still be found and started.
const WANTED_FOR: Duration = Duration::from_secs(10);
/// A sleep that was announced and has not happened by now, for a person who is
/// at the keyboard. The clock does not run while the machine sleeps.
const SLEEP_OVERDUE: Duration = Duration::from_secs(15);
/// Failures that are not the person's before a factor is left alone.
const FINGER_FAILURES: u32 = 5;
const FACE_FAILURES: u32 = 3;
/// How long a reader that keeps failing is left alone. fprintd ends after 30 s
/// without a client, and a new one is what helps if it has got stuck.
const FINGER_REST: Duration = Duration::from_secs(60);
/// A run this long was working, whatever ended it.
const HEALTHY: Duration = Duration::from_secs(10);
/// Watchdogs. `pam_fprintd` is given 300 s and Gaze takes about 12.
const PASSWORD_PATIENCE: Duration = Duration::from_secs(120);
const FINGER_PATIENCE: Duration = Duration::from_secs(330);
const FACE_PATIENCE: Duration = Duration::from_secs(45);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Factor {
    Password,
    Fingerprint,
    Face,
}

impl Factor {
    pub const ALL: [Self; 3] = [Self::Password, Self::Fingerprint, Self::Face];
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Whether a biometric factor can work.
    Probed(Factor, Probe),
    /// From the helper of this run; `None` once it is gone.
    Helper(Factor, u64, Option<FromHelper>),
    StartFailed(Factor, u64),
    /// A password was entered.
    Submit,
    /// Something was entered that is longer than any password.
    TooLong,
    /// Enter on an empty entry, or the Confirm button.
    Confirm,
    /// A key or the pointer.
    Activity,
    /// The displays are back on.
    DisplayWoke,
    Suspending,
    Resumed,
    Lid {
        closed: bool,
    },
    /// `SIGUSR1` or logind's `Unlock`.
    UnlockRequested,
    /// A deadline from [`Machine::next_deadline`] has come.
    Tick,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Probe {
    Usable,
    /// The daemon runs, and there is no reader.
    NoDevice,
    /// Not set up or not enrolled.
    Off,
    /// The daemon did not answer, as while it restarts.
    Unclear,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Start a helper; its messages carry this run number.
    Start(Factor, u64),
    /// Kill the factor's helper.
    Stop(Factor),
    /// Freeze the factor's helper, to be killed later.
    Hold(Factor),
    /// Give the password helper what was entered.
    SendPassword,
    /// Answer Gaze's confirmation prompt.
    SendConfirmation(&'static str),
    /// Ask whether a factor can work, and report with [`Event::Probed`].
    Probe(Factor),
    ClearEntry,
    Shake(Factor),
    Unlock,
}

/// What an indicator looks like.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Ready,
    Busy,
    Retry,
    Failed,
    /// Not trying any more.
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Indicator {
    pub look: Look,
    pub text: String,
}

fn indicator(look: Look, text: impl Into<String>) -> Indicator {
    Indicator {
        look,
        text: text.into(),
    }
}

/// What the password entry and its status line show.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PasswordView {
    pub checking: bool,
    /// PAM asks for something more: its words, and whether it may be echoed.
    pub prompt: Option<(String, bool)>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct View {
    pub password: PasswordView,
    /// `None`: the factor is not offered.
    pub fingerprint: Option<Indicator>,
    pub face: Option<Indicator>,
    /// A recognized face waits to be confirmed.
    pub confirm: bool,
}

#[derive(Debug)]
enum Password {
    Idle,
    Checking {
        run: u64,
        since: Instant,
        sent: bool,
    },
    Asking {
        run: u64,
        since: Instant,
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Reader {
    /// Until a probe says the reader can be used.
    Waiting,
    Scanning {
        run: u64,
        since: Instant,
        missed: bool,
        timed_out: bool,
    },
    Pausing {
        until: Instant,
    },
    /// Too many fingers that did not match.
    Exhausted,
    /// Too many failures of the reader or its service. Left alone until then.
    Broken {
        until: Instant,
    },
}

#[derive(Debug)]
struct Fingerprint {
    present: Option<bool>,
    /// The daemon has said that there is no reader.
    unplugged: bool,
    state: Reader,
    misses: u32,
    failures: u32,
    /// A helper from before the sleep is still there, frozen.
    held: bool,
    note: Option<Indicator>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Camera {
    /// Waiting for a reason to look.
    Idle,
    Scanning {
        run: u64,
        since: Instant,
        heard: Option<messages::Face>,
        confirmation: Option<&'static str>,
    },
    /// Looks again with the next input after this.
    OnActivity { after: Instant },
    /// Done until the screen wakes again.
    Spent,
    /// Done until after the next suspend.
    Broken,
}

#[derive(Debug)]
struct Face {
    present: Option<bool>,
    state: Camera,
    /// A wake that could not be acted on yet, and until when it counts.
    wanted: Option<Instant>,
    rejects: u32,
    soft_retry_used: bool,
    failures: u32,
    note: Option<Indicator>,
}

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub fingerprint: u32,
    pub face: u32,
}

#[derive(Debug)]
pub struct Machine {
    limits: Limits,
    runs: u64,
    unlocked: bool,
    /// Since when the machine has been going to sleep.
    suspended: Option<Instant>,
    lid_closed: bool,
    /// Whether input or a wake has been seen since the lock.
    woken: bool,
    quiet_until: Instant,
    password: Password,
    message: Option<String>,
    prompt: Option<(String, bool)>,
    finger: Fingerprint,
    face: Face,
}

impl Machine {
    /// A screen that is being locked now, or taken over from a locker that died
    /// after `tries`. The actions ask what can work.
    pub fn new(
        limits: Limits,
        lid_closed: bool,
        tries: Tries,
        now: Instant,
    ) -> (Self, Vec<Action>) {
        let mut machine = Self {
            limits,
            runs: 0,
            unlocked: false,
            suspended: None,
            lid_closed,
            woken: tries.woken,
            quiet_until: now + SETTLE,
            password: Password::Idle,
            message: None,
            prompt: None,
            finger: Fingerprint {
                present: None,
                unplugged: false,
                state: Reader::Waiting,
                misses: tries.fingerprint,
                failures: 0,
                held: false,
                note: None,
            },
            face: Face {
                present: None,
                state: Camera::Idle,
                wanted: None,
                rejects: tries.face,
                soft_retry_used: false,
                failures: 0,
                note: None,
            },
        };
        if tries.fingerprint >= limits.fingerprint {
            machine.finger_exhausted();
        }
        if tries.face >= limits.face {
            machine.face_exhausted();
        } else if tries.woken {
            machine.face.state = Camera::OnActivity { after: now };
        }
        let actions = vec![
            Action::Probe(Factor::Fingerprint),
            Action::Probe(Factor::Face),
        ];
        (machine, actions)
    }

    /// What a locker that has to take over must know.
    pub fn tries(&self) -> Tries {
        Tries {
            fingerprint: self.finger.misses,
            face: self.face.rejects,
            woken: self.woken,
        }
    }

    pub fn handle(&mut self, event: Event, now: Instant) -> Vec<Action> {
        let mut out = Vec::new();
        if self.unlocked {
            return out;
        }
        match event {
            Event::UnlockRequested => self.unlock(&mut out),
            Event::Suspending => self.suspend(now, &mut out),
            Event::Resumed => self.resume(now, &mut out),
            Event::Lid { closed } => self.lid(closed, now, &mut out),
            // The password always works, also when a sleep was announced that
            // never came, or its end was not.
            Event::Submit => self.submit(now, &mut out),
            Event::TooLong => {
                self.message = Some("That is too long for a password".into());
                out.push(Action::ClearEntry);
                out.push(Action::Shake(Factor::Password));
            }
            Event::Helper(Factor::Password, run, message) => {
                self.password_heard(run, message, &mut out)
            }
            Event::StartFailed(Factor::Password, run) => self.password_heard(run, None, &mut out),
            Event::Tick => self.tick(now, &mut out),
            Event::Activity
                if self
                    .suspended
                    .is_some_and(|since| now >= since + SLEEP_OVERDUE) =>
            {
                self.resume(now, &mut out)
            }
            // No reader or camera starts or is heard while going to sleep.
            _ if self.suspended.is_some() => {}
            Event::Probed(Factor::Fingerprint, can) => self.finger_probed(can, now, &mut out),
            Event::Probed(Factor::Face, can) => self.face_probed(can, now, &mut out),
            Event::Probed(Factor::Password, _) => {}
            Event::Helper(Factor::Fingerprint, run, message) => {
                self.finger_heard(run, message, now, &mut out)
            }
            Event::Helper(Factor::Face, run, message) => {
                self.face_heard(run, message, now, &mut out)
            }
            Event::StartFailed(Factor::Fingerprint, run) => {
                self.finger_heard(run, None, now, &mut out)
            }
            Event::StartFailed(Factor::Face, run) => self.face_heard(run, None, now, &mut out),
            Event::Confirm => self.confirm(&mut out),
            Event::Activity => self.activity(now, &mut out),
            Event::DisplayWoke => {
                self.woken = true;
                self.wake(now, &mut out);
            }
        }
        out
    }

    /// When [`Event::Tick`] is next wanted.
    pub fn next_deadline(&self) -> Option<Instant> {
        if self.unlocked {
            return None;
        }
        let password = match self.password {
            Password::Idle => None,
            Password::Checking { since, .. } | Password::Asking { since, .. } => {
                Some(since + PASSWORD_PATIENCE)
            }
        };
        let finger = match self.finger.state {
            Reader::Scanning { since, .. } => Some(since + FINGER_PATIENCE),
            Reader::Pausing { until } | Reader::Broken { until } => Some(until),
            _ => None,
        };
        let face = match self.face.state {
            Camera::Scanning { since, .. } => Some(since + FACE_PATIENCE),
            _ => None,
        };
        [password, finger, face].into_iter().flatten().min()
    }

    pub fn view(&self) -> View {
        let finger = (self.finger.present == Some(true)).then(|| {
            self.finger
                .note
                .clone()
                .unwrap_or_else(|| indicator(Look::Ready, "Touch the fingerprint reader"))
        });
        let face = (self.face.present == Some(true)).then(|| {
            self.face
                .note
                .clone()
                .unwrap_or_else(|| indicator(Look::Ready, "Face unlock"))
        });
        View {
            password: PasswordView {
                checking: matches!(self.password, Password::Checking { .. }),
                prompt: self.prompt.clone(),
                message: self.message.clone(),
            },
            fingerprint: finger,
            face,
            confirm: matches!(
                self.face.state,
                Camera::Scanning {
                    confirmation: Some(_),
                    ..
                }
            ),
        }
    }

    /// Whether to ask for the reader every now and then. Asking keeps fprintd
    /// running, and tells nothing while a scan is under way.
    pub fn looks_for_reader(&self) -> bool {
        self.suspended.is_none()
            && !matches!(
                self.finger.state,
                Reader::Scanning { .. } | Reader::Broken { .. }
            )
    }

    fn next_run(&mut self) -> u64 {
        self.runs += 1;
        self.runs
    }

    fn running(&self, factor: Factor) -> bool {
        match factor {
            Factor::Password => !matches!(self.password, Password::Idle),
            Factor::Fingerprint => matches!(self.finger.state, Reader::Scanning { .. }),
            Factor::Face => matches!(self.face.state, Camera::Scanning { .. }),
        }
    }

    fn stop_all(&mut self, out: &mut Vec<Action>) {
        out.extend(
            Factor::ALL
                .into_iter()
                .filter(|&factor| self.running(factor))
                .map(Action::Stop),
        );
        self.password = Password::Idle;
        self.prompt = None;
        if self.running(Factor::Fingerprint) {
            self.finger.state = Reader::Waiting;
        }
        if self.running(Factor::Face) {
            self.face.state = Camera::Idle;
        }
    }

    fn unlock(&mut self, out: &mut Vec<Action>) {
        self.stop_all(out);
        self.drop_held(out);
        self.unlocked = true;
        out.push(Action::ClearEntry);
        out.push(Action::Unlock);
    }

    fn drop_held(&mut self, out: &mut Vec<Action>) {
        if std::mem::take(&mut self.finger.held) {
            out.push(Action::Stop(Factor::Fingerprint));
        }
    }

    fn suspend(&mut self, now: Instant, out: &mut Vec<Action>) {
        // fprintd cannot close a reader that is suspended: if its client goes
        // away or lets go now, the reader stays open and nobody can claim it
        // again. So the helper is kept from doing either until the resume.
        if self.running(Factor::Fingerprint) {
            out.push(Action::Hold(Factor::Fingerprint));
            self.finger.held = true;
            self.finger.state = Reader::Waiting;
        }
        self.stop_all(out);
        self.suspended = Some(now);
        // No pause may end, and ask for the reader, in the meantime.
        if matches!(
            self.finger.state,
            Reader::Pausing { .. } | Reader::Broken { .. }
        ) {
            self.finger.state = Reader::Waiting;
        }
        self.face.wanted = None;
        self.message = None;
        out.push(Action::ClearEntry);
    }

    fn resume(&mut self, now: Instant, out: &mut Vec<Action>) {
        // No reader or camera from before a sleep is trusted, whether or not
        // it was announced. A password may have been entered since waking.
        for factor in [Factor::Fingerprint, Factor::Face] {
            if self.running(factor) {
                out.push(Action::Stop(factor));
            }
        }
        self.drop_held(out);
        self.suspended = None;
        self.finger.misses = 0;
        self.finger.failures = 0;
        self.finger.note = None;
        // The pause ends in a probe.
        self.finger.state = Reader::Pausing {
            until: now + RESUME_PAUSE,
        };
        self.woken = true;
        // The camera may be gone or not yet back: it is asked for again, by the
        // same pause.
        self.face.present = None;
        self.face.failures = 0;
        self.face.rejects = 0;
        self.face.soft_retry_used = false;
        self.face.note = None;
        self.face.state = Camera::Idle;
        self.face.wanted = Some(now + RESUME_PAUSE + WANTED_FOR);
    }

    // The password.

    fn submit(&mut self, now: Instant, out: &mut Vec<Action>) {
        match self.password {
            Password::Idle => {
                let run = self.next_run();
                self.password = Password::Checking {
                    run,
                    since: now,
                    sent: false,
                };
                self.message = None;
                out.push(Action::Start(Factor::Password, run));
            }
            Password::Asking { run, .. } => {
                self.password = Password::Checking {
                    run,
                    since: now,
                    sent: true,
                };
                self.prompt = None;
                out.push(Action::SendPassword);
            }
            Password::Checking { .. } => {}
        }
    }

    fn password_heard(&mut self, run: u64, message: Option<FromHelper>, out: &mut Vec<Action>) {
        let (current, since, sent) = match self.password {
            Password::Checking { run, since, sent } => (run, since, sent),
            Password::Asking { run, since } => (run, since, true),
            Password::Idle => return,
        };
        if run != current {
            return;
        }
        match message {
            Some(FromHelper::Prompt { visible, text }) => {
                if sent {
                    // A second question, as with a one-time code.
                    self.password = Password::Asking { run, since };
                    self.prompt = Some((text.trim().to_owned(), visible));
                    out.push(Action::ClearEntry);
                } else {
                    self.password = Password::Checking {
                        run,
                        since,
                        sent: true,
                    };
                    out.push(Action::SendPassword);
                }
            }
            // Lockouts and expiry are told this way.
            Some(FromHelper::Info(text) | FromHelper::Error(text)) => {
                let said = match self.message.take() {
                    Some(before) => format!("{before}\n{}", text.trim()),
                    None => text.trim().to_owned(),
                };
                self.message = Some(said);
            }
            Some(FromHelper::Result(pam::SUCCESS)) => self.unlock(out),
            Some(FromHelper::Result(_)) => {
                self.password = Password::Idle;
                self.prompt = None;
                self.message
                    .get_or_insert_with(|| "Sorry, that didn’t work. Please try again.".into());
                out.push(Action::ClearEntry);
                out.push(Action::Shake(Factor::Password));
            }
            None => {
                self.password = Password::Idle;
                self.prompt = None;
                self.message = Some("The password could not be checked".into());
                out.push(Action::ClearEntry);
                out.push(Action::Shake(Factor::Password));
            }
        }
    }

    // The fingerprint reader.

    fn finger_start(&mut self, now: Instant, out: &mut Vec<Action>) {
        let run = self.next_run();
        self.finger.state = Reader::Scanning {
            run,
            since: now,
            missed: false,
            timed_out: false,
        };
        out.push(Action::Start(Factor::Fingerprint, run));
    }

    fn finger_probed(&mut self, found: Probe, now: Instant, out: &mut Vec<Action>) {
        // A scan that has lost its daemon says so itself.
        if found == Probe::Unclear && self.running(Factor::Fingerprint) {
            return;
        }
        self.finger.present = Some(found == Probe::Usable);
        if found != Probe::Usable {
            self.finger.unplugged |= found == Probe::NoDevice;
            if self.running(Factor::Fingerprint) {
                out.push(Action::Stop(Factor::Fingerprint));
                self.finger.state = Reader::Waiting;
                self.finger.note = None;
            }
            return;
        }
        // A reader that was plugged in starts over. Only the daemon's word that
        // there was none counts: one that restarts or does not answer must not
        // give anybody more attempts.
        if std::mem::take(&mut self.finger.unplugged) {
            self.finger.misses = 0;
            if matches!(self.finger.state, Reader::Exhausted | Reader::Broken { .. }) {
                self.finger.failures = 0;
                self.finger.note = None;
                self.finger.state = Reader::Waiting;
            }
        }
        if self.finger.state == Reader::Waiting {
            self.finger_start(now, out);
        }
    }

    fn finger_exhausted(&mut self) {
        self.finger.state = Reader::Exhausted;
        self.finger.note = Some(indicator(Look::Stopped, "Use your password"));
    }

    /// One finger that did not match. True if that was the last one.
    fn finger_miss(&mut self, out: &mut Vec<Action>) -> bool {
        self.finger.misses += 1;
        self.finger.failures = 0;
        out.push(Action::Shake(Factor::Fingerprint));
        if self.finger.misses >= self.limits.fingerprint {
            out.push(Action::Stop(Factor::Fingerprint));
            self.finger_exhausted();
            true
        } else {
            self.finger.note = Some(indicator(Look::Failed, "Fingerprint not recognized"));
            false
        }
    }

    fn finger_failure(&mut self, ran: Duration, now: Instant) {
        if ran >= HEALTHY {
            self.finger.failures = 0;
        }
        self.finger.failures += 1;
        if self.finger.failures >= FINGER_FAILURES {
            self.finger.state = Reader::Broken {
                until: now + FINGER_REST,
            };
            self.finger.note = Some(indicator(Look::Stopped, "Fingerprint unavailable"));
        } else {
            self.finger.state = Reader::Pausing {
                until: now + Duration::from_secs(1 << (self.finger.failures - 1)),
            };
            self.finger.note = Some(indicator(Look::Busy, "Waiting for the fingerprint reader"));
        }
    }

    fn finger_heard(
        &mut self,
        run: u64,
        message: Option<FromHelper>,
        now: Instant,
        out: &mut Vec<Action>,
    ) {
        let Reader::Scanning {
            run: current,
            since,
            mut missed,
            mut timed_out,
        } = self.finger.state
        else {
            return;
        };
        if run != current {
            return;
        }
        let ran = now.saturating_duration_since(since);
        match message {
            Some(FromHelper::Info(text) | FromHelper::Error(text)) => {
                match messages::finger(&text) {
                    Finger::Ready => {
                        // After a miss the reader is ready again at once;
                        // leave the verdict up until the next run.
                        self.finger.note = Some(indicator(Look::Ready, text));
                    }
                    Finger::Retry => self.finger.note = Some(indicator(Look::Retry, text)),
                    Finger::NoMatch => {
                        missed = true;
                        if self.finger_miss(out) {
                            return;
                        }
                    }
                    Finger::TimedOut => timed_out = true,
                    Finger::Other => self.finger.note = Some(indicator(Look::Busy, text)),
                }
                self.finger.state = Reader::Scanning {
                    run,
                    since,
                    missed,
                    timed_out,
                };
            }
            // `pam_fprintd` asks nothing. A module that does is not it.
            Some(FromHelper::Prompt { .. }) => {
                out.push(Action::Stop(Factor::Fingerprint));
                self.finger_failure(ran, now);
            }
            Some(FromHelper::Result(pam::SUCCESS)) => self.unlock(out),
            Some(FromHelper::Result(code)) => {
                if missed {
                    self.finger.state = Reader::Pausing { until: now + PAUSE };
                } else if code == pam::MAXTRIES {
                    // Out of tries, without the message that says why.
                    if !self.finger_miss(&mut Vec::new()) {
                        self.finger.state = Reader::Pausing { until: now + PAUSE };
                    }
                    out.push(Action::Shake(Factor::Fingerprint));
                } else if timed_out {
                    self.finger.failures = 0;
                    self.finger.state = Reader::Pausing { until: now + PAUSE };
                } else {
                    self.finger_failure(ran, now);
                }
            }
            None => self.finger_failure(ran, now),
        }
    }

    // The camera.

    fn face_start(&mut self, now: Instant, out: &mut Vec<Action>) -> bool {
        if self.face.present != Some(true) || self.lid_closed {
            return false;
        }
        let run = self.next_run();
        self.face.state = Camera::Scanning {
            run,
            since: now,
            heard: None,
            confirmation: None,
        };
        self.face.wanted = None;
        self.face.note = Some(indicator(Look::Busy, "Looking for your face"));
        out.push(Action::Start(Factor::Face, run));
        true
    }

    fn face_probed(&mut self, found: Probe, now: Instant, out: &mut Vec<Action>) {
        // A scan that has lost its daemon says so itself.
        if found == Probe::Unclear && self.running(Factor::Face) {
            return;
        }
        let can = found == Probe::Usable;
        self.face.present = Some(can);
        if !can {
            if self.running(Factor::Face) {
                out.push(Action::Stop(Factor::Face));
                self.face.state = Camera::Idle;
            }
            self.face.note = None;
        } else if self.face.state == Camera::Idle
            && self.face.wanted.is_some_and(|until| now <= until)
        {
            self.face_start(now, out);
        }
    }

    /// The screen woke: a new round of attempts.
    fn wake(&mut self, now: Instant, out: &mut Vec<Action>) {
        self.face.rejects = 0;
        self.face.soft_retry_used = false;
        if matches!(self.face.state, Camera::Scanning { .. } | Camera::Broken) {
            return;
        }
        self.face.state = Camera::Idle;
        self.face.note = None;
        if self.lid_closed {
            self.face.state = Camera::OnActivity { after: now };
        } else if !self.face_start(now, out) {
            self.face.wanted = Some(now + WANTED_FOR);
            out.push(Action::Probe(Factor::Face));
        }
    }

    fn activity(&mut self, now: Instant, out: &mut Vec<Action>) {
        if !self.woken {
            if now < self.quiet_until {
                self.quiet_until = now + SETTLE;
            } else {
                self.woken = true;
                self.wake(now, out);
            }
        } else {
            match self.face.state {
                Camera::OnActivity { after } if now >= after => {
                    self.face_start(now, out);
                }
                // A wake that the lid or the daemon kept from being acted on.
                Camera::Idle if self.face.wanted.is_some() => {
                    self.face_start(now, out);
                }
                _ => {}
            }
        }
    }

    fn lid(&mut self, closed: bool, now: Instant, out: &mut Vec<Action>) {
        self.lid_closed = closed;
        if closed && self.running(Factor::Face) {
            out.push(Action::Stop(Factor::Face));
            self.face.state = Camera::OnActivity { after: now };
            self.face.note = None;
        }
        // Opening the lid is what woke the machine, and is heard of late.
        if !closed
            && self.face.state == Camera::Idle
            && self.face.wanted.is_some_and(|until| now <= until)
        {
            self.face_start(now, out);
        }
    }

    fn confirm(&mut self, out: &mut Vec<Action>) {
        if let Camera::Scanning { confirmation, .. } = &mut self.face.state
            && let Some(answer) = confirmation.take()
        {
            out.push(Action::SendConfirmation(answer));
        }
    }

    fn face_exhausted(&mut self) {
        self.face.state = Camera::Spent;
        self.face.note = Some(indicator(Look::Stopped, "Use your password"));
    }

    fn face_failure(&mut self, now: Instant) {
        self.face.failures += 1;
        if self.face.failures >= FACE_FAILURES {
            self.face.state = Camera::Broken;
        } else {
            self.face.state = Camera::OnActivity {
                after: now + FACE_PAUSE,
            };
        }
        self.face.note = Some(indicator(Look::Stopped, "Face unlock unavailable"));
    }

    fn face_heard(
        &mut self,
        run: u64,
        message: Option<FromHelper>,
        now: Instant,
        out: &mut Vec<Action>,
    ) {
        let Camera::Scanning {
            run: current,
            since,
            mut heard,
            mut confirmation,
        } = self.face.state
        else {
            return;
        };
        if run != current {
            return;
        }
        use messages::Face as Said;
        match message {
            Some(FromHelper::Info(text) | FromHelper::Error(text)) => {
                let said = messages::face(&text);
                heard = Some(said);
                self.face.note = Some(match said {
                    Said::Looking => indicator(Look::Busy, "Looking for your face"),
                    Said::Verified => indicator(Look::Ready, "Face recognized"),
                    Said::NotRecognized => indicator(Look::Failed, "Face not recognized"),
                    Said::TooDark => indicator(Look::Retry, "Too dark for face unlock"),
                    Said::NotDetected => indicator(Look::Retry, "No face detected"),
                    Said::TimedOut => indicator(Look::Retry, "Face unlock timed out"),
                    Said::Unavailable => indicator(Look::Stopped, "Face unlock unavailable"),
                    Said::Other => indicator(Look::Busy, text),
                });
                self.face.state = Camera::Scanning {
                    run,
                    since,
                    heard,
                    confirmation,
                };
            }
            Some(FromHelper::Prompt { text, .. }) => {
                confirmation = messages::confirmation(&text);
                // An unknown question is shown and left unanswered; the
                // watchdog ends it.
                self.face.note = Some(match confirmation {
                    Some(_) => indicator(Look::Ready, "Face recognized. Press Enter to confirm"),
                    None => indicator(Look::Busy, text),
                });
                self.face.state = Camera::Scanning {
                    run,
                    since,
                    heard,
                    confirmation,
                };
            }
            Some(FromHelper::Result(pam::SUCCESS)) => self.unlock(out),
            // Gaze decided: not this face.
            Some(FromHelper::Result(pam::AUTH_ERR)) => {
                self.face.failures = 0;
                self.face.rejects += 1;
                out.push(Action::Shake(Factor::Face));
                if self.face.rejects >= self.limits.face {
                    self.face_exhausted();
                } else {
                    self.face.state = Camera::OnActivity {
                        after: now + FACE_PAUSE,
                    };
                    self.face.note = Some(indicator(Look::Failed, "Face not recognized"));
                }
            }
            // Gaze could not decide.
            Some(FromHelper::Result(pam::AUTHINFO_UNAVAIL)) => {
                self.face.failures = 0;
                let retry = matches!(heard, Some(Said::TooDark | Said::NotDetected))
                    && !self.face.soft_retry_used;
                if retry {
                    self.face.soft_retry_used = true;
                    self.face.state = Camera::OnActivity {
                        after: now + FACE_PAUSE,
                    };
                } else {
                    self.face.state = Camera::Spent;
                }
                if matches!(heard, None | Some(Said::Looking | Said::Other)) {
                    self.face.note = Some(indicator(Look::Stopped, "Face unlock unavailable"));
                }
            }
            // The module did not apply: not enrolled, or out of scope.
            Some(FromHelper::Result(pam::PERM_DENIED)) => {
                self.face.state = Camera::Spent;
                self.face.note = Some(indicator(Look::Stopped, "Face unlock unavailable"));
            }
            Some(FromHelper::Result(_)) | None => self.face_failure(now),
        }
    }

    fn tick(&mut self, now: Instant, out: &mut Vec<Action>) {
        if let Password::Checking { since, .. } | Password::Asking { since, .. } = self.password
            && now >= since + PASSWORD_PATIENCE
        {
            self.password = Password::Idle;
            self.prompt = None;
            self.message = Some("Checking the password took too long".into());
            out.push(Action::Stop(Factor::Password));
            out.push(Action::ClearEntry);
        }
        match self.finger.state {
            Reader::Scanning { since, .. } if now >= since + FINGER_PATIENCE => {
                out.push(Action::Stop(Factor::Fingerprint));
                self.finger_failure(now - since, now);
            }
            Reader::Broken { until } if now >= until => {
                // One more try, and back to rest if that fails too.
                self.finger.failures = FINGER_FAILURES - 1;
                self.finger.state = Reader::Waiting;
                out.push(Action::Probe(Factor::Fingerprint));
            }
            Reader::Pausing { until } if now >= until => {
                self.finger.state = Reader::Waiting;
                out.push(Action::Probe(Factor::Fingerprint));
                if self.face.present.is_none() {
                    out.push(Action::Probe(Factor::Face));
                }
            }
            _ => {}
        }
        if let Camera::Scanning { since, .. } = self.face.state
            && now >= since + FACE_PATIENCE
        {
            out.push(Action::Stop(Factor::Face));
            self.face.state = Camera::Spent;
            self.face.note = Some(indicator(Look::Stopped, "Face unlock timed out"));
        }
    }
}

#[cfg(test)]
mod tests;
