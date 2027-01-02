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
            copy: None,
        },
        window: None,
        output: None,
    }
}

fn target(path: &str) -> Target {
    Target {
        path: path.into(),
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

/// A machine that has asked niri for the capture 1.
fn asked(mode: CaptureMode, now: Instant) -> Machine {
    let mut machine = Machine::default();
    let job = job(1, mode, 0);
    assert_eq!(
        machine.start(job.clone(), now),
        [Effect::Shoot(job.clone())]
    );
    machine.shooting(job, target("/s/a.png"), now);
    machine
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

fn saved(path: &str) -> ShotResult {
    ShotResult::Saved { path: path.into() }
}

#[test]
fn a_capture_goes_by_niris_answer() {
    let now = Instant::now();
    let mut machine = asked(CaptureMode::Screen, now);
    assert_eq!(machine.deadline(now), Some(after(now, 10)));
    let done = machine.result(1, &saved("/s/a.png"));
    assert_eq!(outcomes(&done), [(1, Outcome::File)]);
    assert!(machine.result(1, &saved("/s/a.png")).is_empty());

    for (result, outcome) in [
        (ShotResult::Canceled, Outcome::Canceled),
        (ShotResult::NotSaved, Outcome::NoFile),
        (
            ShotResult::Failed {
                message: "full".into(),
            },
            Outcome::Failed("full".into()),
        ),
    ] {
        let mut machine = asked(CaptureMode::Region, now);
        assert_eq!(outcomes(&machine.result(1, &result)), [(1, outcome)]);
        assert_eq!(machine.deadline(now), None);
    }
}

fn picker_was_up() -> ShotResult {
    ShotResult::Failed {
        message: "the screenshot UI is already open".into(),
    }
}

#[test]
fn a_second_region_capture_takes_over_a_picker_that_is_up() {
    let now = Instant::now();
    let mut machine = asked(CaptureMode::Region, now);
    let second = job(2, CaptureMode::Region, 0);
    machine.shooting(second, target("/s/b.png"), now);
    let effects = machine.result(2, &picker_was_up());
    assert_eq!(outcomes(&effects), [(1, Outcome::Canceled)]);
    assert_eq!(machine.paths(1), ["/s/b.png", "/s/a.png"]);
    let done = machine.result(1, &saved("/s/a.png"));
    let [Effect::Done(job, target, Outcome::File)] = &done[..] else {
        panic!("{done:?}");
    };
    assert_eq!((job.ticket, target.path.as_str()), (2, "/s/a.png"));
    assert_eq!(machine.deadline(now), None);
}

#[test]
fn a_region_capture_asked_while_the_last_is_still_written_is_its_own() {
    let now = Instant::now();
    let mut machine = asked(CaptureMode::Region, now);
    machine.shooting(job(2, CaptureMode::Region, 0), target("/s/b.png"), now);
    let done = machine.result(1, &saved("/s/a.png"));
    assert_eq!(outcomes(&done), [(1, Outcome::File)]);
    let done = machine.result(2, &saved("/s/b.png"));
    assert_eq!(outcomes(&done), [(2, Outcome::File)]);
}

#[test]
fn a_picker_that_someone_else_has_up_is_a_failure() {
    let now = Instant::now();
    let mut machine = asked(CaptureMode::Region, now);
    let done = machine.result(1, &picker_was_up());
    assert!(matches!(&outcomes(&done)[..], [(1, Outcome::Failed(_))]));
}

#[test]
fn a_picker_left_open_is_given_up_on_in_the_end() {
    let now = Instant::now();
    let mut machine = asked(CaptureMode::Region, now);
    assert!(machine.tick(after(now, 599)).is_empty());
    assert_eq!(
        outcomes(&machine.tick(after(now, 600))),
        [(1, Outcome::Canceled)]
    );
}

#[test]
fn an_unanswered_request_still_ends() {
    let now = Instant::now();
    let mut machine = asked(CaptureMode::Window, now);
    let done = machine.tick(after(now, 10));
    assert!(matches!(&outcomes(&done)[..], [(1, Outcome::Failed(_))]));
    assert!(machine.result(1, &saved("/s/a.png")).is_empty());

    let mut machine = asked(CaptureMode::Screen, now);
    let done = machine.refused(1, "gone".into());
    assert_eq!(outcomes(&done), [(1, Outcome::Failed("gone".into()))]);
}
