//! The machine against fake helpers and a clock that only moves when told.

use std::collections::HashMap;

use super::*;

const LIMITS: Limits = Limits {
    fingerprint: 5,
    face: 2,
};

/// Carries out the machine's actions on pretend helpers.
struct Rig {
    machine: Machine,
    start: Instant,
    now: Instant,
    running: HashMap<&'static str, u64>,
    started: Vec<Factor>,
    log: Vec<Action>,
}

fn key(factor: Factor) -> &'static str {
    match factor {
        Factor::Password => "password",
        Factor::Fingerprint => "fingerprint",
        Factor::Face => "face",
    }
}

impl Rig {
    fn new(lid_closed: bool) -> Self {
        let start = Instant::now();
        let (machine, actions) = Machine::new(LIMITS, lid_closed, start);
        let mut rig = Self {
            machine,
            start,
            now: start,
            running: HashMap::new(),
            started: Vec::new(),
            log: Vec::new(),
        };
        rig.carry_out(&actions);
        rig
    }

    /// Both biometric factors can work.
    fn equipped() -> Self {
        let mut rig = Self::new(false);
        rig.send(Event::Probed(Factor::Fingerprint, true));
        rig.send(Event::Probed(Factor::Face, true));
        rig
    }

    fn carry_out(&mut self, actions: &[Action]) {
        for action in actions {
            match *action {
                Action::Start(factor, run) => {
                    assert!(
                        self.running.insert(key(factor), run).is_none(),
                        "a second helper for {factor:?}"
                    );
                    self.started.push(factor);
                }
                Action::Stop(factor) => {
                    assert!(
                        self.running.remove(key(factor)).is_some(),
                        "stopped {factor:?}, which was not running"
                    );
                }
                _ => {}
            }
            self.log.push(action.clone());
        }
    }

    fn send(&mut self, event: Event) -> Vec<Action> {
        let actions = self.machine.handle(event, self.now);
        self.carry_out(&actions);
        actions
    }

    fn wait(&mut self, seconds: u64) {
        let end = self.now + Duration::from_secs(seconds);
        while let Some(deadline) = self.machine.next_deadline().filter(|&at| at <= end) {
            self.now = deadline.max(self.now);
            self.send(Event::Tick);
        }
        self.now = end;
    }

    fn is_running(&self, factor: Factor) -> bool {
        self.running.contains_key(key(factor))
    }

    fn run(&self, factor: Factor) -> u64 {
        self.running[key(factor)]
    }

    fn says(&mut self, factor: Factor, message: FromHelper) -> Vec<Action> {
        let run = self.run(factor);
        self.send(Event::Helper(factor, run, Some(message)))
    }

    fn info(&mut self, factor: Factor, text: &str) -> Vec<Action> {
        self.says(factor, FromHelper::Info(text.into()))
    }

    fn prompt(&mut self, factor: Factor, visible: bool, text: &str) -> Vec<Action> {
        self.says(
            factor,
            FromHelper::Prompt {
                visible,
                text: text.into(),
            },
        )
    }

    /// The helper answers and exits.
    fn result(&mut self, factor: Factor, code: i32) -> Vec<Action> {
        let run = self.run(factor);
        let actions = self.machine.handle(
            Event::Helper(factor, run, Some(FromHelper::Result(code))),
            self.now,
        );
        // A helper that has answered is gone by itself.
        if self.running.get(key(factor)) == Some(&run) && !actions.contains(&Action::Stop(factor)) {
            self.running.remove(key(factor));
        }
        self.carry_out(&actions);
        self.send(Event::Helper(factor, run, None));
        actions
    }

    fn crash(&mut self, factor: Factor) {
        let run = self.running.remove(key(factor)).expect("running");
        self.send(Event::Helper(factor, run, None));
    }

    /// The first input after the settle time: what starts the camera.
    fn arrive(&mut self) {
        self.wait(SETTLE.as_secs() + 1);
        self.send(Event::Activity);
    }

    fn unlocks(&self) -> usize {
        self.log.iter().filter(|a| **a == Action::Unlock).count()
    }

    /// One finger that does not match, as `pam_fprintd` with `max-tries=1`
    /// reports it.
    fn wrong_finger(&mut self) {
        self.info(Factor::Fingerprint, "Failed to match fingerprint");
        if self.is_running(Factor::Fingerprint) {
            self.result(Factor::Fingerprint, pam::MAXTRIES);
        }
    }

