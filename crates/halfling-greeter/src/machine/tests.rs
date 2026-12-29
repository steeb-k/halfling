//! The machine against a greetd of the test's own: an object that behaves as
//! greetd 0.10 does over halfling's PAM stack. It panics at a second request
//! while one is unanswered, which greetd would never read.

use std::collections::VecDeque;

use super::*;

/// What a factor's module does.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Module {
    /// Says it is ready and waits.
    Scans,
    /// Gaze wanting a confirmation, once it has seen the face.
    Asks,
}

/// Where the PAM stack is.
#[derive(Debug, Clone, PartialEq)]
enum At {
    /// About to run the factor of this index.
    Factor(usize),
    /// Blocked in that factor's module.
    Scanning(usize),
    Confirming(usize),
    Password,
    /// The questions after the password, as for an expired one.
    Extra(usize),
    Done(bool),
}

struct Session {
    user: String,
    at: At,
    /// Messages sent before the stack goes on.
    queue: VecDeque<Reply>,
    asked_extra: bool,
}

#[derive(Default)]
struct Greetd {
    factors: Vec<(Factor, Module)>,
    password: &'static str,
    /// Further questions and the right answers.
    extra: Vec<(Kind, &'static str, &'static str)>,
    session: Option<Session>,
    /// A reply is owed.
    owes: bool,
    flag: bool,
    confirmed: bool,
    started: Option<String>,
    /// The file that keeps the camera waiting.
    face_waits: bool,
    start_fails: bool,
}

fn info(line: Line) -> Reply {
    Reply::Message {
        kind: Kind::Info,
        text: line.encode(),
    }
}

fn ready(factor: Factor) -> Line {
    let text = match factor {
        Factor::Fingerprint => "Place your finger on the fingerprint reader",
        Factor::Face => "Please look at the camera",
    };
    Line::Said(factor, text.into())
}

fn refused() -> Reply {
    Reply::Error {
        auth: true,
        description: "pam_authenticate: AUTH_ERR".into(),
    }
}

impl Greetd {
    /// The reply to what is owed, if the stack has come far enough to have one.
    fn produce(&mut self) -> Option<Reply> {
        if !self.owes {
            return None;
        }
        loop {
            let session = self.session.as_mut()?;
            if let Some(message) = session.queue.pop_front() {
                self.owes = false;
                return Some(message);
            }
            match session.at.clone() {
                At::Factor(index) => match self.factors.get(index) {
                    None => session.at = At::Password,
                    Some(_) if self.flag => session.at = At::Factor(index + 1),
                    Some((Factor::Face, _)) if self.face_waits => {
                        session.queue.push_back(info(Line::Waits(Factor::Face)));
                        session.at = At::Factor(index + 1);
                    }
                    Some(&(factor, _)) => {
                        session.queue.push_back(info(ready(factor)));
                        session.at = At::Scanning(index);
                    }
                },
                At::Scanning(index) | At::Confirming(index) => {
                    let factor = self.factors[index].0;
                    if self.flag {
                        session.queue.push_back(info(Line::End(factor)));
                        session.at = At::Factor(index + 1);
                    } else if matches!(session.at, At::Confirming(_)) && self.confirmed {
                        session.queue.push_back(info(Line::Success(factor)));
                        session.at = At::Done(true);
                    } else {
                        return None;
                    }
                }
                At::Password => {
                    self.owes = false;
                    return Some(Reply::Message {
                        kind: Kind::Secret,
                        text: "Password: ".into(),
                    });
                }
                At::Extra(index) => {
                    let (kind, prompt, _) = self.extra[index];
                    self.owes = false;
                    return Some(Reply::Message {
                        kind,
                        text: prompt.into(),
                    });
                }
                At::Done(success) => {
                    self.owes = false;
                    return Some(if success { Reply::Success } else { refused() });
                }
            }
        }
    }

    fn request(&mut self) {
        assert!(!self.owes, "a second request while one is unanswered");
        self.owes = true;
    }

    fn create(&mut self, user: &str) -> Option<Reply> {
        self.request();
        if self.session.is_some() {
            self.owes = false;
            return Some(Reply::Error {
                auth: false,
                description: "a session is already being configured".into(),
            });
        }
        self.confirmed = false;
        self.session = Some(Session {
            user: user.into(),
            at: At::Factor(0),
            queue: VecDeque::new(),
            asked_extra: false,
        });
        self.produce()
    }

    fn cancel(&mut self) -> Option<Reply> {
        self.request();
        self.owes = false;
        // greetd's cancel reaches the stack only where it asks something;
        // elsewhere the stack would run on by itself, scanning.
        if let Some(session) = &self.session {
            assert!(
                !matches!(session.at, At::Factor(_) | At::Scanning(_)),
                "cancelled in the middle of the factors: {:?}",
                session.at
            );
        }
        self.session = None;
        Some(Reply::Success)
    }

