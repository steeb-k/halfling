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

/// How a made-up custom lock command does.
#[derive(Debug, Clone, Copy)]
enum Command {
    /// Fails after this long: at once for one that is not there.
    Fails(Duration),
    /// Neither ends nor locks.
    Hangs,
    /// The session is locked after this long, and logind told.
    Locks(Duration),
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
    /// The custom command, where one is configured.
    command: Option<Command>,
    /// The one that is running: its attempt, and since when.
    running: Option<(u64, Instant)>,
    customs: u32,
    fallbacks: Vec<(Why, Duration)>,
    told: u32,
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
            command: None,
            running: None,
            customs: 0,
            fallbacks: Vec::new(),
            told: 0,
        }
    }

    /// With a custom lock command; `locker` is what halfling's does.
    fn custom(command: Command, locker: Locker) -> Self {
        Self {
            command: Some(command),
            ..Self::new(locker)
        }
    }

    fn start_builtin(&mut self) {
        assert!(self.running.is_none(), "two lockers at once");
        self.starts += 1;
        if let Locker::Up(after) = self.locker {
            // Alive at once, on screen later.
            self.seen.locker = Status::Locked;
            self.coming = Some(self.now + after);
        }
    }

    fn ask(&mut self) {
        self.start = self.now;
        let custom = self.command.is_some();
        self.event(Event::Asked { custom });
    }

    fn locked(mut self) -> Self {
        self.seen.locker = Status::Locked;
        self.seen.shown = true;
        self
    }

    fn event(&mut self, event: Event) {
        for action in self.machine.handle(event, self.seen, self.now) {
            match action {
                Action::Start => self.start_builtin(),
                Action::StartCustom { id } => {
                    assert!(self.running.is_none(), "two lockers at once");
                    assert_ne!(self.seen.locker, Status::Locked, "beside halfling's");
                    self.customs += 1;
                    self.running = Some((id, self.now));
                }
                Action::Fallback { id, why } => {
                    // Killed, if it has not ended by itself.
                    assert!(self.running.take().is_none_or(|(running, _)| running == id));
                    self.fallbacks.push((why, self.now - self.start));
                    self.start_builtin();
                }
                Action::Tell => self.told += 1,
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
            if let Some((id, since)) = self.running {
                match self.command {
                    Some(Command::Fails(after)) if self.now >= since + after => {
                        self.running = None;
                        let hint = self.seen.hint;
                        self.event(Event::Failed { id, hint });
                    }
                    Some(Command::Locks(after)) if self.now >= since + after => {
                        self.seen.hint = true;
                    }
                    _ => {}
                }
            }
            self.event(Event::Tick);
        }
    }

    fn sleep(&mut self) {
        self.start = self.now;
        let custom = self.command.is_some();
        self.event(Event::Sleeping { lock: true, custom });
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
    world.event(Event::Sleeping {
        lock: false,
        custom: false,
    });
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
    world.event(Event::Sleeping {
        lock: true,
        custom: false,
    });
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
    world.event(Event::Asked { custom: false });
    world.event(Event::Asked { custom: false });
    assert_eq!(world.starts, 1);
    world.pass(ms(1000));
    world.event(Event::Asked { custom: false });
    assert_eq!(world.starts, 1);
    assert!(world.inhibited, "locking does not let go of sleep");
    // Also for a session that lost its locker, at once.
    world.seen.locker = Status::Abandoned;
    world.event(Event::Asked { custom: false });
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
    assert_eq!(
        machine.handle(Event::Asked { custom: false }, unlocked, now),
        start
    );
    assert!(
        machine
            .handle(Event::Asked { custom: false }, unlocked, now + ms(50))
            .is_empty()
    );
    // Asked again by a person.
    assert_eq!(
        machine.handle(Event::Asked { custom: false }, unlocked, now + ms(900)),
        start
    );
    // And while sleep waits for a lock.
    let later = now + ms(5000);
    let sleeping = Event::Sleeping {
        lock: true,
        custom: false,
    };
    assert_eq!(machine.handle(sleeping, unlocked, later), start);
    assert!(
        machine
            .handle(Event::Asked { custom: false }, unlocked, later + ms(5))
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

const UP: Locker = Locker::Up(Duration::from_millis(300));

#[test]
fn a_custom_command_that_is_missing_or_exits_at_once_is_replaced_at_once() {
    // The daemon hears of both as a failure within a moment.
    let mut world = World::custom(Command::Fails(ms(0)), UP);
    world.sleep();
    world.pass(ms(1000));
    assert_eq!(world.fallbacks, [(Why::Failed, LOOK)]);
    assert_eq!((world.customs, world.starts), (1, 1));
    assert_eq!(world.released_after, Some(ms(400)));
    assert_eq!(world.told, 1);
    assert!(!world.gave_up);

    // Asked by a person or by idling.
    let mut world = World::custom(Command::Fails(ms(0)), UP);
    world.ask();
    world.pass(ms(5000));
    assert_eq!(world.fallbacks, [(Why::Failed, LOOK)]);
    assert!(world.seen.shown);
    assert_eq!((world.starts, world.told), (1, 1));
    assert!(world.inhibited);
    assert!(!world.machine.watching());
}

#[test]
fn a_custom_command_that_hangs_leaves_halfling_s_its_time_before_sleep() {
    // Halfling's at its slowest seen.
    let mut world = World::custom(Command::Hangs, Locker::Up(ms(2400)));
    world.sleep();
    world.pass(ms(1900));
    assert!(world.fallbacks.is_empty());
    world.pass(ms(3000));
    assert_eq!(world.fallbacks, [(Why::TooSlow, ms(2000))]);
    assert_eq!(world.released_after, Some(ms(4400)));
    assert_eq!((world.customs, world.starts, world.told), (1, 1, 1));
    assert!(!world.gave_up);
}

#[test]
fn a_custom_command_asked_without_a_sleep_has_the_whole_limit() {
    let mut world = World::custom(Command::Hangs, UP);
    world.ask();
    world.pass(ms(4400));
    assert!(world.fallbacks.is_empty());
    assert!(world.machine.watching());
    world.pass(ms(1000));
    assert_eq!(world.fallbacks, [(Why::TooSlow, LIMIT)]);
    assert_eq!(world.told, 1);
}

#[test]
fn a_slow_custom_command_that_makes_it_is_left_alone() {
    let mut world = World::custom(Command::Locks(ms(1800)), UP);
    world.sleep();
    world.pass(ms(6000));
    assert_eq!(world.released_after, Some(ms(1800)));
    assert!(world.fallbacks.is_empty());
    assert_eq!((world.customs, world.starts, world.told), (1, 0, 0));

    let mut world = World::custom(Command::Locks(ms(4000)), UP);
    world.ask();
    world.pass(ms(6000));
    assert!(world.fallbacks.is_empty());
    assert_eq!(world.starts, 0);
}

#[test]
fn a_custom_command_that_is_too_slow_is_killed_before_halfling_s_starts() {
    // `World` sees to it that the two never run together, and the late lock
    // never comes: the command is gone.
    let mut world = World::custom(Command::Locks(ms(3000)), UP);
    world.sleep();
    world.pass(ms(6000));
    assert_eq!(world.fallbacks, [(Why::TooSlow, ms(2000))]);
    assert!(!world.seen.hint);
    assert_eq!(world.released_after, Some(ms(2300)));
}

#[test]
fn a_custom_command_that_locks_is_let_go_at_once() {
    let mut world = World::custom(Command::Locks(ms(200)), UP);
    world.sleep();
    world.pass(ms(5000));
    assert_eq!(world.released_after, Some(ms(200)));
    assert_eq!((world.customs, world.starts), (1, 0));
    assert!(world.fallbacks.is_empty() && !world.gave_up);
    // Not tried again on the way back.
    world.event(Event::Resumed);
    assert_eq!((world.customs, world.starts), (1, 0));
}

#[test]
fn a_custom_command_refused_by_a_session_locked_already_is_no_failure() {
    let mut world = World::custom(Command::Fails(ms(0)), UP);
    world.seen.hint = true;
    world.ask();
    world.pass(ms(6000));
    assert!(world.fallbacks.is_empty());
    assert_eq!(world.starts, 0);
}

#[test]
fn halfling_s_failing_too_does_not_block_sleep() {
    let mut world = World::custom(Command::Fails(ms(0)), Locker::Fails);
    world.sleep();
    world.pass(ms(4400));
    assert!(world.inhibited);
    world.pass(ms(200));
    assert_eq!(world.released_after, Some(LIMIT));
    assert!(world.gave_up);
    assert_eq!((world.customs, world.starts), (1, TRIES));
    // Halfling's, not the broken one, on the way back.
    world.event(Event::Resumed);
    assert_eq!((world.customs, world.starts), (1, TRIES + 1));
    world.pass(TELL_WITHIN);
    assert_eq!(world.told, 0, "nothing was used");
    assert!(!world.machine.watching());
}

#[test]
fn a_sleep_just_after_asking_shortens_the_wait_and_starts_nothing_twice() {
    let mut world = World::custom(Command::Hangs, UP);
    world.ask();
    world.pass(ms(500));
    world.sleep();
    assert_eq!(world.customs, 1);
    world.pass(ms(5000));
    assert_eq!(world.fallbacks, [(Why::TooSlow, ms(2000))]);
    assert_eq!(world.released_after, Some(ms(2300)));
}

#[test]
fn a_sleep_during_a_fallback_does_not_run_the_custom_command_again() {
    let mut world = World::custom(Command::Fails(ms(0)), Locker::Up(ms(1500)));
    // Halfling's is on its way, not yet to be seen.
    world.ask();
    world.pass(LOOK);
    world.seen.locker = Status::Unlocked;
    world.sleep();
    assert_eq!((world.customs, world.starts), (1, 2));
}

#[test]
fn a_dead_fallback_locker_is_replaced_by_halfling_s() {
    let mut world = World::custom(Command::Fails(ms(0)), UP);
    world.ask();
    world.pass(ms(1000));
    world.seen.locker = Status::Abandoned;
    world.seen.shown = false;
    world.pass(ms(200));
    assert_eq!((world.customs, world.starts), (1, 2));
}

#[test]
fn an_old_attempt_s_end_means_nothing() {
    let mut world = World::custom(Command::Locks(ms(100)), UP);
    world.ask();
    world.pass(ms(500));
    world.event(Event::Failed { id: 1, hint: false });
    assert!(world.fallbacks.is_empty());
}

#[test]
fn a_custom_locker_that_dies_with_the_session_locked_is_replaced() {
    for failed in [true, false] {
        let mut world = World::custom(Command::Locks(ms(100)), UP);
        world.ask();
        world.pass(ms(3000));
        let id = world.running.take().unwrap().0;
        world.start = world.now;
        let hint = true;
        world.event(if failed {
            Event::Failed { id, hint }
        } else {
            Event::Ended { id, hint }
        });
        assert!(world.machine.watching());
        world.pass(ms(2000));
        assert_eq!(world.fallbacks, [(Why::Gone, ORPHANED)]);
        assert_eq!((world.customs, world.starts, world.told), (1, 1, 1));
        assert!(!world.machine.watching());
    }
}

#[test]
fn a_custom_locker_that_ends_after_unlocking_is_not_replaced() {
    let mut world = World::custom(Command::Locks(ms(100)), UP);
    world.ask();
    world.pass(ms(3000));
    let id = world.running.take().unwrap().0;
    // logind hears of the unlock a moment after the locker has ended.
    world.event(Event::Ended { id, hint: true });
    world.pass(ms(200));
    world.seen.hint = false;
    world.pass(ms(5000));
    assert!(world.fallbacks.is_empty());
    assert_eq!(world.starts, 0);
}

#[test]
fn a_refused_second_start_does_not_replace_the_locker_that_is_up() {
    let mut world = World::custom(Command::Locks(ms(100)), UP);
    world.ask();
    world.pass(ms(1000));
    let first = world.running.take().unwrap();
    world.ask();
    world.pass(ms(100));
    let id = world.running.take().unwrap().0;
    assert_ne!(id, first.0);
    world.event(Event::Failed { id, hint: true });
    world.pass(ms(5000));
    assert!(world.fallbacks.is_empty());
}

#[test]
fn a_custom_command_has_less_than_the_limit_before_a_sleep() {
    assert_eq!(share(LIMIT), ms(2000));
    assert_eq!(share(Duration::from_secs(10)), ms(7500));
    assert_eq!(share(ms(1000)), ms(250));
}
