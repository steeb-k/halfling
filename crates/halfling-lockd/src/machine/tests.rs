//! The machine against a made-up logind and locker.

use super::*;

const LIMIT: Duration = Duration::from_millis(4500);
const LOOK: Duration = Duration::from_millis(100);

/// How the made-up locker answers a start.
#[derive(Debug, Clone, Copy)]
enum Locker {
    /// On screen after this long.
    Up(Duration),
    /// Ends at once.
    Fails,
}

/// logind and the session: the inhibitor, the locker and the clock.
struct World {
    machine: Machine,
    locker: Locker,
    seen: Seen,
    /// When the locker that is starting will be on screen.
    coming: Option<Instant>,
    start: Instant,
    now: Instant,
    inhibited: bool,
    starts: u32,
    released_after: Option<Duration>,
    gave_up: bool,
}

impl World {
    fn new(locker: Locker) -> Self {
        let now = Instant::now();
        Self {
            machine: Machine::new(LIMIT),
            locker,
            seen: Seen {
                locker: Status::Unlocked,
                shown: false,
                hint: false,
            },
            coming: None,
            start: now,
            now,
            inhibited: true,
            starts: 0,
            released_after: None,
            gave_up: false,
        }
    }

    fn locked(mut self) -> Self {
        self.seen.locker = Status::Locked;
        self.seen.shown = true;
        self
    }

    fn event(&mut self, event: Event) {
        for action in self.machine.handle(event, self.seen, self.now) {
            match action {
                Action::Start => {
                    self.starts += 1;
                    if let Locker::Up(after) = self.locker {
                        // Alive at once, on screen later.
                        self.seen.locker = Status::Locked;
                        self.coming = Some(self.now + after);
                    }
                }
                Action::Release => {
                    assert!(self.inhibited, "released twice");
                    self.inhibited = false;
                    self.released_after = Some(self.now - self.start);
                }
                Action::Inhibit => self.inhibited = true,
                Action::GaveUp => self.gave_up = true,
            }
        }
    }

    fn pass(&mut self, time: Duration) {
        let end = self.now + time;
        while self.now < end {
            self.now += LOOK;
            if self.coming.is_some_and(|at| self.now >= at) {
                self.coming = None;
                self.seen.shown = true;
            }
            self.event(Event::Tick);
        }
    }

    fn sleep(&mut self) {
        self.start = self.now;
        self.event(Event::Sleeping { lock: true });
    }
}

fn ms(ms: u64) -> Duration {
    Duration::from_millis(ms)
}

#[test]
fn sleep_waits_for_the_lock_screen() {
    let mut world = World::new(Locker::Up(ms(700)));
    world.sleep();
    assert!(world.inhibited);
    world.pass(ms(600));
    assert!(world.inhibited, "started is not shown");
    world.pass(ms(200));
    assert_eq!(world.released_after, Some(ms(700)));
    assert_eq!(world.starts, 1);
    assert!(!world.gave_up);
}

#[test]
fn a_locker_already_up_is_not_started_again() {
    let mut world = World::new(Locker::Fails).locked();
    world.sleep();
    assert_eq!(world.released_after, Some(ms(0)));
    assert_eq!(world.starts, 0);
}

#[test]
fn a_locker_still_coming_up_is_waited_for() {
    // The shell, or a `Lock` signal, started it a moment ago.
    let mut world = World::new(Locker::Fails);
    world.seen.locker = Status::Locked;
    world.sleep();
    assert_eq!(world.starts, 0);
    assert!(world.inhibited);
    world.seen.shown = true;
    world.pass(LOOK);
    assert!(!world.inhibited);
}

#[test]
fn a_locker_that_cannot_start_does_not_block_sleep() {
    let mut world = World::new(Locker::Fails);
    world.sleep();
    world.pass(ms(4400));
    assert!(world.inhibited);
    world.pass(ms(200));
    assert_eq!(world.released_after, Some(LIMIT));
    assert!(world.gave_up);
    assert_eq!(world.starts, TRIES);
    // And once more on the way back.
    world.event(Event::Resumed);
    assert_eq!(world.starts, TRIES + 1);
    assert!(world.inhibited);
}

#[test]
fn a_slow_locker_is_not_waited_for_past_the_limit() {
    let mut world = World::new(Locker::Up(ms(9000)));
    world.sleep();
    world.pass(ms(5000));
    assert_eq!(world.released_after, Some(LIMIT));
    assert!(world.gave_up);
    assert_eq!(world.starts, 1, "it is there, only slow");
    world.event(Event::Resumed);
    assert_eq!(world.starts, 1);
}

#[test]
fn without_lock_before_sleep_nothing_is_started_or_held() {
    let mut world = World::new(Locker::Up(ms(100)));
    world.event(Event::Sleeping { lock: false });
    assert_eq!(world.released_after, Some(ms(0)));
    world.pass(ms(5000));
    world.event(Event::Resumed);
    assert_eq!(world.starts, 0);
    assert!(world.inhibited);
}

