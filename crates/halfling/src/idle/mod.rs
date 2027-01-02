//! What happens when nobody is at the machine. [`Policy`] is the rules, plain
//! Rust; [`wayland`] asks niri to say when the input has stopped, which also
//! takes idle inhibitors (video players) into account; [`dim`] is the
//! backlight's part.

pub mod dim;
pub mod wayland;

use halfling_config::{Idle, IdleTimes};

/// How long a locked screen waits for the displays to go off, when that is
/// sooner than their own time. Not a setting.
const LOCKED_DISPLAY_OFF: u32 = 30;

/// One thing waited for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Dim,
    Lock,
    DisplayOff,
    /// The shorter wait that counts while the screen is locked.
    LockedDisplayOff,
    Suspend,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Do {
    /// Lower the backlight.
    Dim,
    /// Give the backlight its level back.
    Undim,
    Lock,
    DisplaysOff,
    /// Turn them on again, and tell the lock screen.
    DisplaysOn,
    Suspend,
}

/// The waits for the power source the machine is on.
pub fn times(idle: &Idle, on_battery: bool) -> IdleTimes {
    if on_battery {
        idle.battery
    } else {
        idle.plugged_in
    }
}

/// The waits `times` asks for, in seconds.
pub fn plan(times: &IdleTimes) -> Vec<(Kind, u32)> {
    let seconds = |minutes: u32| minutes.saturating_mul(60);
    let off = seconds(times.display_off_after);
    let locked_off = if off == 0 {
        0
    } else {
        off.min(LOCKED_DISPLAY_OFF)
    };
    // Dimming at or after the time the displays go off would show nothing.
    let dim = match (times.dim_after, times.display_off_after) {
        (0, _) => 0,
        (dim, off) if off != 0 && dim >= off => 0,
        (dim, _) => seconds(dim),
    };
    [
        (Kind::Dim, dim),
        (Kind::Lock, seconds(times.lock_after)),
        (Kind::DisplayOff, off),
        (Kind::LockedDisplayOff, locked_off),
        (Kind::Suspend, seconds(times.sleep_after)),
    ]
    .into_iter()
    .filter(|&(_, seconds)| seconds > 0)
    .collect()
}

#[derive(Debug, Default)]
pub struct Policy {
    keep_awake: bool,
    /// Something halfling does holds it off too, apart from what was chosen.
    held: bool,
    /// Programs asked for the screen not to go idle.
    programs_idle: bool,
    /// Programs asked for the machine not to suspend by itself. It holds off
    /// the automatic suspend; the user can still suspend by hand.
    programs_suspend: bool,
    /// The locked wait is over, whether or not the screen is locked yet.
    locked_wait_over: bool,
    /// The screen is being locked because nobody was there. The shorter wait
    /// is for a screen somebody locked and walked away from; after this one
    /// the displays go off at their own time.
    locked_by_idling: bool,
    displays_off: bool,
    dimmed: bool,
}

impl Policy {
    pub fn keep_awake(&self) -> bool {
        self.keep_awake
    }

    fn awake(&self) -> bool {
        self.keep_awake || self.held || self.programs_idle
    }

    pub fn held(&self) -> bool {
        self.held
    }

    /// The waits are to be started over after this.
    pub fn set_held(&mut self, on: bool) {
        self.held = on;
    }

    /// What programs hold back. True if that is a change, which starts the
    /// waits over.
    pub fn set_programs(&mut self, idle: bool, suspend: bool) -> bool {
        let changed = (self.programs_idle, self.programs_suspend) != (idle, suspend);
        self.programs_idle = idle;
        self.programs_suspend = suspend;
        changed
    }

    fn off(&mut self) -> Vec<Do> {
        if std::mem::replace(&mut self.displays_off, true) {
            Vec::new()
        } else {
            vec![Do::DisplaysOff]
        }
    }

    /// No input for the time of `kind`.
    pub fn idled(&mut self, kind: Kind, locked: bool) -> Vec<Do> {
        if self.awake() {
            return Vec::new();
        }
        match kind {
            // Nothing to see dimmed on displays that are off already.
            Kind::Dim if self.displays_off => Vec::new(),
            Kind::Dim => {
                if std::mem::replace(&mut self.dimmed, true) {
                    Vec::new()
                } else {
                    vec![Do::Dim]
                }
            }
            Kind::Lock if !locked => {
                self.locked_by_idling = true;
                vec![Do::Lock]
            }
            Kind::Lock => Vec::new(),
            Kind::DisplayOff => self.off(),
            Kind::LockedDisplayOff => {
                self.locked_wait_over = true;
                if locked { self.off() } else { Vec::new() }
            }
            // logind would refuse it, and the lock and the displays have had
            // their turn already.
            Kind::Suspend if self.programs_suspend => Vec::new(),
            Kind::Suspend => vec![Do::Suspend],
        }
    }