    fn answer(&mut self, answer: Option<&str>) -> Option<Reply> {
        self.request();
        let session = self.session.as_mut().expect("an answer to nothing");
        match (session.at.clone(), answer) {
            (At::Password, Some(answer)) => {
                session.at = if answer != self.password {
                    At::Done(false)
                } else if self.extra.is_empty() {
                    At::Done(true)
                } else {
                    At::Extra(0)
                };
                session.asked_extra = true;
            }
            (At::Extra(index), Some(answer)) => {
                session.at = if answer != self.extra[index].2 {
                    At::Done(false)
                } else if index + 1 == self.extra.len() {
                    At::Done(true)
                } else {
                    At::Extra(index + 1)
                };
            }
            (At::Password | At::Extra(_), None) => panic!("a question was only acknowledged"),
            (_, Some(_)) => panic!("an answer where nothing was asked"),
            (_, None) => {}
        }
        self.produce()
    }

    fn start(&mut self) -> Option<Reply> {
        self.request();
        self.owes = false;
        let session = self.session.take().expect("nothing to start");
        assert_eq!(
            session.at,
            At::Done(true),
            "a session started without authentication"
        );
        Some(if self.start_fails {
            Reply::Error {
                auth: false,
                description: "no such file".into(),
            }
        } else {
            self.started = Some(session.user);
            Reply::Success
        })
    }

    /// A finger on the reader, or a face in front of the camera.
    fn recognize(&mut self) -> Option<Reply> {
        let session = self.session.as_mut()?;
        let At::Scanning(index) = session.at else {
            panic!("nothing is scanning: {:?}", session.at);
        };
        let (factor, module) = self.factors[index];
        if module == Module::Asks {
            session.queue.push_back(info(Line::Asks(
                factor,
                "Face Verified. Press Enter to confirm.".into(),
            )));
            session.at = At::Confirming(index);
        } else {
            session.queue.push_back(info(Line::Success(factor)));
            session.at = At::Done(true);
        }
        self.produce()
    }

    /// The module says something and goes on scanning.
    fn says(&mut self, text: &str) -> Option<Reply> {
        let session = self.session.as_mut()?;
        let At::Scanning(index) = session.at else {
            panic!("nothing is scanning");
        };
        let factor = self.factors[index].0;
        session
            .queue
            .push_back(info(Line::Said(factor, text.into())));
        self.produce()
    }

    /// The module's own patience ends.
    fn times_out(&mut self) -> Option<Reply> {
        let session = self.session.as_mut()?;
        let At::Scanning(index) = session.at else {
            panic!("nothing is scanning");
        };
        let factor = self.factors[index].0;
        session.queue.push_back(info(Line::End(factor)));
        session.at = At::Factor(index + 1);
        self.produce()
    }
}

struct Rig {
    machine: Machine,
    greetd: Greetd,
    now: Instant,
    typed: Option<String>,
    done: Vec<Action>,
}

const PASSWORD: &str = "open sesame";

impl Rig {
    /// Connected, with no user shown.
    fn new(factors: &[(Factor, Module)]) -> Self {
        let (machine, first) = Machine::new();
        let mut rig = Self {
            machine,
            greetd: Greetd {
                factors: factors.to_vec(),
                password: PASSWORD,
                ..Greetd::default()
            },
            now: Instant::now(),
            typed: None,
            done: Vec::new(),
        };
        assert_eq!(first, [Action::Connect]);
        rig.event(Event::Connected);
        rig
    }

    fn shown(factors: &[(Factor, Module)]) -> Self {
        let mut rig = Self::new(factors);
        rig.event(Event::Show("ada".into()));
        rig
    }

    fn event(&mut self, event: Event) {
        let actions = self.machine.handle(event, self.now);
        for action in actions {
            self.carry_out(action);
        }
    }

    fn deliver(&mut self, reply: Option<Reply>) {
        if let Some(reply) = reply {
            self.event(Event::Reply(reply));
        }
    }

    fn carry_out(&mut self, action: Action) {
        self.done.push(action.clone());
        let reply = match action {
            Action::Create(user) => self.greetd.create(&user),
            Action::Cancel => self.greetd.cancel(),
            Action::Acknowledge => self.greetd.answer(None),
            Action::SendEntered => {
                let typed = self.typed.take().expect("nothing was entered");
                self.greetd.answer(Some(&typed))
            }
            Action::SendEmpty => self.greetd.answer(Some("")),
            Action::Start => self.greetd.start(),
            Action::PasswordOnly(on) => {
                self.greetd.flag = on;
                // The helper sees it and ends.
                self.greetd.produce()
            }
            Action::Confirm => {
                self.greetd.confirmed = true;
                self.greetd.produce()
            }
            Action::FaceWaits(on) => {
                self.greetd.face_waits = on;
                None
            }
            Action::Forget => {
                self.typed = None;
                None
            }
            _ => None,
        };
        self.deliver(reply);
    }