#[test]
fn a_second_word_of_sleep_changes_nothing() {
    let mut world = World::new(Locker::Fails);
    world.sleep();
    world.pass(ms(3000));
    let starts = world.starts;
    world.event(Event::Sleeping { lock: true });
    assert_eq!(world.starts, starts);
    world.pass(ms(1600));
    assert_eq!(world.released_after, Some(LIMIT), "not started over");
}

#[test]
fn a_missed_wake_does_not_leave_the_next_sleep_unlocked() {
    let mut world = World::new(Locker::Up(ms(300)));
    world.sleep();
    world.pass(ms(500));
    assert_eq!(world.starts, 1);
    // No word of the wake; unlocked in the meantime.
    world.seen.locker = Status::Unlocked;
    world.seen.shown = false;
    world.inhibited = true;
    world.sleep();
    assert_eq!(world.starts, 2);
    assert!(world.inhibited);
    world.pass(ms(500));
    assert!(!world.inhibited);
}

#[test]
fn an_unlock_after_waking_stays_unlocked() {
    let mut world = World::new(Locker::Up(ms(300)));
    world.sleep();
    world.pass(ms(500));
    // Unlocked before word of the wake arrived.
    world.seen.locker = Status::Unlocked;
    world.seen.shown = false;
    world.event(Event::Resumed);
    assert_eq!(world.starts, 1);
    assert!(world.inhibited);
    // And the next sleep is as the first.
    world.sleep();
    assert!(world.inhibited);
    assert_eq!(world.starts, 2);
}

#[test]
fn another_locker_is_taken_on_logind_s_word_after_a_while() {
    let mut world = World::new(Locker::Fails);
    world.seen.hint = true;
    world.sleep();
    world.pass(ms(1900));
    assert!(world.inhibited, "halfling's own has its chance first");
    world.pass(ms(200));
    assert_eq!(world.released_after, Some(ms(2000)));
    assert!(!world.gave_up);
}

#[test]
fn logind_s_word_does_not_count_while_halfling_s_locker_is_coming() {
    let mut world = World::new(Locker::Up(ms(3000)));
    world.seen.hint = true;
    world.sleep();
    world.pass(ms(2500));
    assert!(world.inhibited);
    world.pass(ms(600));
    assert_eq!(world.released_after, Some(ms(3000)));
}

#[test]
fn a_lock_without_its_locker_is_covered_and_gets_one() {
    let mut world = World::new(Locker::Up(ms(500))).locked();
    world.seen.locker = Status::Abandoned;
    world.sleep();
    assert_eq!(world.released_after, Some(ms(0)));
    assert_eq!(world.starts, 1);
}

#[test]
fn a_dead_locker_is_replaced_and_backed_off() {
    let mut world = World::new(Locker::Fails).locked();
    world.seen.locker = Status::Abandoned;
    world.pass(ms(8000));
    // At 0, 1, 3 and 7 s.
    assert_eq!(world.starts, 4);
    assert!(world.inhibited);
}

#[test]
fn asking_locks_once() {
    let mut world = World::new(Locker::Up(ms(500)));
    world.event(Event::Asked);
    world.event(Event::Asked);
    assert_eq!(world.starts, 1);
    world.pass(ms(1000));
    world.event(Event::Asked);
    assert_eq!(world.starts, 1);
    assert!(world.inhibited, "locking does not let go of sleep");
    // Also for a session that lost its locker, at once.
    world.seen.locker = Status::Abandoned;
    world.event(Event::Asked);
    assert_eq!(world.starts, 2);
}

#[test]
fn the_shell_passing_on_what_the_daemon_heard_starts_one_locker() {
    let mut machine = Machine::new(LIMIT);
    let now = Instant::now();
    let unlocked = Seen {
        locker: Status::Unlocked,
        shown: false,
        hint: false,
    };
    let start = vec![Action::Start];
    // logind's `Lock`, then the shell; the locker is not to be seen yet.
    assert_eq!(machine.handle(Event::Asked, unlocked, now), start);
    assert!(
        machine
            .handle(Event::Asked, unlocked, now + ms(50))
            .is_empty()
    );
    // Asked again by a person.
    assert_eq!(machine.handle(Event::Asked, unlocked, now + ms(900)), start);
    // And while sleep waits for a lock.
    let later = now + ms(5000);
    let sleeping = Event::Sleeping { lock: true };
    assert_eq!(machine.handle(sleeping, unlocked, later), start);
    assert!(
        machine
            .handle(Event::Asked, unlocked, later + ms(5))
            .is_empty()
    );
}

#[test]
fn a_shell_that_is_gone_makes_no_difference() {
    // The machine never asks after it: nothing here depends on the shell.
    let mut world = World::new(Locker::Up(ms(1200)));
    world.sleep();
    world.pass(ms(1300));
    assert_eq!(world.released_after, Some(ms(1200)));
}