    fn finger_text(&self) -> String {
        self.machine.view().fingerprint.expect("offered").text
    }

    fn face_text(&self) -> String {
        self.machine.view().face.expect("offered").text
    }
}

#[test]
fn only_what_can_work_is_offered() {
    let mut rig = Rig::new(false);
    assert_eq!(
        rig.log,
        [
            Action::Probe(Factor::Fingerprint),
            Action::Probe(Factor::Face)
        ]
    );
    rig.send(Event::Probed(Factor::Fingerprint, false));
    rig.send(Event::Probed(Factor::Face, false));
    rig.arrive();
    assert!(rig.started.is_empty());
    let view = rig.machine.view();
    assert_eq!((view.fingerprint, view.face), (None, None));
}

#[test]
fn the_password_unlocks() {
    let mut rig = Rig::new(false);
    rig.send(Event::Submit);
    let actions = rig.prompt(Factor::Password, false, "Password: ");
    assert_eq!(actions, [Action::SendPassword]);
    rig.result(Factor::Password, pam::SUCCESS);
    assert_eq!(rig.unlocks(), 1);
    assert!(rig.running.is_empty());
}

#[test]
fn a_finger_unlocks_and_ends_the_others() {
    let mut rig = Rig::equipped();
    rig.arrive();
    rig.send(Event::Submit);
    assert_eq!(rig.running.len(), 3);
    let actions = rig.result(Factor::Fingerprint, pam::SUCCESS);
    assert!(actions.contains(&Action::Stop(Factor::Password)));
    assert!(actions.contains(&Action::Stop(Factor::Face)));
    assert!(actions.contains(&Action::ClearEntry));
    assert_eq!(rig.unlocks(), 1);
    assert!(rig.running.is_empty());
}

#[test]
fn a_face_unlocks_and_ends_the_others() {
    let mut rig = Rig::equipped();
    rig.arrive();
    let actions = rig.result(Factor::Face, pam::SUCCESS);
    assert!(actions.contains(&Action::Stop(Factor::Fingerprint)));
    assert_eq!(rig.unlocks(), 1);
    assert!(rig.running.is_empty());
}

#[test]
fn the_password_cancels_the_biometrics_only_when_it_is_right() {
    let mut rig = Rig::equipped();
    rig.arrive();
    rig.send(Event::Submit);
    assert!(rig.is_running(Factor::Fingerprint) && rig.is_running(Factor::Face));
    rig.prompt(Factor::Password, false, "Password: ");
    let actions = rig.result(Factor::Password, pam::AUTH_ERR);
    assert!(actions.contains(&Action::Shake(Factor::Password)));
    assert!(actions.contains(&Action::ClearEntry));
    assert!(rig.is_running(Factor::Fingerprint) && rig.is_running(Factor::Face));
    assert!(rig.machine.view().password.message.is_some());
    assert_eq!(rig.unlocks(), 0);

    rig.send(Event::Submit);
    rig.prompt(Factor::Password, false, "Password: ");
    rig.result(Factor::Password, pam::SUCCESS);
    assert_eq!(rig.unlocks(), 1);
    assert!(rig.running.is_empty());
}

#[test]
fn pam_messages_about_a_lockout_are_shown() {
    let mut rig = Rig::new(false);
    rig.send(Event::Submit);
    rig.info(
        Factor::Password,
        "The account is locked due to 3 failed logins.",
    );
    rig.info(Factor::Password, "(10 minutes left to unlock)");
    rig.prompt(Factor::Password, false, "Password: ");
    rig.result(Factor::Password, pam::AUTH_ERR);
    assert_eq!(
        rig.machine.view().password.message.as_deref(),
        Some("The account is locked due to 3 failed logins.\n(10 minutes left to unlock)")
    );
}

#[test]
fn a_second_question_goes_to_the_person() {
    let mut rig = Rig::new(false);
    rig.send(Event::Submit);
    rig.prompt(Factor::Password, false, "Password: ");
    let actions = rig.prompt(Factor::Password, true, "Verification code: ");
    assert_eq!(actions, [Action::ClearEntry]);
    assert_eq!(
        rig.machine.view().password.prompt,
        Some(("Verification code:".into(), true))
    );
    assert_eq!(rig.send(Event::Submit), [Action::SendPassword]);
    rig.result(Factor::Password, pam::SUCCESS);
    assert_eq!(rig.unlocks(), 1);
}

