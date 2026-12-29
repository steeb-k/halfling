//! The login screen's state machine: what to ask greetd for, and what the
//! screen says. Plain Rust: it is told what happened and what time it is, and
//! answers with what to do. It never sees a password.
//!
//! greetd takes one request at a time and can sit on it for as long as a PAM
//! module blocks; it cannot even cancel meanwhile. So there is never more than
//! one request out, and whatever the person does while one is out is acted on
//! when its reply comes. What would block is the biometric modules, and those
//! are ended through [`Action::PasswordOnly`], not through greetd.
//!
//! [`Action::Start`] comes only after greetd reported success for the user now
//! shown.

use std::time::{Duration, Instant};

use halfling_auth::greeter::{Factor, Line};
use halfling_auth::indicator::{self, Indicator, Look};
use halfling_auth::messages::{self, Face, Finger};

use crate::ipc::{Kind, Reply};
use crate::workers::Workers;

/// After a wrong password, fingerprint and face are not tried again for that
/// user for this long.
pub const NO_RESCAN: Duration = Duration::from_secs(60);
/// The waits between tries to reach greetd.
const BACKOFF: [u64; 6] = [1, 2, 4, 8, 16, 30];
/// Longest greetd may take over a request before that is said on screen.
const SILENT: Duration = Duration::from_secs(90);
/// How long greetd's worker must have been gone, with a request out, before
/// greetd is taken to be hung. A worker that ends on purpose has answered first,
/// and greetd passes that on at once.
pub const GONE: Duration = Duration::from_secs(5);
/// The same where its worker cannot be looked for; one that is seen to live is
/// waited for however long it takes. The longest the helper's modules can be
/// silent is 75 s: 30 for the face and 45 for the finger.
pub const GIVE_UP: Duration = Duration::from_secs(150);
/// How long a restart of greetd, which ends this login screen, may take.
const RECOVERY: Duration = Duration::from_secs(30);
/// Messages kept on screen, and the longest one.
const LINES: usize = 3;
const LINE: usize = 300;

pub const WRONG: &str = "Sorry, that didn’t work. Please try again.";
pub const UNREACHABLE: &str = "Cannot reach the login service. Trying again…";
pub const NOT_ANSWERING: &str = "The login service is not answering. Restart the computer.";
pub const RECOVERING: &str = "The login service stopped answering. Restarting it…";
/// greetd never runs PAM's password change, so an expired password cannot be
/// changed at any greeter.
pub const CHANGE_ELSEWHERE: &str = "Your password has expired, and it cannot be changed here. \
     Press Ctrl+Alt+F2 and log in there to change it, then come back with Ctrl+Alt+F1.";