    fn type_in(&mut self, text: &str) {
        self.event(Event::Entry { empty: false });
        self.typed = Some(text.into());
        self.event(Event::Submit);
    }

    fn recognize(&mut self) {
        let reply = self.greetd.recognize();
        self.deliver(reply);
    }

    fn says(&mut self, text: &str) {
        let reply = self.greetd.says(text);
        self.deliver(reply);
    }

    fn times_out(&mut self) {
        let reply = self.greetd.times_out();
        self.deliver(reply);
    }

    fn wait(&mut self, time: Duration) {
        self.now += time;
        self.event(Event::Tick);
    }

    fn count(&self, action: &Action) -> usize {
        self.done.iter().filter(|done| *done == action).count()
    }

    fn view(&self) -> View {
        self.machine.view()
    }
}

const FINGER: (Factor, Module) = (Factor::Fingerprint, Module::Scans);
const FACE: (Factor, Module) = (Factor::Face, Module::Scans);

fn started(rig: &Rig) -> bool {
    rig.greetd.started.as_deref() == Some("ada")
}

#[test]
fn a_session_left_behind_is_cancelled_first() {
    let mut rig = Rig::new(&[]);
    assert_eq!(rig.done, [Action::PasswordOnly(true), Action::Cancel]);
    rig.done.clear();
    rig.event(Event::Show("ada".into()));
    assert_eq!(
        rig.done[1..],
        [
            Action::ClearEntry,
            Action::PasswordOnly(false),
            Action::Create("ada".into())
        ]
    );
}

#[test]
fn a_finger_logs_in_with_no_key_pressed() {
    let mut rig = Rig::shown(&[FINGER]);
    let view = rig.view();
    assert_eq!(view.fingerprint.unwrap().look, Look::Ready);
    assert!(view.prompt.is_none() && !view.checking);
    rig.recognize();
    assert!(started(&rig));
    assert_eq!(
        rig.done[rig.done.len() - 4..],
        [
            Action::PasswordOnly(false),
            Action::FaceWaits(true),
            Action::Remember("ada".into()),
            Action::Quit
        ]
    );
    assert!(rig.view().starting);
}

#[test]
fn a_password_answers_a_waiting_prompt() {
    let mut rig = Rig::shown(&[]);
    assert_eq!(rig.view().prompt, Some(("Password:".into(), false)));
    rig.type_in(PASSWORD);
    assert!(started(&rig));
    assert_eq!(rig.count(&Action::Create("ada".into())), 1);
}

#[test]
fn a_password_does_not_wait_for_a_scan() {
    let mut rig = Rig::shown(&[FACE, FINGER]);
    assert!(rig.view().prompt.is_none());
    rig.done.clear();
    rig.type_in(PASSWORD);
    assert!(started(&rig));
    // The scans are ended through the flag; the session stays.
    assert_eq!(rig.done[0], Action::PasswordOnly(true));
    assert_eq!(rig.count(&Action::Cancel), 0);
    assert_eq!(rig.count(&Action::SendEntered), 1);
}

#[test]
fn what_is_typed_shows_as_being_checked() {
    let mut rig = Rig::shown(&[]);
    // greetd takes its time over the answer.
    rig.typed = Some("x".into());
    let actions = rig.machine.handle(Event::Submit, rig.now);
    assert_eq!(actions, [Action::SendEntered]);
    assert!(rig.view().checking);
    // A second Enter does nothing.
    assert_eq!(rig.machine.handle(Event::Submit, rig.now), []);
}

#[test]
fn a_bounded_scan_leaves_the_password_prompt() {
    let mut rig = Rig::shown(&[FINGER]);
    rig.times_out();
    let view = rig.view();
    assert!(view.fingerprint.is_none());
    assert_eq!(view.prompt, Some(("Password:".into(), false)));
}

#[test]
fn the_readers_texts_show() {
    let mut rig = Rig::shown(&[FINGER]);
    rig.says("Swipe was too short, try again");
    assert_eq!(rig.view().fingerprint.unwrap().look, Look::Retry);
    rig.done.clear();
    rig.says("Failed to match fingerprint");
    assert_eq!(rig.count(&Action::Shake(Some(Factor::Fingerprint))), 1);
    rig.says("Place your finger on the fingerprint reader");
    assert_eq!(rig.view().fingerprint.unwrap().look, Look::Failed);
}