#[test]
fn one_password_check_at_a_time_and_it_cannot_hang() {
    let mut rig = Rig::new(false);
    rig.send(Event::Submit);
    assert!(rig.send(Event::Submit).is_empty());
    rig.wait(121);
    assert!(rig.running.is_empty());
    assert!(!rig.machine.view().password.checking);
    assert!(rig.machine.view().password.message.is_some());
}

#[test]
fn a_password_helper_that_dies_does_not_unlock() {
    let mut rig = Rig::new(false);
    rig.send(Event::Submit);
    rig.crash(Factor::Password);
    assert_eq!(rig.unlocks(), 0);
    assert!(rig.machine.view().password.message.is_some());
}

#[test]
fn success_from_an_earlier_run_is_ignored() {
    let mut rig = Rig::equipped();
    let old = rig.run(Factor::Fingerprint);
    rig.send(Event::Suspending);
    rig.send(Event::Resumed);
    rig.wait(2);
    rig.send(Event::Probed(Factor::Fingerprint, true));
    assert_ne!(rig.run(Factor::Fingerprint), old);
    let success = Some(FromHelper::Result(pam::SUCCESS));
    assert!(
        rig.send(Event::Helper(Factor::Fingerprint, old, success.clone()))
            .is_empty()
    );
    assert!(
        rig.send(Event::Helper(Factor::Password, 99, success.clone()))
            .is_empty()
    );
    assert!(
        rig.send(Event::Helper(Factor::Face, 99, success))
            .is_empty()
    );
    assert_eq!(rig.unlocks(), 0);
}

#[test]
fn only_pam_success_unlocks() {
    for code in (1..32).chain([-1]) {
        let mut rig = Rig::equipped();
        rig.arrive();
        rig.send(Event::Submit);
        for factor in Factor::ALL {
            if rig.is_running(factor) {
                rig.result(factor, code);
            }
        }
        assert_eq!(rig.unlocks(), 0, "code {code}");
    }
    // Nor do messages that sound like it.
    let mut rig = Rig::equipped();
    rig.arrive();
    rig.info(Factor::Face, "Face Verified.");
    rig.info(Factor::Fingerprint, "Verification successful");
    assert_eq!(rig.unlocks(), 0);
}

#[test]
fn the_reader_starts_at_once_and_shows_what_it_says() {
    let mut rig = Rig::equipped();
    assert_eq!(rig.started, [Factor::Fingerprint]);
    rig.info(
        Factor::Fingerprint,
        "Place your finger on the fingerprint reader",
    );
    assert_eq!(rig.machine.view().fingerprint.unwrap().look, Look::Ready);
    rig.says(
        Factor::Fingerprint,
        FromHelper::Error("Swipe was too short, try again".into()),
    );
    let shown = rig.machine.view().fingerprint.unwrap();
    assert_eq!(
        (shown.look, shown.text.as_str()),
        (Look::Retry, "Swipe was too short, try again")
    );
}

#[test]
fn wrong_fingers_shake_restart_and_stop_at_the_cap() {
    let mut rig = Rig::equipped();
    for attempt in 1..5 {
        rig.wrong_finger();
        assert_eq!(rig.finger_text(), "Fingerprint not recognized", "{attempt}");
        rig.wait(2);
        rig.send(Event::Probed(Factor::Fingerprint, true));
        assert!(rig.is_running(Factor::Fingerprint));
    }
    rig.wrong_finger();
    assert_eq!(rig.finger_text(), "Use your password");
    assert!(!rig.is_running(Factor::Fingerprint));
    let shakes = rig
        .log
        .iter()
        .filter(|a| **a == Action::Shake(Factor::Fingerprint))
        .count();
    assert_eq!(shakes, 5);
    // It stays stopped, whatever the probes say, and the password still works.
    rig.wait(600);
    rig.send(Event::Probed(Factor::Fingerprint, true));
    assert!(!rig.is_running(Factor::Fingerprint));
    rig.send(Event::Submit);
    rig.result(Factor::Password, pam::SUCCESS);
    assert_eq!(rig.unlocks(), 1);
}

