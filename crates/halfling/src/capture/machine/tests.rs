//! The machine, with the test playing niri and the clock.

use super::*;

fn job(ticket: u64, mode: CaptureMode, delay: u32) -> Job {
    Job {
        ticket,
        take: Take {
            mode,
            delay,
            pointer: false,
            save: true,
            copy: true,
        },
        window: None,
        output: None,
    }
}

fn target(path: &str) -> Target {
    Target {
        path: Some(path.into()),
        temporary: false,
    }
}

fn after(now: Instant, seconds: u64) -> Instant {
    now + Duration::from_secs(seconds)
}

fn outcomes(effects: &[Effect]) -> Vec<(u64, Outcome)> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Done(job, _, outcome) => Some((job.ticket, outcome.clone())),
            _ => None,
        })
        .collect()
}

/// A machine that has asked niri for a capture, a window having had the
/// keyboard.
fn asked(mode: CaptureMode, now: Instant) -> Machine {
    let mut machine = Machine::default();
    let job = job(1, mode, 0);
    assert_eq!(
        machine.start(job.clone(), now),
        [Effect::Shoot(job.clone())]
    );
    assert!(
        machine
            .shooting(job, target("/s/a.png"), Some(7), now)
            .is_empty()
    );
    machine
}

#[test]
fn a_picture_that_arrives_is_a_success() {
    let now = Instant::now();
    let mut machine = asked(CaptureMode::Screen, now);
    let done = machine.captured(Some("/s/a.png"));
    assert_eq!(outcomes(&done), [(1, Outcome::File("/s/a.png".into()))]);
    assert_eq!(machine.deadline(now), None);
    assert!(machine.captured(Some("/s/a.png")).is_empty());
}

#[test]
fn someone_elses_picture_is_not_ours() {
    let now = Instant::now();
    let mut machine = asked(CaptureMode::Screen, now);
    assert!(machine.captured(Some("/elsewhere.png")).is_empty());
    assert_eq!(machine.targets().count(), 1);
}

#[test]
fn under_a_user_path_any_file_is_it() {
    let now = Instant::now();
    let mut machine = Machine::default();
    machine.shooting(job(1, CaptureMode::Screen, 0), Target::default(), None, now);
    let done = machine.captured(Some("/mine/b.png"));
    assert_eq!(outcomes(&done), [(1, Outcome::File("/mine/b.png".into()))]);
}

#[test]
fn no_file_and_no_answer_are_told_apart() {
    let now = Instant::now();
    let mut machine = asked(CaptureMode::Window, now);
    assert_eq!(outcomes(&machine.captured(None)), [(1, Outcome::NoFile)]);

    let mut machine = asked(CaptureMode::Window, now);
    assert!(machine.tick(after(now, 9)).is_empty());
    let done = machine.tick(after(now, 10));
    assert!(matches!(&outcomes(&done)[..], [(1, Outcome::Failed(_))]));

    let mut machine = asked(CaptureMode::Screen, now);
    let done = machine.refused(1, "no".into());
    assert_eq!(outcomes(&done), [(1, Outcome::Failed("no".into()))]);
}

#[test]
fn a_canceled_picker_is_silent() {
    let now = Instant::now();
    let mut machine = asked(CaptureMode::Region, now);
    // The picker takes the keyboard, and gives it back.
    machine.keyboard(None, after(now, 1));
    assert!(machine.tick(after(now, 100)).is_empty());
    machine.keyboard(Some(7), after(now, 100));
    assert!(machine.tick(after(now, 107)).is_empty());
    assert_eq!(
        outcomes(&machine.tick(after(now, 108))),
        [(1, Outcome::Canceled)]
    );
}

#[test]
fn a_picture_right_after_the_picker_is_taken() {
    let now = Instant::now();
    let mut machine = asked(CaptureMode::Region, now);
    machine.keyboard(None, now);
    machine.keyboard(Some(7), after(now, 5));
    let done = machine.captured(Some("/s/a.png"));
    assert_eq!(outcomes(&done), [(1, Outcome::File("/s/a.png".into()))]);
}

