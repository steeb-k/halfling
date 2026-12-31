//! Whether the launcher may wait for typing in the overview: only while nothing
//! has asked for the keyboard since the overview was opened.
//!
//! What keeps a password out of the search is niri (patch `0013`): it knows how
//! the overview was opened and what a window is, and it handles the key and the
//! window in one place. This follows its rule as far as its events tell, so
//! that nothing waits where niri would give it no key.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

/// A window that appeared, or asked for attention, this recently may be a
/// prompt that is about to be answered. As in the patch.
const RECENT: Duration = Duration::from_secs(5);

/// What is known at one moment.
#[derive(Debug, Clone, Copy)]
pub struct Facts<'a> {
    pub overview: bool,
    /// The focused output, and the window in front there.
    pub focused: Option<(&'a str, Option<u64>)>,
    pub windows: &'a BTreeSet<u64>,
    pub urgent: &'a BTreeSet<u64>,
    /// Something else has the keyboard or is waiting for a password: the lock,
    /// another of halfling's surfaces, a known prompt.
    pub barred: bool,
}

#[derive(Debug, Default)]
pub struct Arm {
    overview: bool,
    armed: bool,
    /// The focused output and the window in front when the overview opened.
    front: (Option<String>, Option<u64>),
    /// Every window there is, with when it last appeared or asked.
    asked: BTreeMap<u64, Instant>,
    urgent: BTreeSet<u64>,
}

impl Arm {
    /// Takes in how things are now, and returns whether typing may be waited for.
    pub fn see(&mut self, facts: Facts, now: Instant) -> bool {
        self.asked.retain(|id, _| facts.windows.contains(id));
        let mut asking = false;
        for &id in facts.windows {
            let new = !self.asked.contains_key(&id);
            let urgent = facts.urgent.contains(&id) && !self.urgent.contains(&id);
            if new || urgent {
                self.asked.insert(id, now);
                asking = true;
            }
        }
        self.urgent.clone_from(facts.urgent);

        let (output, window) = facts
            .focused
            .map_or((None, None), |(output, window)| (Some(output), window));
        if !facts.overview {
            self.armed = false;
        } else if !self.overview {
            let recent = window
                .and_then(|id| self.asked.get(&id))
                .is_some_and(|&at| now.duration_since(at) < RECENT);
            self.front = (output.map(str::to_owned), window);
            self.armed = !recent && !facts.barred;
        } else if asking
            || facts.barred
            || self.front.0.as_deref() != output
            || self.front.1 != window
        {
            self.armed = false;
        }
        self.overview = facts.overview;
        self.armed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The desktop as the tests change it.
    struct Desk {
        arm: Arm,
        now: Instant,
        overview: bool,
        output: &'static str,
        front: Option<u64>,
        windows: BTreeSet<u64>,
        urgent: BTreeSet<u64>,
        barred: bool,
        next: u64,
    }

    impl Desk {
        /// One window, in front for a while.
        fn new() -> Self {
            let mut desk = Self {
                arm: Arm::default(),
                now: Instant::now(),
                overview: false,
                output: "eDP-1",
                front: Some(1),
                windows: BTreeSet::from([1]),
                urgent: BTreeSet::new(),
                barred: false,
                next: 2,
            };
            desk.see();
            desk.later();
            desk
        }

        fn see(&mut self) -> bool {
            self.arm.see(
                Facts {
                    overview: self.overview,
                    focused: Some((self.output, self.front)),
                    windows: &self.windows,
                    urgent: &self.urgent,
                    barred: self.barred,
                },
                self.now,
            )
        }

        fn later(&mut self) {
            self.now += RECENT;
        }

        fn overview(&mut self, open: bool) -> bool {
            self.overview = open;
            self.see()
        }

        fn map_window(&mut self) -> u64 {
            let id = self.next;
            self.next += 1;
            self.windows.insert(id);
            id
        }
    }

    type Event = (&'static str, fn(&mut Desk));

    /// Everything that disarms.
    const EVENTS: [Event; 7] = [
        ("a window is mapped", |desk| {
            desk.map_window();
        }),
        ("a window is mapped and takes the front", |desk| {
            desk.front = Some(desk.map_window());
        }),
        ("a window asks for attention", |desk| {
            desk.urgent = BTreeSet::from([1]);
        }),
        ("another window comes to the front", |desk| {
            desk.front = None
        }),
        ("another output is focused", |desk| desk.output = "DP-1"),
        ("another surface takes the keyboard", |desk| {
            desk.barred = true;
        }),
        ("a window is mapped and closes again", |desk| {
            let id = desk.map_window();
            desk.see();
            desk.windows.remove(&id);
        }),
    ];

    fn undo(desk: &mut Desk) {
        desk.front = Some(1);
        desk.output = "eDP-1";
        desk.urgent.clear();
        desk.barred = false;
    }

    #[test]
    fn a_bare_overview_is_armed() {
        let mut desk = Desk::new();
        assert!(!desk.see());
        assert!(desk.overview(true));
        assert!(desk.see());
        assert!(!desk.overview(false));
    }

    #[test]
    fn each_event_disarms_until_the_overview_is_opened_again() {
        for (name, event) in EVENTS {
            let mut desk = Desk::new();
            desk.overview(true);
            event(&mut desk);
            assert!(!desk.see(), "{name}");
            undo(&mut desk);
            desk.later();
            assert!(!desk.see(), "{name}, then undone");

            desk.overview(false);
            desk.later();
            assert!(desk.overview(true), "{name}, then opened again");
        }
    }

    #[test]
    fn what_happens_just_before_the_overview_opens_counts() {
        // Each leaves something recent in front, or something that stays.
        for event in [1, 2, 5] {
            let (name, event) = EVENTS[event];
            let mut desk = Desk::new();
            event(&mut desk);
            desk.see();
            assert!(!desk.overview(true), "{name}");
        }
        // Told of together with the overview.
        let mut desk = Desk::new();
        desk.front = Some(desk.map_window());
        assert!(!desk.overview(true));
    }

    #[test]
    fn a_window_in_front_that_has_been_there_does_not_count() {
        let mut desk = Desk::new();
        desk.front = Some(desk.map_window());
        desk.see();
        desk.later();
        assert!(desk.overview(true));
    }

    /// Whatever follows, in any order, a disarmed overview stays disarmed until
    /// it is closed and opened.
    #[test]
    fn no_key_is_taken_after_a_disarming_event() {
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = move |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            usize::try_from(seed % n as u64).unwrap()
        };
        for run in 0..2000 {
            let mut desk = Desk::new();
            desk.overview(true);
            let mut disarmed = false;
            let mut done = Vec::new();
            for _ in 0..20 {
                let step = next(EVENTS.len() + 4);
                done.push(step);
                match step.checked_sub(EVENTS.len()) {
                    None => {
                        // So that it is something new to see.
                        undo(&mut desk);
                        desk.see();
                        if desk.overview {
                            disarmed = true;
                        }
                        (EVENTS[step].1)(&mut desk);
                    }
                    Some(0) => undo(&mut desk),
                    Some(1) => desk.later(),
                    Some(2) => desk.overview = false,
                    Some(_) => {
                        if !desk.overview {
                            disarmed = false;
                        }
                        desk.overview = true;
                    }
                }
                let armed = desk.see();
                assert!(!(armed && disarmed), "run {run}: {done:?}");
                assert!(!armed || desk.overview, "run {run}: {done:?}");
            }
        }
    }
}