#[test]
fn a_wrong_password_does_not_start_biometrics_again() {
    let mut rig = Rig::shown(&[FACE, FINGER]);
    rig.type_in("wrong");
    let view = rig.view();
    assert_eq!(view.error.as_deref(), Some(WRONG));
    assert_eq!(view.prompt, Some(("Password:".into(), false)));
    assert!(view.fingerprint.is_none() && view.face.is_none() && !view.checking);
    assert!(rig.greetd.flag);
    assert_eq!(rig.count(&Action::Shake(None)), 1);
    assert_eq!(rig.count(&Action::Create("ada".into())), 2);
    assert!(rig.typed.is_none());

    // Again, still without.
    rig.type_in("wrong");
    assert!(rig.view().face.is_none());

    // After a minute at an empty entry they may have another turn.
    rig.event(Event::Entry { empty: true });
    rig.wait(NO_RESCAN - Duration::from_secs(1));
    assert!(rig.view().face.is_none());
    rig.wait(Duration::from_secs(1));
    assert!(rig.view().face.is_some());
    rig.type_in(PASSWORD);
    assert!(started(&rig));
}

#[test]
fn nobody_typing_is_interrupted_when_the_minute_is_over() {
    let mut rig = Rig::shown(&[FINGER]);
    rig.type_in("wrong");
    rig.event(Event::Entry { empty: false });
    rig.done.clear();
    rig.wait(NO_RESCAN);
    assert_eq!(rig.done, []);
}

#[test]
fn another_user_has_biometrics_at_once() {
    let mut rig = Rig::shown(&[FINGER]);
    rig.type_in("wrong");
    rig.event(Event::Show("bob".into()));
    assert!(rig.view().fingerprint.is_some());
    assert!(rig.view().error.is_none());
    assert!(!rig.greetd.flag);
}

#[test]
fn switching_user_cancels_a_scan_and_logs_nobody_in() {
    let mut rig = Rig::shown(&[FINGER]);
    rig.done.clear();
    rig.event(Event::Show("bob".into()));
    assert_eq!(
        rig.done[2..],
        [
            Action::PasswordOnly(true),
            // The end of the scan is heard, then the password prompt.
            Action::PasswordOnly(true),
            Action::Acknowledge,
            Action::Cancel,
            Action::PasswordOnly(false),
            Action::Create("bob".into()),
            Action::Acknowledge,
        ]
    );
    assert_eq!(rig.greetd.session.as_ref().unwrap().user, "bob");
}

#[test]
fn a_success_that_arrives_after_the_switch_is_not_started() {
    let mut rig = Rig::shown(&[FINGER]);
    // The switch is made, but the finger was faster than the flag.
    let actions = rig.machine.handle(Event::Show("bob".into()), rig.now);
    assert!(actions.contains(&Action::PasswordOnly(true)));
    rig.recognize();
    assert!(rig.greetd.started.is_none());
    assert_eq!(rig.greetd.session.as_ref().unwrap().user, "bob");
}

#[test]
fn switching_user_leaves_no_second_factor_running() {
    let mut rig = Rig::shown(&[FACE, FINGER]);
    rig.done.clear();
    // The fake greetd refuses a cancel while factors are still to come.
    rig.event(Event::Show("bob".into()));
    assert_eq!(rig.greetd.session.as_ref().unwrap().user, "bob");
    assert!(rig.view().face.is_some() && rig.view().fingerprint.is_none());
    rig.event(Event::Leave);
    assert!(rig.greetd.session.is_none());
}

#[test]
fn leaving_for_the_list_cancels() {
    let mut rig = Rig::shown(&[FINGER]);
    rig.event(Event::Leave);
    assert!(rig.greetd.session.is_none());
    assert_eq!(rig.view(), View::default());
}

#[test]
fn further_questions_are_shown_and_answered_in_order() {
    let mut rig = Rig::shown(&[FINGER]);
    rig.greetd.extra = vec![
        (Kind::Visible, "One-time code: ", "123456"),
        (Kind::Secret, "PIN: ", "0000"),
    ];
    rig.type_in(PASSWORD);
    assert_eq!(rig.view().prompt, Some(("One-time code:".into(), true)));
    assert!(!rig.view().checking);
    rig.type_in("123456");
    assert_eq!(rig.view().prompt, Some(("PIN:".into(), false)));
    rig.type_in("0000");
    assert!(started(&rig));
}

#[test]
fn an_expired_password_is_changed() {
    let mut rig = Rig::shown(&[]);
    rig.greetd.extra = vec![
        (Kind::Secret, "Current password: ", "old"),
        (Kind::Secret, "New password: ", "new"),
        (Kind::Secret, "Retype new password: ", "new"),
    ];
    rig.greetd.password = "old";
    for typed in ["old", "old", "new", "new"] {
        assert!(rig.greetd.started.is_none());
        rig.type_in(typed);
    }
    assert!(started(&rig));
}