#[test]
fn a_toolbar_leaving_is_not_the_picker_leaving() {
    let now = Instant::now();
    let mut machine = Machine::default();
    // Asked while the toolbar still had the keyboard, as niri last said.
    machine.shooting(job(1, CaptureMode::Region, 0), target("/a"), None, now);
    machine.keyboard(None, now);
    machine.keyboard(Some(7), now);
    assert!(machine.tick(after(now, 60)).is_empty());
    machine.keyboard(None, after(now, 61));
    machine.keyboard(Some(7), after(now, 62));
    assert_eq!(
        outcomes(&machine.tick(after(now, 70))),
        [(1, Outcome::Canceled)]
    );
}

#[test]
fn a_picker_nothing_is_heard_of_is_given_up_on_in_the_end() {
    let now = Instant::now();
    let mut machine = Machine::default();
    machine.shooting(job(1, CaptureMode::Region, 0), target("/a"), None, now);
    assert!(machine.tick(after(now, 599)).is_empty());
    assert_eq!(
        outcomes(&machine.tick(after(now, 600))),
        [(1, Outcome::Canceled)]
    );
}

#[test]
fn a_second_region_capture_takes_the_pickers_place() {
    let now = Instant::now();
    let mut machine = asked(CaptureMode::Region, now);
    let second = job(2, CaptureMode::Region, 0);
    let done = machine.shooting(second, target("/s/b.png"), None, now);
    assert_eq!(outcomes(&done), [(1, Outcome::Canceled)]);
    assert_eq!(machine.targets().count(), 2);
    // niri's picker was still the first one, and saves where that one said.
    let done = machine.captured(Some("/s/a.png"));
    assert!(matches!(
        &done[..],
        [Effect::Done(job, at, Outcome::File(_))]
            if job.ticket == 2 && *at == target("/s/a.png")
    ));
}

#[test]
fn a_delay_counts_down_and_then_shoots() {
    let now = Instant::now();
    let mut machine = Machine::default();
    let job = job(1, CaptureMode::Screen, 3);
    assert_eq!(machine.start(job.clone(), now), [Effect::Countdown(3)]);
    assert_eq!(machine.deadline(now), Some(after(now, 1)));
    assert_eq!(machine.tick(after(now, 1)), [Effect::Countdown(2)]);
    assert_eq!(
        machine.tick(now + Duration::from_millis(2100)),
        [Effect::Countdown(1)]
    );
    assert_eq!(
        machine.tick(after(now, 3)),
        [Effect::HideCountdown, Effect::Shoot(job)]
    );
    assert!(!machine.counting());
}

#[test]
fn a_countdown_can_be_canceled_or_replaced() {
    let now = Instant::now();
    let mut machine = Machine::default();
    machine.start(job(1, CaptureMode::Screen, 5), now);
    let done = machine.cancel_countdown();
    assert_eq!(outcomes(&done), [(1, Outcome::Canceled)]);
    assert!(done.contains(&Effect::HideCountdown));
    assert!(machine.tick(after(now, 10)).is_empty());

    machine.start(job(2, CaptureMode::Screen, 5), now);
    let done = machine.start(job(3, CaptureMode::Window, 0), now);
    assert_eq!(outcomes(&done), [(2, Outcome::Canceled)]);
    assert!(matches!(done.last(), Some(Effect::Shoot(job)) if job.ticket == 3));
}

#[test]
fn locking_calls_everything_off() {
    let now = Instant::now();
    let mut machine = asked(CaptureMode::Region, now);
    machine.start(job(2, CaptureMode::Screen, 5), now);
    let done = machine.cancel_all();
    assert_eq!(
        outcomes(&done),
        [(2, Outcome::Canceled), (1, Outcome::Canceled)]
    );
    assert_eq!(machine.deadline(now), None);
}