#[test]
fn running_out_of_tries_without_a_message_still_counts() {
    let mut rig = Rig::equipped();
    for _ in 0..5 {
        rig.result(Factor::Fingerprint, pam::MAXTRIES);
        rig.wait(2);
        rig.send(Event::Probed(Factor::Fingerprint, true));
    }
    assert_eq!(rig.finger_text(), "Use your password");
    assert!(!rig.is_running(Factor::Fingerprint));
}

#[test]
fn a_timeout_is_not_a_failure() {
    let mut rig = Rig::equipped();
    for _ in 0..20 {
        rig.info(Factor::Fingerprint, "Verification timed out");
        rig.result(Factor::Fingerprint, pam::AUTHINFO_UNAVAIL);
        rig.wait(2);
        rig.send(Event::Probed(Factor::Fingerprint, true));
        assert!(rig.is_running(Factor::Fingerprint));
    }
}

#[test]
fn the_reader_comes_back_after_resume_or_when_plugged_in() {
    for plugged in [false, true] {
        let mut rig = Rig::equipped();
        for _ in 0..5 {
            rig.wrong_finger();
            rig.wait(2);
            rig.send(Event::Probed(Factor::Fingerprint, true));
        }
        assert!(!rig.is_running(Factor::Fingerprint));
        if plugged {
            rig.send(Event::Probed(Factor::Fingerprint, false));
            assert_eq!(rig.machine.view().fingerprint, None);
        } else {
            rig.send(Event::Suspending);
            rig.send(Event::Resumed);
            rig.wait(2);
        }
        rig.send(Event::Probed(Factor::Fingerprint, true));
        assert!(rig.is_running(Factor::Fingerprint), "plugged: {plugged}");
        // With a whole set of tries.
        rig.wrong_finger();
        assert_eq!(rig.finger_text(), "Fingerprint not recognized");
    }
}

#[test]
fn a_reader_that_vanishes_mid_scan_is_let_go() {
    let mut rig = Rig::equipped();
    let actions = rig.send(Event::Probed(Factor::Fingerprint, false));
    assert_eq!(actions, [Action::Stop(Factor::Fingerprint)]);
    assert_eq!(rig.machine.view().fingerprint, None);
    rig.wait(600);
    assert_eq!(rig.started, [Factor::Fingerprint]);
    rig.send(Event::Probed(Factor::Fingerprint, true));
    assert!(rig.is_running(Factor::Fingerprint));
}

#[test]
fn a_failing_reader_is_backed_off_and_then_left_alone() {
    let mut rig = Rig::equipped();
    let mut waits = Vec::new();
    while rig.is_running(Factor::Fingerprint) {
        rig.result(Factor::Fingerprint, pam::AUTHINFO_UNAVAIL);
        let before = rig.now;
        let Some(deadline) = rig.machine.next_deadline() else {
            break;
        };
        waits.push((deadline - before).as_secs());
        rig.wait((deadline - before).as_secs());
        rig.send(Event::Probed(Factor::Fingerprint, true));
    }
    assert_eq!(waits, [1, 2, 4, 8]);
    assert_eq!(rig.finger_text(), "Fingerprint unavailable");
    assert_eq!(rig.started.len(), 5);
}

#[test]
fn a_crashing_or_failing_to_start_helper_is_capped() {
    let mut rig = Rig::equipped();
    for _ in 0..10 {
        if rig.is_running(Factor::Fingerprint) {
            rig.crash(Factor::Fingerprint);
        }
        rig.wait(20);
        rig.send(Event::Probed(Factor::Fingerprint, true));
    }
    assert_eq!(rig.started.len(), 5);

    let mut rig = Rig::equipped();
    let run = rig.running.remove("fingerprint").unwrap();
    rig.send(Event::StartFailed(Factor::Fingerprint, run));
    assert!(rig.machine.next_deadline().is_some());
}

#[test]
fn a_hung_reader_helper_is_killed() {
    let mut rig = Rig::equipped();
    rig.wait(331);
    assert!(!rig.is_running(Factor::Fingerprint));
    assert!(rig.log.contains(&Action::Stop(Factor::Fingerprint)));
}