/// What greetd 0.10.3 really does with one: it gives up.
#[test]
fn an_expired_password_says_where_to_change_it() {
    let mut rig = Rig::shown(&[]);
    let actions = rig.machine.handle(Event::Submit, rig.now);
    assert_eq!(actions, [Action::SendEntered]);
    let reply = |kind, text: &str| {
        Event::Reply(Reply::Message {
            kind,
            text: text.into(),
        })
    };
    let told = "You are required to change your password immediately.";
    rig.machine.handle(reply(Kind::Error, told), rig.now);
    rig.machine.handle(
        Event::Reply(Reply::Error {
            auth: true,
            description: "pam_acct_mgmt: NEW_AUTHTOK_REQD".into(),
        }),
        rig.now,
    );
    assert_eq!(rig.view().error.as_deref(), Some(CHANGE_ELSEWHERE));
}

#[test]
fn a_password_typed_early_is_never_sent_to_a_visible_question() {
    let mut rig = Rig::shown(&[FINGER]);
    rig.greetd.factors.clear();
    // The stack asks in clear text first.
    let actions = rig.machine.handle(Event::Submit, rig.now);
    assert_eq!(actions, [Action::PasswordOnly(true)]);
    let actions = rig.machine.handle(
        Event::Reply(Reply::Message {
            kind: Kind::Visible,
            text: "Name: ".into(),
        }),
        rig.now,
    );
    assert_eq!(actions, [Action::Forget]);
    assert!(!rig.view().checking);
}

#[test]
fn a_face_is_confirmed_with_enter() {
    let mut rig = Rig::shown(&[(Factor::Face, Module::Asks)]);
    rig.recognize();
    assert!(rig.view().confirm);
    assert!(rig.greetd.started.is_none());
    rig.event(Event::Enter);
    assert_eq!(rig.count(&Action::Confirm), 1);
    assert!(started(&rig));
}

#[test]
fn a_login_nobody_asked_for_waits_for_enter() {
    let mut rig = Rig::shown(&[]);
    // An account with no password: the stack asks nothing.
    rig.greetd.session = None;
    let mut machine = Machine::new().0;
    machine.handle(Event::Connected, rig.now);
    machine.handle(Event::Reply(Reply::Success), rig.now);
    machine.handle(Event::Show("ada".into()), rig.now);
    let actions = machine.handle(Event::Reply(Reply::Success), rig.now);
    assert!(!actions.contains(&Action::Start));
    assert!(machine.view().confirm);
    assert_eq!(machine.view().info, [PRESS_ENTER]);
    assert_eq!(machine.handle(Event::Enter, rig.now), [Action::Start]);
}

#[test]
fn a_session_that_does_not_start_leads_back_to_the_prompt() {
    let mut rig = Rig::shown(&[FACE]);
    rig.greetd.start_fails = true;
    rig.recognize();
    let view = rig.view();
    assert_eq!(
        view.error.as_deref(),
        Some("Could not start the session: no such file")
    );
    assert_eq!(view.prompt, Some(("Password:".into(), false)));
    assert!(view.face.is_none() && !view.starting);
    assert_eq!(rig.count(&Action::Quit), 0);
    assert_eq!(rig.count(&Action::Start), 1);
}

#[test]
fn greetd_vanishing_is_waited_out() {
    let mut rig = Rig::shown(&[FINGER]);
    rig.done.clear();
    rig.greetd.session = None;
    rig.greetd.owes = false;
    rig.event(Event::Lost);
    assert_eq!(rig.view().error.as_deref(), Some(UNREACHABLE));
    assert!(rig.view().fingerprint.is_none());
    // Nothing goes to a greetd that is not there.
    rig.type_in(PASSWORD);
    assert!(rig.typed.is_none());

    let mut waits = Vec::new();
    for _ in 0..7 {
        let until = rig.machine.next_deadline().unwrap();
        waits.push((until - rig.now).as_secs());
        rig.now = until;
        rig.done.clear();
        rig.event(Event::Tick);
        assert_eq!(rig.done, [Action::Connect]);
        rig.event(Event::Lost);
    }
    assert_eq!(waits, [1, 2, 4, 8, 16, 30, 30]);

    rig.wait(Duration::from_secs(30));
    rig.event(Event::Connected);
    assert!(rig.view().error.is_none());
    assert!(rig.view().fingerprint.is_some());
    rig.recognize();
    assert!(started(&rig));
}

