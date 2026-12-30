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

/// A machine that has asked an unpatched niri for a capture.
fn asked(mode: CaptureMode, now: Instant) -> Machine {
    asking(mode, false, now)
}

fn asking(mode: CaptureMode, answers: bool, now: Instant) -> Machine {
    let mut machine = Machine::default();
    let job = job(1, mode, 0);
    assert_eq!(
        machine.start(job.clone(), now),
        [Effect::Shoot(job.clone())]
    );
    assert!(
        machine
            .shooting(job, target("/s/a.png"), answers, now)
            .is_empty()
    );
    machine
}

#[test]
fn a_picture_that_arrives_is_a_success() {
    let now = Instant::now();
    let mut machine = asked(CaptureMode::Screen, now);
    let done = machine.captured(Some("/s/a.png"), now);
    assert_eq!(outcomes(&done), [(1, Outcome::File)]);
    assert_eq!(machine.deadline(now), None);
    assert!(machine.captured(Some("/s/a.png"), now).is_empty());
}

#[test]
fn someone_elses_picture_is_not_ours() {
    let now = Instant::now();
    let mut machine = asked(CaptureMode::Screen, now);
    assert!(machine.captured(Some("/elsewhere.png"), now).is_empty());
    assert_eq!(machine.targets().count(), 1);
    // One without a file, and then ours.
    assert!(machine.captured(None, now).is_empty());
    let done = machine.captured(Some("/s/a.png"), after(now, 1));
    assert_eq!(outcomes(&done), [(1, Outcome::File)]);
}

#[test]
fn no_file_and_no_answer_are_told_apart() {
    let now = Instant::now();
    let mut machine = asked(CaptureMode::Window, now);
    machine.captured(None, now);
    assert_eq!(machine.deadline(now), Some(after(now, 1)));
    assert_eq!(
        outcomes(&machine.tick(after(now, 1))),
        [(1, Outcome::NoFile)]
    );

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
    assert!(machine.choosing(1) && !machine.choosing(2) && machine.picker_up());
    assert!(machine.tick(after(now, 100)).is_empty());
    machine.picker_gone(after(now, 100));
    assert!(!machine.picker_up());
    // Told again, which changes nothing.
    machine.picker_gone(after(now, 102));
    assert!(machine.tick(after(now, 102)).is_empty());
    assert_eq!(
        outcomes(&machine.tick(after(now, 103))),
        [(1, Outcome::Canceled)]
    );
}

#[test]
fn a_picture_right_after_the_picker_is_taken() {
    let now = Instant::now();
    let mut machine = asked(CaptureMode::Region, now);
    machine.picker_gone(after(now, 5));
    let done = machine.captured(Some("/s/a.png"), after(now, 6));
    assert_eq!(outcomes(&done), [(1, Outcome::File)]);
}

#[test]
fn a_picker_that_only_copied_is_not_a_canceled_one() {
    let now = Instant::now();
    let ms = |ms| now + Duration::from_millis(ms);
    // The word of the picture and that of the picker come in either order.
    for (unsaved, gone, end) in [(5000, 5100, 6100), (5100, 5000, 6100)] {
        let mut machine = asked(CaptureMode::Region, now);
        if unsaved < gone {
            machine.captured(None, ms(unsaved));
            machine.picker_gone(ms(gone));
        } else {
            machine.picker_gone(ms(gone));
            machine.captured(None, ms(unsaved));
        }
        assert!(machine.tick(ms(end - 1)).is_empty());
        assert_eq!(outcomes(&machine.tick(ms(end))), [(1, Outcome::NoFile)]);
    }
    // Someone else's, long before the picker went.
    let mut machine = asked(CaptureMode::Region, now);
    machine.captured(None, ms(5000));
    assert!(machine.tick(ms(9000)).is_empty());
    machine.picker_gone(ms(10_000));
    assert_eq!(
        outcomes(&machine.tick(ms(13_000))),
        [(1, Outcome::Canceled)]
    );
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
fn a_second_region_capture_takes_the_pickers_place() {
    let now = Instant::now();
    let mut machine = asked(CaptureMode::Region, now);
    let second = job(2, CaptureMode::Region, 0);
    let done = machine.shooting(second, target("/s/b.png"), false, now);
    assert_eq!(outcomes(&done), [(1, Outcome::Canceled)]);
    assert_eq!(machine.targets().count(), 2);
    // niri's picker was still the first one, and saves where that one said.
    let done = machine.captured(Some("/s/a.png"), now);
    assert!(matches!(
        &done[..],
        [Effect::Done(job, at, Outcome::File)]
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

/// A machine waiting for a patched niri to answer for the capture 1.
fn answering(mode: CaptureMode, now: Instant) -> Machine {
    asking(mode, true, now)
}

fn saved(path: &str) -> ShotResult {
    ShotResult::Saved { path: path.into() }
}

#[test]
fn an_answered_capture_goes_by_niris_answer_alone() {
    let now = Instant::now();
    let mut machine = answering(CaptureMode::Screen, now);
    // Events say nothing about it, with a file or without.
    assert!(machine.captured(Some("/s/a.png"), now).is_empty());
    assert!(machine.captured(None, now).is_empty());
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
        let mut machine = answering(CaptureMode::Region, now);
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
    let mut machine = answering(CaptureMode::Region, now);
    let second = job(2, CaptureMode::Region, 0);
    let effects = machine.shooting(second, target("/s/b.png"), true, now);
    assert!(effects.is_empty(), "niri has not said whether it is up");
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
    let mut machine = answering(CaptureMode::Region, now);
    machine.shooting(
        job(2, CaptureMode::Region, 0),
        target("/s/b.png"),
        true,
        now,
    );
    let done = machine.result(1, &saved("/s/a.png"));
    assert_eq!(outcomes(&done), [(1, Outcome::File)]);
    let done = machine.result(2, &saved("/s/b.png"));
    assert_eq!(outcomes(&done), [(2, Outcome::File)]);
}

#[test]
fn a_picker_that_someone_else_has_up_is_a_failure() {
    let now = Instant::now();
    let mut machine = answering(CaptureMode::Region, now);
    let done = machine.result(1, &picker_was_up());
    assert!(matches!(&outcomes(&done)[..], [(1, Outcome::Failed(_))]));
}

#[test]
fn an_unanswered_request_still_ends() {
    let now = Instant::now();
    let mut machine = answering(CaptureMode::Window, now);
    let done = machine.tick(after(now, 10));
    assert!(matches!(&outcomes(&done)[..], [(1, Outcome::Failed(_))]));
    assert!(machine.result(1, &saved("/s/a.png")).is_empty());

    let mut machine = answering(CaptureMode::Screen, now);
    let done = machine.refused(1, "gone".into());
    assert_eq!(outcomes(&done), [(1, Outcome::Failed("gone".into()))]);
}