#[test]
fn a_manual_lock_does_not_look_until_there_is_new_input() {
    let mut rig = Rig::equipped();
    rig.wait(600);
    assert!(!rig.is_running(Factor::Face));

    // The person who locked it, still at the desk.
    let mut rig = Rig::equipped();
    for _ in 0..10 {
        rig.wait(1);
        rig.send(Event::Activity);
    }
    assert!(!rig.is_running(Factor::Face), "input without a pause");
    rig.wait(4);
    rig.send(Event::Activity);
    assert!(rig.is_running(Factor::Face));
}

#[test]
fn resume_and_a_waking_display_look_at_once() {
    let mut rig = Rig::equipped();
    rig.send(Event::DisplayWoke);
    assert!(rig.is_running(Factor::Face));

    let mut rig = Rig::equipped();
    rig.send(Event::Suspending);
    rig.send(Event::Resumed);
    rig.wait(2);
    assert!(
        !rig.is_running(Factor::Face),
        "not before the daemon is asked"
    );
    rig.send(Event::Probed(Factor::Face, true));
    assert!(rig.is_running(Factor::Face));
}

#[test]
fn a_camera_found_long_after_a_wake_is_not_used() {
    let mut rig = Rig::new(false);
    rig.send(Event::DisplayWoke);
    rig.wait(60);
    rig.send(Event::Probed(Factor::Face, true));
    assert!(!rig.is_running(Factor::Face));
}

#[test]
fn no_looking_with_the_lid_closed() {
    let mut rig = Rig::new(true);
    rig.send(Event::Probed(Factor::Face, true));
    rig.send(Event::DisplayWoke);
    rig.arrive();
    assert!(!rig.is_running(Factor::Face));
    rig.send(Event::Lid { closed: false });
    assert!(!rig.is_running(Factor::Face));
    rig.send(Event::Activity);
    assert!(rig.is_running(Factor::Face));
    let actions = rig.send(Event::Lid { closed: true });
    assert_eq!(actions, [Action::Stop(Factor::Face)]);
}

#[test]
fn a_lid_heard_of_after_the_resume_still_looks() {
    let mut rig = Rig::equipped();
    rig.send(Event::Lid { closed: true });
    rig.send(Event::Suspending);
    rig.send(Event::Resumed);
    rig.wait(2);
    rig.send(Event::Probed(Factor::Face, true));
    assert!(!rig.is_running(Factor::Face));
    rig.send(Event::Lid { closed: false });
    assert!(rig.is_running(Factor::Face));
}

#[test]
fn a_resume_nobody_announced_starts_the_helpers_afresh() {
    let mut rig = Rig::equipped();
    let old = rig.run(Factor::Fingerprint);
    let actions = rig.send(Event::Resumed);
    assert!(actions.contains(&Action::Stop(Factor::Fingerprint)));
    rig.wait(2);
    rig.send(Event::Probed(Factor::Fingerprint, true));
    assert_ne!(rig.run(Factor::Fingerprint), old);
}

#[test]
fn faces_not_recognized_stop_at_the_cap_until_the_next_wake() {
    let mut rig = Rig::equipped();
    rig.arrive();
    rig.info(Factor::Face, "Face not recognized. Enter your password.");
    rig.result(Factor::Face, pam::AUTH_ERR);
    assert!(!rig.is_running(Factor::Face), "no loop without input");
    rig.wait(60);
    assert!(!rig.is_running(Factor::Face));
    rig.send(Event::Activity);
    rig.result(Factor::Face, pam::AUTH_ERR);
    assert_eq!(rig.face_text(), "Use your password");
    rig.wait(60);
    rig.send(Event::Activity);
    assert!(!rig.is_running(Factor::Face));
    rig.send(Event::DisplayWoke);
    assert!(rig.is_running(Factor::Face));
}

#[test]
fn dark_or_nobody_there_is_retried_once() {
    for text in [
        "Too dark for face authentication. Enter your password.",
        "Face not detected. Enter your password.",
    ] {
        let mut rig = Rig::equipped();
        rig.arrive();
        rig.info(Factor::Face, text);
        rig.result(Factor::Face, pam::AUTHINFO_UNAVAIL);
        rig.wait(5);
        rig.send(Event::Activity);
        assert!(rig.is_running(Factor::Face), "{text}");
        rig.info(Factor::Face, text);
        rig.result(Factor::Face, pam::AUTHINFO_UNAVAIL);
        rig.wait(5);
        rig.send(Event::Activity);
        assert!(!rig.is_running(Factor::Face), "{text}");
    }
}