pub const PRESS_ENTER: &str = "Press Enter to log in";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// A user was picked: at the start, from the list, or by typing a name.
    Show(String),
    /// Back to picking a user.
    Leave,
    Connected,
    /// The connection to greetd is gone, or could not be made.
    Lost,
    Reply(Reply),
    /// Something was entered.
    Submit,
    /// Enter on an empty entry, or the button that stands for it.
    Enter,
    Escape {
        /// Whether the entry was empty.
        empty: bool,
    },
    /// The entry became empty or stopped being so.
    Entry {
        empty: bool,
    },
    /// Somebody is there: a key, a click or the pointer moving.
    Activity,
    /// What has become of greetd's worker, while [`Machine::awaiting`].
    Workers(Workers),
    /// A deadline from [`Machine::next_deadline`] has come.
    Tick,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Connect,
    /// greetd's `create_session`.
    Create(String),
    /// greetd's `cancel_session`.
    Cancel,
    /// Answer greetd with what was last entered, and forget it.
    SendEntered,
    /// Answer greetd with nothing: to acknowledge a message.
    Acknowledge,
    /// Answer an extra question with the empty string.
    SendEmpty,
    /// greetd's `start_session`, with the chosen session.
    Start,
    /// Keep biometrics out, or let them in.
    PasswordOnly(bool),
    /// Keep the camera from looking until somebody is there, or let it.
    FaceWaits(bool),
    /// Ask for greetd to be restarted: it is hung.
    Recover,
    /// Say yes to Gaze's request to confirm a recognized face.
    Confirm,
    /// Forget what was entered.
    Forget,
    ClearEntry,
    Shake(Option<Factor>),
    /// Note the user and session for next time.
    Remember(String),
    /// Leave, so that greetd starts the session.
    Quit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sent {
    Cancel,
    Create,
    /// `entered`: the person's answer, not an acknowledgement.
    Answer {
        entered: bool,
    },
    Start,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Link {
    Down { until: Instant },
    Connecting,
    Up,
}

/// What greetd has been asking and telling in the session being configured.
#[derive(Debug, Default)]
struct Attempt {
    /// A question waiting for the person.
    asked: Option<(Kind, String)>,
    /// A message waiting to be acknowledged.
    acknowledge: bool,
    /// The person has answered a question.
    answered: bool,
    /// A biometric factor says it succeeded.
    recognized: bool,
    /// Gaze waits to be told to go on.
    confirm: bool,
    /// greetd says the user is who they say.
    authenticated: bool,
    /// And the session may be started.
    go: bool,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct View {
    /// The user being logged in; `None` while one is picked.
    pub user: Option<String>,
    /// An answer is on its way to being checked.
    pub checking: bool,
    /// The session is being started.
    pub starting: bool,
    /// PAM asks for something: its words, and whether it may be echoed.
    pub prompt: Option<(String, bool)>,
    /// Something went wrong.
    pub error: Option<String>,
    /// What PAM has to tell.
    pub info: Vec<String>,
    /// `None`: the factor says nothing.
    pub fingerprint: Option<Indicator>,
    pub face: Option<Indicator>,
    /// A button that stands for Enter is wanted: to confirm a face, or to go
    /// on into the session.
    pub confirm: bool,
}

#[derive(Debug)]
pub struct Machine {
    link: Link,
    /// Connections that have failed in a row.
    failures: usize,
    /// The request greetd has not answered, and since when.
    out: Option<(Sent, Instant)>,
    /// greetd may hold a session being configured.
    session: bool,
    user: Option<String>,
    /// A new session is wanted: the old one is cancelled first.
    restart: bool,
    /// Not before then, after greetd refused for a reason of its own.
    wait: Option<Instant>,
    /// Refusals in a row.
    refusals: usize,
    /// The session failed and is only to be cancelled.
    stale: bool,
    /// Something was entered before there was a question for it.
    queued: bool,
    /// What the last `PasswordOnly` said.
    password_only: bool,
    /// Whose biometrics are resting, and until when.
    resting: Option<(String, Instant)>,
    attempt: Attempt,
    /// There has been input.
    active: bool,
    /// The camera did not look, for want of any.
    face_waits: bool,
    entry_empty: bool,
    started: bool,
    silent: bool,
    /// Since when greetd's worker has not been there, with a request out.
    gone: Option<Instant>,
    /// That worker was there at the last look.
    working: bool,
    /// When a restart of greetd was asked for.
    recovering: Option<Instant>,
    /// What was entered has already had its second session.
    retried: bool,
    error: Option<String>,
    info: Vec<String>,
    finger: Option<Indicator>,
    face: Option<Indicator>,
}

fn short(text: &str) -> String {
    let text = text.trim();
    match text.char_indices().nth(LINE) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

impl Machine {
    pub fn new() -> (Self, Vec<Action>) {
        let machine = Self {
            link: Link::Connecting,
            failures: 0,
            out: None,
            session: false,
            user: None,
            restart: false,
            wait: None,
            refusals: 0,
            stale: false,
            queued: false,
            password_only: false,
            resting: None,
            attempt: Attempt::default(),
            active: false,
            face_waits: false,
            entry_empty: true,
            started: false,
            silent: false,
            gone: None,
            working: false,
            recovering: None,
            retried: false,
            error: None,
            info: Vec::new(),
            finger: None,
            face: None,
        };
        (machine, vec![Action::Connect])
    }

    pub fn handle(&mut self, event: Event, now: Instant) -> Vec<Action> {
        let mut out = Vec::new();
        // Nothing is left to do but to leave.
        if self.started {
            if event == Event::Submit {
                out.push(Action::Forget);
            }
            return out;
        }
        match event {
            Event::Show(user) => self.show(user, &mut out),
            Event::Leave => self.leave(&mut out),
            Event::Connected => self.connected(&mut out),
            Event::Lost => self.lost(now, &mut out),
            Event::Reply(reply) => self.reply(reply, now, &mut out),
            Event::Submit => self.submit(now, &mut out),
            Event::Enter => self.enter(now, &mut out),
            Event::Escape { empty } => self.escape(empty, &mut out),
            Event::Entry { empty } => self.entry_empty = empty,
            Event::Activity => self.activity(&mut out),
            Event::Workers(workers) => {
                self.working = workers == Workers::Configuring;
                if workers == Workers::Gone && self.awaiting() {
                    self.gone.get_or_insert(now);
                } else {
                    self.gone = None;
                }
                self.tick(now, &mut out);
            }
            Event::Tick => self.tick(now, &mut out),
        }
        self.advance(now, &mut out);
        out
    }

    /// Sends the next request, if there is one to send and none is out.
    fn advance(&mut self, now: Instant, out: &mut Vec<Action>) {
        if self.started || self.link != Link::Up || self.out.is_some() {
            return;
        }
        if self.restart || self.stale {
            // An old session that is still telling is heard out, to its next
            // question. greetd's cancel does not stop a PAM stack that is
            // between two questions, and one left running would go on to the
            // next factor and hold the reader.
            if self.attempt.acknowledge {
                self.attempt.acknowledge = false;
                self.send(
                    Sent::Answer { entered: false },
                    Action::Acknowledge,
                    now,
                    out,
                );
                return;
            }
            if self.session {
                self.session = false;
                self.send(Sent::Cancel, Action::Cancel, now, out);
                return;
            }
            self.stale = false;
            if !self.restart || self.wait.is_some_and(|until| now < until) {
                return;
            }
            self.wait = None;
            self.restart = false;
            self.attempt = Attempt::default();
            self.finger = None;
            self.face = None;
            self.info.clear();
            let Some(user) = self.user.clone() else {
                return;
            };
            let resting = self
                .resting
                .as_ref()
                .is_some_and(|(who, until)| *who == user && now < *until);
            // Somebody who has already typed is not made to wait for a scan.
            self.password_only(resting || self.queued, out);
            self.session = true;
            self.send(Sent::Create, Action::Create(user), now, out);
        } else if self.attempt.acknowledge {
            self.attempt.acknowledge = false;
            self.send(
                Sent::Answer { entered: false },
                Action::Acknowledge,
                now,
                out,
            );
        } else if self.attempt.authenticated {
            if self.attempt.go {
                self.send(Sent::Start, Action::Start, now, out);
            }
        } else if self.queued && matches!(self.attempt.asked, Some((Kind::Secret, _))) {
            self.send_entered(now, out);
        }
    }

    /// Whether a request is out that a hung greetd would never answer. Not the
    /// start of a session: nothing is restarted once one is being started.
    pub fn awaiting(&self) -> bool {
        !self.started
            && self.link == Link::Up
            && matches!(
                self.out,
                Some((Sent::Cancel | Sent::Create | Sent::Answer { .. }, _))
            )
    }

    fn send(&mut self, sent: Sent, action: Action, now: Instant, out: &mut Vec<Action>) {
        self.gone = None;
        self.working = false;
        self.out = Some((sent, now));
        out.push(action);
    }

    fn send_entered(&mut self, now: Instant, out: &mut Vec<Action>) {
        self.queued = false;
        self.attempt.asked = None;
        self.attempt.answered = true;
        self.send(
            Sent::Answer { entered: true },
            Action::SendEntered,
            now,
            out,
        );
    }

    fn password_only(&mut self, on: bool, out: &mut Vec<Action>) {
        self.password_only = on;
        out.push(Action::PasswordOnly(on));
    }

    fn forget(&mut self, out: &mut Vec<Action>) {
        self.queued = false;
        out.push(Action::Forget);
    }

    /// A scan that is running is ended, so that the request out is answered.
    fn end_scan(&mut self, out: &mut Vec<Action>) {
        if self.out.is_some() {
            self.password_only(true, out);
        }
    }

    fn show(&mut self, user: String, out: &mut Vec<Action>) {
        if self.user.as_ref() == Some(&user) && (self.session || self.restart) {
            return;
        }
        if self.user.as_ref() != Some(&user) {
            self.resting = None;
        }
        self.user = Some(user);
        self.retried = false;
        self.restart = true;
        self.wait = None;
        self.error = None;
        self.forget(out);
        out.push(Action::ClearEntry);
        self.end_scan(out);
        self.clear_attempt();
    }

    fn leave(&mut self, out: &mut Vec<Action>) {
        if self.user.take().is_none() {
            return;
        }
        self.resting = None;
        self.restart = false;
        self.stale = true;
        self.error = None;
        self.forget(out);
        out.push(Action::ClearEntry);
        self.end_scan(out);
        self.clear_attempt();
    }

    fn activity(&mut self, out: &mut Vec<Action>) {
        if !self.active {
            self.active = true;
            out.push(Action::FaceWaits(false));
        }
        self.let_face_look(out);
    }

    /// Starts over with the camera, if it has been waiting for somebody to be
    /// there and nothing has been decided meanwhile.
    fn let_face_look(&mut self, out: &mut Vec<Action>) {
        if !self.active || !std::mem::take(&mut self.face_waits) {
            return;
        }
        let begun = self.queued
            || self.attempt.answered
            || self.attempt.recognized
            || self.attempt.authenticated;
        if !begun && !self.restart && !self.stale {
            self.restart = true;
            self.end_scan(out);
        }
    }

    /// What the session so far showed is no longer true.
    fn clear_attempt(&mut self) {
        self.attempt = Attempt::default();
        self.info.clear();
        self.finger = None;
        self.face = None;
    }

    fn connected(&mut self, out: &mut Vec<Action>) {
        self.link = Link::Up;
        self.out = None;
        // An earlier connection, or an earlier login screen, may have left a
        // session behind, scanning.
        self.session = true;
        self.stale = true;
        self.restart = self.user.is_some();
        self.password_only(true, out);
        self.clear_attempt();
        if self.error.as_deref() == Some(UNREACHABLE) {
            self.error = None;
        }
    }

    fn lost(&mut self, now: Instant, out: &mut Vec<Action>) {
        let wait = BACKOFF[self.failures.min(BACKOFF.len() - 1)];
        self.failures += 1;
        self.link = Link::Down {
            until: now + Duration::from_secs(wait),
        };
        self.out = None;
        self.session = false;
        self.silent = false;
        self.gone = None;
        self.recovering = None;
        self.clear_attempt();
        self.forget(out);
        out.push(Action::ClearEntry);
        self.error = Some(UNREACHABLE.into());
    }

    fn reply(&mut self, reply: Reply, now: Instant, out: &mut Vec<Action>) {
        let Some((sent, _)) = self.out.take() else {
            log::warn!("greetd said something nobody asked for");
            return;
        };
        self.failures = 0;
        self.gone = None;
        if self.silent || self.recovering.is_some() {
            self.silent = false;
            self.recovering = None;
            self.error = None;
        }
        // The person has turned to something else: whatever this says, the
        // session is to be cancelled.
        let unwanted = self.restart || self.stale;
        match sent {
            // It says an error where there was nothing left to cancel.
            Sent::Cancel => self.session = false,
            Sent::Create | Sent::Answer { .. } => match reply {
                Reply::Message {
                    kind: Kind::Info | Kind::Error,
                    ..
                } if unwanted => {
                    self.attempt.acknowledge = true;
                    // Whatever it would still scan, it is not to.
                    self.password_only(true, out);
                }
                _ if unwanted => {}
                Reply::Success => self.authenticated(out),
                Reply::Message { kind, text } => self.message(kind, &text, out),
                Reply::Error {
                    auth: true,
                    description,
                } => {
                    if description.contains("NEW_AUTHTOK_REQD") {
                        self.info = vec![CHANGE_ELSEWHERE.into()];
                    }
                    self.refused(now, out);
                }
                Reply::Error {
                    auth: false,
                    description,
                } => self.broke(&description, now, out),
            },
            Sent::Start => match reply {
                Reply::Success => {
                    self.started = true;
                    self.password_only(false, out);
                    out.push(Action::FaceWaits(true));
                    if let Some(user) = &self.user {
                        out.push(Action::Remember(user.clone()));
                    }
                    out.push(Action::Quit);
                }
                Reply::Error { description, .. } => {
                    self.failed_to_start(&description, now);
                }
                Reply::Message { text, .. } => self.failed_to_start(&text, now),
            },
        }
    }

    fn failed_to_start(&mut self, why: &str, now: Instant) {
        self.clear_attempt();
        self.error = Some(format!("Could not start the session: {}", short(why)));
        // The face that just logged in is not to do so again at once.
        self.rest(now);
        self.restart = true;
    }

    fn rest(&mut self, now: Instant) {
        self.resting = self.user.clone().map(|user| (user, now + NO_RESCAN));
    }

    fn authenticated(&mut self, out: &mut Vec<Action>) {
        self.attempt.authenticated = true;
        self.attempt.asked = None;
        self.attempt.confirm = false;
        // Somebody did something: answered, or was recognized. Otherwise the
        // stack let the user through by itself (an empty password), and that
        // must not log somebody out and straight back in.
        self.attempt.go = self.attempt.answered || self.attempt.recognized || self.queued;
        self.forget(out);
        self.error = None;
    }

    /// greetd says no.
    fn refused(&mut self, now: Instant, out: &mut Vec<Action>) {
        let answered = self.attempt.answered;
        let asked = self.attempt.asked.is_some();
        let said = std::mem::take(&mut self.info);
        self.attempt = Attempt::default();
        self.finger = None;
        self.face = None;
        if answered {
            self.error = Some(if said.is_empty() {
                WRONG.into()
            } else {
                said.join("\n")
            });
            out.push(Action::ClearEntry);
            out.push(Action::Shake(None));
            self.forget(out);
            self.rest(now);
            self.restart = true;
        } else if self.queued && !asked && !self.retried {
            // It gave up before asking for what was typed: once more, and
            // without biometrics.
            self.retried = true;
            self.rest(now);
            self.restart = true;
        } else {
            // Nobody did anything, so doing it again would only do it again.
            // The next thing entered starts over.
            self.error = Some(if said.is_empty() {
                "Logging in is not possible right now".into()
            } else {
                said.join("\n")
            });
            self.stale = true;
            // Twice refused before any question, as with `pam_nologin`: trying
            // again with what was typed would never end.
            if self.queued {
                self.forget(out);
                out.push(Action::ClearEntry);
            }
        }
    }

    /// greetd failed for a reason of its own.
    fn broke(&mut self, why: &str, now: Instant, out: &mut Vec<Action>) {
        let wait = BACKOFF[self.refusals.min(BACKOFF.len() - 1)];
        self.refusals += 1;
        self.clear_attempt();
        self.forget(out);
        out.push(Action::ClearEntry);
        self.error = Some(format!("The login service failed: {}", short(why)));
        self.wait = Some(now + Duration::from_secs(wait));
        self.restart = true;
    }

    fn message(&mut self, kind: Kind, text: &str, out: &mut Vec<Action>) {
        self.refusals = 0;
        match kind {
            Kind::Info | Kind::Error => {
                self.attempt.acknowledge = true;
                match Line::parse(text) {
                    Some(line) => self.helper_says(line, out),
                    None => self.module_says(text, out),
                }
            }
            Kind::Secret | Kind::Visible => {
                // Whatever was scanning is over.
                self.end_indicators();
                self.attempt.confirm = false;
                if kind == Kind::Visible && !self.attempt.answered {
                    // A password is not to be shown.
                    self.forget(out);
                }
                if self.attempt.answered {
                    out.push(Action::ClearEntry);
                    self.queued = false;
                }
                self.attempt.asked = Some((kind, short(text)));
            }
        }
    }

    fn end_indicators(&mut self) {
        for indicator in [&mut self.finger, &mut self.face] {
            if indicator
                .as_ref()
                .is_some_and(|i| matches!(i.look, Look::Ready | Look::Busy))
            {
                *indicator = None;
            }
        }
    }

    fn slot(&mut self, factor: Factor) -> &mut Option<Indicator> {
        match factor {
            Factor::Fingerprint => &mut self.finger,
            Factor::Face => &mut self.face,
        }
    }

    fn helper_says(&mut self, line: Line, out: &mut Vec<Action>) {
        match line {
            Line::Said(factor, text) => self.said(factor, &text, out),
            Line::Asks(factor, text) => {
                self.attempt.confirm = messages::confirmation(&text).is_some();
                *self.slot(factor) = Some(indicator::face_prompt(&text));
            }
            Line::Waits(_) => {
                self.face_waits = true;
                self.let_face_look(out);
            }
            Line::Success(factor) => {
                self.attempt.recognized = true;
                let text = match factor {
                    Factor::Fingerprint => "Fingerprint recognized",
                    Factor::Face => "Face recognized",
                };
                *self.slot(factor) = Some(Indicator::new(Look::Ready, text));
            }
            Line::End(factor) => {
                self.attempt.confirm = false;
                let slot = self.slot(factor);
                if slot
                    .as_ref()
                    .is_some_and(|i| matches!(i.look, Look::Ready | Look::Busy))
                {
                    *slot = None;
                }
            }
        }
    }

    /// Something a biometric module said, as the lock screen reads it.
    fn said(&mut self, factor: Factor, text: &str, out: &mut Vec<Action>) {
        let text = short(text);
        match factor {
            Factor::Fingerprint => {
                let said = messages::finger(&text);
                if said == Finger::NoMatch {
                    out.push(Action::Shake(Some(factor)));
                }
                // "Place your finger" follows a miss at once; the miss stays
                // readable until something else happens.
                let after_miss = said == Finger::Ready
                    && self.finger.as_ref().is_some_and(|i| i.look == Look::Failed);
                if let Some(indicator) = indicator::finger(said, &text)
                    && !after_miss
                {
                    self.finger = Some(indicator);
                }
            }
            Factor::Face => {
                let said = messages::face(&text);
                if said == Face::NotRecognized {
                    out.push(Action::Shake(Some(factor)));
                }
                self.face = Some(indicator::face(said, &text));
            }
        }
    }

    /// Something from a module that greetd's stack runs itself.
    fn module_says(&mut self, text: &str, out: &mut Vec<Action>) {
        if messages::finger(text) != Finger::Other {
            self.said(Factor::Fingerprint, text, out);
        } else if messages::face(text) != Face::Other {
            self.said(Factor::Face, text, out);
        } else {
            let text = short(text);
            if !text.is_empty() && self.info.last() != Some(&text) {
                self.info.push(text);
                if self.info.len() > LINES {
                    self.info.remove(0);
                }
            }
        }
    }

    fn submit(&mut self, now: Instant, out: &mut Vec<Action>) {
        if self.user.is_none() || self.link != Link::Up {
            out.push(Action::Forget);
            return;
        }
        if self.attempt.authenticated {
            self.attempt.go = true;
            out.push(Action::Forget);
            out.push(Action::ClearEntry);
            return;
        }
        // One answer at a time.
        if self.queued || matches!(self.out, Some((Sent::Answer { entered: true }, _))) {
            return;
        }
        self.error = None;
        self.retried = false;
        self.queued = true;
        if self.out.is_none() && self.attempt.asked.is_some() && !self.restart && !self.stale {
            // Any question, a visible one too, is answered by what is typed
            // at it; `advance` sends only secrets by itself.
            self.send_entered(now, out);
            return;
        }
        match self.out {
            // greetd is busy, maybe with a scan: end it. The question that
            // follows gets what was typed.
            Some(_) => self.password_only(true, out),
            // The session is gone: a new one, straight to the password.
            None if !self.attempt.acknowledge => self.restart = true,
            None => {}
        }
    }

    fn enter(&mut self, now: Instant, out: &mut Vec<Action>) {
        if self.attempt.confirm {
            self.attempt.confirm = false;
            out.push(Action::Confirm);
        } else if self.attempt.authenticated {
            self.attempt.go = true;
        } else if self.attempt.answered
            && self.attempt.asked.is_some()
            && self.out.is_none()
            && self.link == Link::Up
        {
            // A further question may well take an empty answer.
            self.attempt.asked = None;
            self.send(Sent::Answer { entered: true }, Action::SendEmpty, now, out);
        }
    }

    fn escape(&mut self, empty: bool, out: &mut Vec<Action>) {
        if !empty {
            out.push(Action::ClearEntry);
            return;
        }
        self.error = None;
        // At the first question again: try fingerprint and face once more.
        if self.attempt.asked.is_some() && !self.attempt.answered && self.out.is_none() {
            self.restart = true;
        }
    }

    fn tick(&mut self, now: Instant, out: &mut Vec<Action>) {
        match self.link {
            Link::Down { until } if now >= until => {
                self.link = Link::Connecting;
                out.push(Action::Connect);
            }
            _ => {}
        }
        if let Some((_, since)) = self.out {
            let hung = self.gone.is_some_and(|gone| now >= gone + GONE)
                || (!self.working && now >= since + GIVE_UP);
            if hung && self.recovering.is_none() && self.awaiting() {
                self.recovering = Some(now);
                self.silent = false;
                self.error = Some(RECOVERING.into());
                out.push(Action::Recover);
            }
            // A restart that was asked for has its own time to happen.
            let overdue = match self.recovering {
                Some(asked) => now >= asked + RECOVERY,
                None => now >= since + SILENT,
            };
            if overdue {
                self.silent = true;
                self.error = Some(NOT_ANSWERING.into());
            }
        }
        if self
            .resting
            .as_ref()
            .is_some_and(|(_, until)| now >= *until)
        {
            self.resting = None;
            // Still at an untouched password prompt: the reader and the camera
            // may have their turn again.
            if self.password_only
                && self.out.is_none()
                && self.entry_empty
                && !self.attempt.answered
                && self.attempt.asked.is_some()
            {
                self.restart = true;
            }
        }
    }

    /// When [`Event::Tick`] is next wanted.
    pub fn next_deadline(&self) -> Option<Instant> {
        if self.started {
            return None;
        }
        let link = match self.link {
            Link::Down { until } => Some(until),
            _ => None,
        };
        let silent = match (self.out, self.recovering) {
            (Some(_), Some(asked)) if !self.silent => Some(asked + RECOVERY),
            (Some((_, since)), None) if !self.silent => Some(since + SILENT),
            _ => None,
        };
        let hung = (self.awaiting() && self.recovering.is_none())
            .then(|| {
                let give_up = self
                    .out
                    .filter(|_| !self.working)
                    .map(|(_, since)| since + GIVE_UP);
                let gone = self.gone.map(|gone| gone + GONE);
                [give_up, gone].into_iter().flatten().min()
            })
            .flatten();
        let resting = self.resting.as_ref().map(|(_, until)| *until);
        let wait = self.wait.filter(|_| self.restart && self.out.is_none());
        [link, silent, hung, resting, wait]
            .into_iter()
            .flatten()
            .min()
    }

    pub fn view(&self) -> View {
        let authenticated = self.attempt.authenticated;
        let mut info = self.info.clone();
        if authenticated && !self.attempt.go {
            info.push(PRESS_ENTER.into());
        }
        View {
            user: self.user.clone(),
            // Not for ever: what is wrong has to be readable then.
            checking: !self.silent
                && self.recovering.is_none()
                && (self.queued || matches!(self.out, Some((Sent::Answer { entered: true }, _)))),
            starting: self.started
                || matches!(self.out, Some((Sent::Start, _)))
                || (authenticated && self.attempt.go),
            prompt: self
                .attempt
                .asked
                .as_ref()
                .map(|(kind, text)| (text.clone(), *kind == Kind::Visible)),
            error: self.error.clone(),
            info,
            fingerprint: self.finger.clone(),
            face: self.face.clone(),
            confirm: self.attempt.confirm || (authenticated && !self.attempt.go),
        }
    }
}

#[cfg(test)]
mod tests;