#[test]
fn an_error_of_greetds_own_is_retried_with_a_wait() {
    let mut rig = Rig::shown(&[]);
    rig.event(Event::Show("bob".into()));
    let mut machine = rig.machine;
    let now = rig.now;
    machine.handle(Event::Show("eve".into()), now);
    let busy = Reply::Error {
        auth: false,
        description: "a session is already being configured".into(),
    };
    // The cancel, then the create that fails.
    machine.handle(Event::Reply(Reply::Success), now);
    let actions = machine.handle(Event::Reply(busy), now);
    assert!(actions.contains(&Action::Cancel));
    assert_eq!(machine.handle(Event::Reply(Reply::Success), now), []);
    assert!(machine.view().error.is_some());
    let later = machine.next_deadline().unwrap();
    assert_eq!(later - now, Duration::from_secs(1));
    let actions = machine.handle(Event::Tick, later);
    assert!(actions.contains(&Action::Create("eve".into())));
}

#[test]
fn a_refusal_nobody_caused_is_not_repeated_by_itself() {
    let mut machine = Machine::new().0;
    let now = Instant::now();
    machine.handle(Event::Connected, now);
    machine.handle(Event::Reply(Reply::Success), now);
    machine.handle(Event::Show("ada".into()), now);
    let denied = Reply::Error {
        auth: true,
        description: "pam_acct_mgmt: PERM_DENIED".into(),
    };
    assert_eq!(machine.handle(Event::Reply(denied), now), [Action::Cancel]);
    assert_eq!(machine.handle(Event::Reply(Reply::Success), now), []);
    assert!(machine.view().error.is_some());
    // The next thing entered tries again, without biometrics.
    assert_eq!(
        machine.handle(Event::Submit, now),
        [Action::PasswordOnly(true), Action::Create("ada".into())]
    );
}

#[test]
fn a_silent_greetd_is_said_on_screen() {
    let mut rig = Rig::shown(&[FINGER]);
    let asked = rig.now;
    rig.wait(SILENT);
    assert_eq!(rig.view().error.as_deref(), Some(NOT_ANSWERING));
    assert_eq!(rig.machine.next_deadline(), Some(asked + GIVE_UP));
    rig.recognize();
    assert!(started(&rig));
}

/// A rig in the state the login before leaves behind.
fn after_a_logout(factors: &[(Factor, Module)]) -> Rig {
    let mut rig = Rig::new(factors);
    rig.greetd.face_waits = true;
    rig.event(Event::Show("ada".into()));
    rig
}

#[test]
fn a_login_leaves_the_camera_waiting() {
    let mut rig = Rig::shown(&[FACE]);
    rig.recognize();
    assert!(started(&rig));
    assert!(rig.greetd.face_waits);
}

#[test]
fn after_a_logout_the_camera_waits_for_somebody() {
    let mut rig = after_a_logout(&[FACE]);
    assert_eq!(rig.view().face, None);
    assert!(rig.view().prompt.is_some());
    rig.wait(Duration::from_secs(600));
    assert!(rig.greetd.face_waits && rig.view().face.is_none());
    rig.event(Event::Activity);
    assert!(rig.view().face.is_some());
    rig.recognize();
    assert!(started(&rig));
}

#[test]
fn a_running_fingerprint_scan_makes_way_for_the_camera_once() {
    let mut rig = after_a_logout(&[FACE, FINGER]);
    assert!(rig.view().fingerprint.is_some());
    rig.event(Event::Activity);
    assert!(rig.view().face.is_some());
    let created = |rig: &Rig| {
        rig.done
            .iter()
            .filter(|action| matches!(action, Action::Create(_)))
            .count()
    };
    assert_eq!(created(&rig), 2);
    rig.event(Event::Activity);
    assert_eq!(created(&rig), 2);
}

#[test]
fn a_password_typed_while_the_camera_waits_needs_no_scan() {
    let mut rig = after_a_logout(&[FACE]);
    // Entered so fast that the first key's restart is still under way, or
    // after it: either way it is what logs in.
    rig.event(Event::Activity);
    rig.type_in(PASSWORD);
    assert!(started(&rig));
}

#[test]
fn a_fingerprint_that_matched_is_not_thrown_away_by_a_key() {
    let mut rig = after_a_logout(&[FACE, FINGER]);
    rig.recognize();
    assert!(started(&rig));
    rig.event(Event::Activity);
    assert!(started(&rig));
}

/// "Checking" must not cover it up, nor keep the entry shut.
#[test]
fn a_silent_greetd_is_said_after_a_password_too() {
    let mut rig = Rig::shown(&[FINGER]);
    rig.machine.handle(Event::Submit, rig.now);
    assert!(rig.view().checking);
    let later = rig.now + SILENT;
    rig.machine.handle(Event::Tick, later);
    assert!(!rig.view().checking);
    assert_eq!(rig.view().error.as_deref(), Some(NOT_ANSWERING));
}

#[test]
fn escape_tries_the_reader_again() {
    let mut rig = Rig::shown(&[FINGER]);
    rig.times_out();
    rig.done.clear();
    rig.event(Event::Escape { empty: false });
    assert_eq!(rig.done, [Action::ClearEntry]);
    rig.event(Event::Escape { empty: true });
    assert!(rig.view().fingerprint.is_some());
}