    /// Somebody is there.
    pub fn resumed(&mut self) -> Vec<Do> {
        self.locked_wait_over = false;
        self.locked_by_idling = false;
        let mut todo = Vec::new();
        if std::mem::take(&mut self.displays_off) {
            todo.push(Do::DisplaysOn);
        }
        if std::mem::take(&mut self.dimmed) {
            todo.push(Do::Undim);
        }
        todo
    }

    /// The screen was locked, by hand or otherwise.
    pub fn locked(&mut self) -> Vec<Do> {
        if self.locked_wait_over && !self.locked_by_idling && !self.awake() {
            self.off()
        } else {
            Vec::new()
        }
    }

    /// The waits start over, as after a change of the config or a sleep.
    pub fn restart(&mut self) -> Vec<Do> {
        self.resumed()
    }

    /// The machine is about to sleep: everything is put back as it was, so that
    /// it wakes to a screen as bright as it was left.
    pub fn sleeping(&mut self) -> Vec<Do> {
        self.resumed()
    }

    pub fn set_keep_awake(&mut self, on: bool) -> Vec<Do> {
        self.keep_awake = on;
        self.restart()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn times(dim: u32, off: u32, lock: u32, sleep: u32) -> IdleTimes {
        IdleTimes {
            dim_after: dim,
            display_off_after: off,
            lock_after: lock,
            sleep_after: sleep,
        }
    }

    #[test]
    fn each_power_source_has_its_own_waits() {
        let idle = Idle::default();
        assert_eq!(super::times(&idle, true), idle.battery);
        assert_eq!(super::times(&idle, false), idle.plugged_in);
        assert_eq!(
            plan(&idle.battery),
            [
                (Kind::Dim, 120),
                (Kind::Lock, 300),
                (Kind::DisplayOff, 300),
                (Kind::LockedDisplayOff, 30),
                (Kind::Suspend, 900)
            ]
        );
        assert_eq!(
            plan(&idle.plugged_in),
            [
                (Kind::Dim, 300),
                (Kind::Lock, 600),
                (Kind::DisplayOff, 600),
                (Kind::LockedDisplayOff, 30)
            ]
        );
    }

    #[test]
    fn never_is_no_wait() {
        assert!(plan(&times(0, 0, 0, 0)).is_empty());
        assert_eq!(plan(&times(0, 0, 3, 0)), [(Kind::Lock, 180)]);
        assert_eq!(plan(&times(4, 0, 0, 0)), [(Kind::Dim, 240)]);
    }

    #[test]
    fn dimming_is_left_out_where_it_would_come_too_late() {
        assert_eq!(
            plan(&times(5, 5, 0, 0)),
            [(Kind::DisplayOff, 300), (Kind::LockedDisplayOff, 30)]
        );
        assert_eq!(
            plan(&times(10, 5, 0, 0)),
            [(Kind::DisplayOff, 300), (Kind::LockedDisplayOff, 30)]
        );
        assert_eq!(
            plan(&times(4, 5, 0, 0))[0],
            (Kind::Dim, 240),
            "one minute before is enough"
        );
    }

    #[test]
    fn the_locked_wait_is_the_shorter_one_and_only_with_display_off() {
        assert_eq!(plan(&times(0, 0, 1, 0)), [(Kind::Lock, 60)]);
        assert_eq!(
            plan(&times(0, 5, 0, 15)),
            [
                (Kind::DisplayOff, 300),
                (Kind::LockedDisplayOff, 30),
                (Kind::Suspend, 900)
            ]
        );
    }

    #[test]
    fn an_idle_lock_leaves_the_displays_on_until_their_own_time() {
        let mut policy = Policy::default();
        // With the defaults, in the order they run out.
        assert!(policy.idled(Kind::LockedDisplayOff, false).is_empty());
        assert_eq!(policy.idled(Kind::Lock, false), [Do::Lock]);
        assert!(policy.locked().is_empty());
        assert_eq!(policy.idled(Kind::DisplayOff, true), [Do::DisplaysOff]);
        // After input, a locked screen goes dark soon again.
        assert_eq!(policy.resumed(), [Do::DisplaysOn]);
        assert_eq!(
            policy.idled(Kind::LockedDisplayOff, true),
            [Do::DisplaysOff]
        );
    }

    #[test]
    fn displays_go_off_once_and_come_back_with_input() {
        let mut policy = Policy::default();
        assert_eq!(policy.idled(Kind::DisplayOff, false), [Do::DisplaysOff]);
        assert!(policy.idled(Kind::DisplayOff, false).is_empty());
        assert_eq!(policy.resumed(), [Do::DisplaysOn]);
        assert!(policy.resumed().is_empty());
    }

    #[test]
    fn dimming_happens_once_and_is_undone_by_input() {
        let mut policy = Policy::default();
        assert_eq!(policy.idled(Kind::Dim, false), [Do::Dim]);
        assert!(policy.idled(Kind::Dim, false).is_empty());
        assert_eq!(policy.resumed(), [Do::Undim]);
        assert!(policy.resumed().is_empty());
        // And again the next time nobody is there.
        assert_eq!(policy.idled(Kind::Dim, false), [Do::Dim]);
    }

    #[test]
    fn a_dimmed_screen_that_goes_off_comes_back_whole() {
        let mut policy = Policy::default();
        assert_eq!(policy.idled(Kind::Dim, false), [Do::Dim]);
        assert_eq!(policy.idled(Kind::DisplayOff, false), [Do::DisplaysOff]);
        assert_eq!(policy.resumed(), [Do::DisplaysOn, Do::Undim]);
    }

    #[test]
    fn dimming_displays_that_are_off_is_left_alone() {
        let mut policy = Policy::default();
        assert_eq!(policy.idled(Kind::DisplayOff, false), [Do::DisplaysOff]);
        assert!(policy.idled(Kind::Dim, false).is_empty());
        assert_eq!(policy.resumed(), [Do::DisplaysOn]);
    }

    #[test]
    fn a_sleep_puts_the_backlight_back_first() {
        let mut policy = Policy::default();
        policy.idled(Kind::Dim, false);
        assert_eq!(policy.sleeping(), [Do::Undim]);
        assert!(policy.sleeping().is_empty());
        // The wake starts the waits over, with nothing left to undo.
        assert!(policy.restart().is_empty());
    }

    #[test]
    fn a_change_of_the_waits_undoes_what_they_did() {
        let mut policy = Policy::default();
        policy.idled(Kind::Dim, false);
        assert_eq!(policy.restart(), [Do::Undim]);
    }

    #[test]
    fn the_locked_wait_counts_only_while_locked() {
        let mut policy = Policy::default();
        assert!(policy.idled(Kind::LockedDisplayOff, false).is_empty());
        // Locked after it ran out, as by the idle lock itself.
        assert_eq!(policy.locked(), [Do::DisplaysOff]);
        assert_eq!(policy.resumed(), [Do::DisplaysOn]);
        assert!(policy.locked().is_empty());
        assert_eq!(
            policy.idled(Kind::LockedDisplayOff, true),
            [Do::DisplaysOff]
        );
    }

    #[test]
    fn locking_and_suspending() {
        let mut policy = Policy::default();
        assert_eq!(policy.idled(Kind::Lock, false), [Do::Lock]);
        assert!(policy.idled(Kind::Lock, true).is_empty());
        assert_eq!(policy.idled(Kind::Suspend, true), [Do::Suspend]);
    }

    #[test]
    fn a_hold_leaves_keep_awake_as_it_was() {
        let mut policy = Policy::default();
        policy.set_held(true);
        assert!(!policy.keep_awake());
        assert!(policy.idled(Kind::Lock, false).is_empty());
        policy.set_held(false);
        assert_eq!(policy.idled(Kind::Lock, false), [Do::Lock]);
    }

    #[test]
    fn programs_hold_the_screen_or_only_sleep() {
        let mut policy = Policy::default();
        assert!(policy.set_programs(false, true));
        assert!(!policy.set_programs(false, true));
        assert_eq!(policy.idled(Kind::Suspend, true), []);
        assert_eq!(policy.idled(Kind::Lock, false), [Do::Lock]);
        assert!(policy.set_programs(true, false));
        assert_eq!(policy.idled(Kind::Suspend, true), []);
        assert_eq!(policy.idled(Kind::DisplayOff, false), []);
        assert!(policy.set_programs(false, false));
        assert_eq!(policy.idled(Kind::Suspend, true), [Do::Suspend]);
    }

    #[test]
    fn keep_awake_holds_everything_off() {
        let mut policy = Policy::default();
        policy.idled(Kind::DisplayOff, false);
        assert_eq!(policy.set_keep_awake(true), [Do::DisplaysOn]);
        for kind in [
            Kind::Dim,
            Kind::Lock,
            Kind::DisplayOff,
            Kind::LockedDisplayOff,
            Kind::Suspend,
        ] {
            assert!(policy.idled(kind, false).is_empty(), "{kind:?}");
        }
        assert!(policy.locked().is_empty());
        assert!(policy.set_keep_awake(false).is_empty());
        assert_eq!(policy.idled(Kind::Lock, false), [Do::Lock]);
    }
}