#[test]
fn a_timeout_or_an_unavailable_camera_is_not_retried() {
    for text in [
        "Face authentication timed out. Enter your password.",
        "Face authentication unavailable. Enter your password.",
    ] {
        let mut rig = Rig::equipped();
        rig.arrive();
        rig.info(Factor::Face, text);
        rig.result(Factor::Face, pam::AUTHINFO_UNAVAIL);
        rig.wait(5);
        rig.send(Event::Activity);
        assert!(!rig.is_running(Factor::Face), "{text}");
    }
}

#[test]
fn unknown_words_from_gaze_are_shown_as_they_are() {
    let mut rig = Rig::equipped();
    rig.arrive();
    rig.info(Factor::Face, "Something Gaze says in a later version");
    assert_eq!(rig.face_text(), "Something Gaze says in a later version");
    assert_eq!(rig.unlocks(), 0);
    let actions = rig.prompt(Factor::Face, true, "A question nobody knows");
    assert!(actions.is_empty());
    assert!(!rig.machine.view().confirm);
    assert!(rig.send(Event::Confirm).is_empty());
    rig.wait(46);
    assert!(!rig.is_running(Factor::Face));
}

#[test]
fn gaze_confirmation_waits_for_the_person() {
    for (prompt, answer) in [
        ("Face Verified. Type 'yes' to confirm.", "yes"),
        ("Face Verified. Press Enter to confirm.", ""),
    ] {
        let mut rig = Rig::equipped();
        rig.arrive();
        let actions = rig.prompt(Factor::Face, true, prompt);
        assert!(actions.is_empty(), "nothing is confirmed by itself");
        assert!(rig.machine.view().confirm);
        rig.wait(10);
        assert_eq!(rig.send(Event::Confirm), [Action::SendConfirmation(answer)]);
        assert!(rig.send(Event::Confirm).is_empty(), "once");
        assert_eq!(rig.unlocks(), 0, "PAM has not said yet");
        rig.result(Factor::Face, pam::SUCCESS);
        assert_eq!(rig.unlocks(), 1);
    }
}

#[test]
fn a_crashing_camera_helper_is_capped() {
    let mut rig = Rig::equipped();
    rig.arrive();
    for _ in 0..10 {
        if rig.is_running(Factor::Face) {
            rig.crash(Factor::Face);
        }
        rig.wait(5);
        rig.send(Event::Activity);
    }
    assert_eq!(
        rig.started.iter().filter(|&&f| f == Factor::Face).count(),
        3
    );
    rig.send(Event::DisplayWoke);
    assert!(!rig.is_running(Factor::Face), "until the next suspend");
}

#[test]
fn going_to_sleep_stops_everything_and_nothing_starts() {
    let mut rig = Rig::equipped();
    rig.arrive();
    rig.send(Event::Submit);
    let actions = rig.send(Event::Suspending);
    for factor in Factor::ALL {
        assert!(actions.contains(&Action::Stop(factor)), "{factor:?}");
    }
    assert!(rig.running.is_empty());
    assert_eq!(rig.machine.next_deadline(), None);
    for event in [
        Event::Probed(Factor::Fingerprint, true),
        Event::Probed(Factor::Face, true),
        Event::DisplayWoke,
        Event::Activity,
        Event::Submit,
        Event::Tick,
    ] {
        assert!(rig.send(event.clone()).is_empty(), "{event:?}");
    }
}

#[test]
fn a_request_to_unlock_unlocks_once_and_ends_everything() {
    for suspended in [false, true] {
        let mut rig = Rig::equipped();
        rig.arrive();
        if suspended {
            rig.send(Event::Suspending);
        }
        rig.send(Event::UnlockRequested);
        assert_eq!(rig.unlocks(), 1);
        assert!(rig.running.is_empty());
        assert!(rig.send(Event::UnlockRequested).is_empty());
        assert!(rig.send(Event::Submit).is_empty());
        assert!(
            rig.send(Event::Probed(Factor::Fingerprint, true))
                .is_empty()
        );
        assert_eq!(rig.start.cmp(&rig.now), std::cmp::Ordering::Less);
    }
}