#[test]
fn a_modules_own_texts_still_reach_the_screen() {
    let mut machine = Machine::new().0;
    let now = Instant::now();
    machine.handle(Event::Connected, now);
    machine.handle(Event::Reply(Reply::Success), now);
    machine.handle(Event::Show("ada".into()), now);
    let mut say = |text: &str| {
        let actions = machine.handle(
            Event::Reply(Reply::Message {
                kind: Kind::Info,
                text: text.into(),
            }),
            now,
        );
        assert_eq!(actions, [Action::Acknowledge]);
        machine.view()
    };
    assert!(say("Swipe was too short, try again").fingerprint.is_some());
    assert!(say("Please look at the camera").face.is_some());
    assert_eq!(say("Your account expires soon").info.len(), 1);
    let long = say(&"x".repeat(1 << 20));
    assert!(long.info.iter().all(|line| line.len() < 400));
    for n in 0..10 {
        say(&n.to_string());
    }
    assert_eq!(machine.view().info, ["7", "8", "9"]);
}

/// Anything at all, in any order: one request at a time, and never a session
/// without greetd's success for the user shown.
#[test]
fn no_order_of_events_breaks_the_rules() {
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut random = move |most: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % most
    };
    for _ in 0..3000 {
        let mut now = Instant::now();
        let mut machine = Machine::new().0;
        let mut out: Option<&str> = None;
        let mut shown = String::new();
        // For whom greetd's current session is, and whether it said yes.
        let mut creating = String::new();
        let mut success = false;
        let mut connected = false;
        for _ in 0..60 {
            let event = match random(16) {
                0 => Event::Show(["ada", "bob"][random(2) as usize].into()),
                1 => Event::Leave,
                2 if !connected => Event::Connected,
                3 if random(4) == 0 => Event::Lost,
                4 => Event::Submit,
                5 => Event::Enter,
                6 => Event::Escape {
                    empty: random(2) == 0,
                },
                7 => {
                    now += Duration::from_secs(random(70));
                    Event::Tick
                }
                14 => Event::Workers(
                    [Workers::Configuring, Workers::Gone, Workers::Unknown][random(3) as usize],
                ),
                15 => {
                    now += Duration::from_secs(random(400));
                    Event::Tick
                }
                _ => {
                    if out.is_none() {
                        continue;
                    }
                    let reply = match random(6) {
                        0 => Reply::Success,
                        1 => refused(),
                        2 => Reply::Error {
                            auth: false,
                            description: "x".into(),
                        },
                        3 => info(ready(Factor::Face)),
                        4 => info(Line::Success(Factor::Face)),
                        _ => Reply::Message {
                            kind: [Kind::Secret, Kind::Visible][random(2) as usize],
                            text: "?".into(),
                        },
                    };
                    Event::Reply(reply)
                }
            };
            match &event {
                Event::Show(user) => shown = user.clone(),
                Event::Leave => shown.clear(),
                Event::Connected => connected = true,
                Event::Lost => {
                    connected = false;
                    out = None;
                    success = false;
                }
                Event::Reply(reply) => {
                    if matches!(out.take(), Some("create" | "answer")) {
                        success = *reply == Reply::Success;
                    }
                }
                _ => {}
            }
            for action in machine.handle(event, now) {
                let kind = match &action {
                    Action::Create(user) => {
                        creating = user.clone();
                        success = false;
                        "create"
                    }
                    Action::Cancel => {
                        success = false;
                        "cancel"
                    }
                    Action::Acknowledge | Action::SendEntered | Action::SendEmpty => "answer",
                    Action::Start => {
                        assert!(success, "started without greetd's success");
                        assert_eq!(creating, shown, "started for somebody else");
                        "start"
                    }
                    Action::Recover => {
                        assert!(
                            matches!(out, Some("create" | "answer" | "cancel")),
                            "a restart asked for during {out:?}"
                        );
                        continue;
                    }
                    _ => continue,
                };
                assert!(out.is_none(), "{kind} while {out:?} is unanswered");
                assert!(connected, "{kind} without a connection");
                out = Some(kind);
            }
        }
    }
}

/// A request is out, and greetd's worker is as said, once a second.
fn watched(rig: &mut Rig, workers: Workers, seconds: u64) {
    for _ in 0..seconds {
        rig.now += Duration::from_secs(1);
        rig.event(Event::Workers(workers));
    }
}

#[test]
fn a_killed_worker_has_greetd_restarted_once() {
    let mut rig = Rig::shown(&[FINGER]);
    assert!(rig.machine.awaiting());
    watched(&mut rig, Workers::Gone, GONE.as_secs());
    assert_eq!(rig.count(&Action::Recover), 0);
    watched(&mut rig, Workers::Gone, 1);
    assert_eq!(rig.count(&Action::Recover), 1);
    assert_eq!(rig.view().error.as_deref(), Some(RECOVERING));
    watched(&mut rig, Workers::Gone, 29);
    assert_eq!(rig.view().error.as_deref(), Some(RECOVERING));
    // Nothing came of it.
    watched(&mut rig, Workers::Gone, 1);
    assert_eq!(rig.view().error.as_deref(), Some(NOT_ANSWERING));
    watched(&mut rig, Workers::Gone, 1000);
    assert_eq!(rig.count(&Action::Recover), 1);
}

#[test]
fn a_killed_worker_is_noticed_after_a_password_too() {
    let mut rig = Rig::shown(&[FINGER]);
    rig.machine.handle(Event::Submit, rig.now);
    assert!(rig.view().checking);
    watched(&mut rig, Workers::Gone, GONE.as_secs() + 1);
    assert_eq!(rig.count(&Action::Recover), 1);
    assert!(!rig.view().checking);
}

#[test]
fn a_slow_module_is_waited_for() {
    let mut rig = Rig::shown(&[FINGER]);
    // However long it takes: greetd is not hung.
    watched(&mut rig, Workers::Configuring, 10 * GIVE_UP.as_secs());
    assert_eq!(rig.count(&Action::Recover), 0);
    // The answer comes after all.
    rig.recognize();
    assert!(started(&rig));
    assert_eq!(rig.view().error, None);
}

#[test]
fn a_greetd_that_never_answers_is_restarted_in_the_end() {
    let mut rig = Rig::shown(&[FINGER]);
    watched(&mut rig, Workers::Unknown, GIVE_UP.as_secs());
    assert_eq!(rig.count(&Action::Recover), 1);
    // A leftover worker hid that the one waited for had died, until it ended.
    let mut rig = Rig::shown(&[FINGER]);
    watched(&mut rig, Workers::Configuring, 2 * GIVE_UP.as_secs());
    assert_eq!(rig.count(&Action::Recover), 0);
    watched(&mut rig, Workers::Gone, GONE.as_secs() + 1);
    assert_eq!(rig.count(&Action::Recover), 1);
    // Without anybody looking, too.
    let mut rig = Rig::shown(&[FINGER]);
    rig.wait(GIVE_UP);
    assert_eq!(rig.count(&Action::Recover), 1);
}

#[test]
fn a_worker_seen_again_starts_the_wait_over() {
    let mut rig = Rig::shown(&[FINGER]);
    for _ in 0..10 {
        watched(&mut rig, Workers::Gone, GONE.as_secs() - 1);
        watched(&mut rig, Workers::Configuring, 1);
    }
    assert_eq!(rig.count(&Action::Recover), 0);
}

#[test]
fn nothing_is_restarted_while_a_session_is_started() {
    let mut machine = Machine::new().0;
    let mut now = Instant::now();
    machine.handle(Event::Connected, now);
    machine.handle(Event::Reply(Reply::Success), now);
    machine.handle(Event::Show("ada".into()), now);
    let asks = Reply::Message {
        kind: Kind::Secret,
        text: "Password: ".into(),
    };
    machine.handle(Event::Reply(asks), now);
    machine.handle(Event::Submit, now);
    let actions = machine.handle(Event::Reply(Reply::Success), now);
    assert_eq!(actions, [Action::Forget, Action::Start]);
    for _ in 0..400 {
        now += Duration::from_secs(1);
        assert!(!machine.awaiting());
        assert_eq!(machine.handle(Event::Workers(Workers::Gone), now), []);
    }
    machine.handle(Event::Reply(Reply::Success), now);
    now += GIVE_UP;
    assert_eq!(machine.handle(Event::Tick, now), []);
}

/// As `pam_nologin` does ahead of the password.
#[test]
fn a_stack_that_refuses_before_asking_is_not_asked_for_ever() {
    let mut machine = Machine::new().0;
    let now = Instant::now();
    machine.handle(Event::Connected, now);
    machine.handle(Event::Reply(Reply::Success), now);
    machine.handle(Event::Show("ada".into()), now);
    // Typed before greetd has answered.
    machine.handle(Event::Submit, now);
    let mut creates = 0;
    let mut reply = refused();
    for _ in 0..20 {
        let actions = machine.handle(Event::Reply(reply.clone()), now);
        reply = match actions.last() {
            Some(Action::Create(_)) => {
                creates += 1;
                refused()
            }
            Some(Action::Cancel) => Reply::Success,
            _ => break,
        };
    }
    assert_eq!(creates, 1);
    assert!(!machine.view().checking);
    assert!(machine.view().error.is_some());
}
