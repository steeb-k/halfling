//! What happens when nobody is at the machine. [`Policy`] is the rules, plain
//! Rust; [`wayland`] asks niri to say when the input has stopped, which also
//! takes idle inhibitors (video players) into account.

pub mod wayland;

use halfling_config::Idle;

/// One thing waited for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Lock,
    DisplayOff,
    /// The shorter wait that counts while the screen is locked.
    LockedDisplayOff,
    Suspend,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Do {
    Lock,
    DisplaysOff,
    /// Turn them on again, and tell the lock screen.
    DisplaysOn,
    Suspend,
}

/// The waits the config asks for, in seconds.
pub fn plan(idle: &Idle) -> Vec<(Kind, u32)> {
    let locked_off = match (idle.display_off_after, idle.locked_display_off_after) {
        (0, _) | (_, 0) => 0,
        (off, locked) => off.min(locked),
    };
    [
        (Kind::Lock, idle.lock_after),
        (Kind::DisplayOff, idle.display_off_after),
        (Kind::LockedDisplayOff, locked_off),
        (Kind::Suspend, idle.suspend_after),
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
    /// The locked wait is over, whether or not the screen is locked yet.
    locked_wait_over: bool,
    /// The screen is being locked because nobody was there. The shorter wait
    /// is for a screen somebody locked and walked away from; after this one
    /// the displays go off at their own time.
    locked_by_idling: bool,
    displays_off: bool,
}

impl Policy {
    pub fn keep_awake(&self) -> bool {
        self.keep_awake
    }

    fn awake(&self) -> bool {
        self.keep_awake || self.held
    }

    pub fn held(&self) -> bool {
        self.held
    }

    /// The waits are to be started over after this.
    pub fn set_held(&mut self, on: bool) {
        self.held = on;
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
            Kind::Suspend => vec![Do::Suspend],
        }
    }

    /// Somebody is there.
    pub fn resumed(&mut self) -> Vec<Do> {
        self.locked_wait_over = false;
        self.locked_by_idling = false;
        if std::mem::take(&mut self.displays_off) {
            vec![Do::DisplaysOn]
        } else {
            Vec::new()
        }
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

    pub fn set_keep_awake(&mut self, on: bool) -> Vec<Do> {
        self.keep_awake = on;
        self.restart()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn idle(lock: u32, off: u32, suspend: u32) -> Idle {
        Idle {
            lock_after: lock,
            display_off_after: off,
            suspend_after: suspend,
            ..Idle::default()
        }
    }

    #[test]
    fn the_defaults_lock_and_then_turn_the_displays_off() {
        assert_eq!(
            plan(&Idle::default()),
            [
                (Kind::Lock, 300),
                (Kind::DisplayOff, 600),
                (Kind::LockedDisplayOff, 30)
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
    fn the_locked_wait_is_the_shorter_one_and_only_with_display_off() {
        assert_eq!(plan(&idle(20, 0, 0)), [(Kind::Lock, 20)]);
        assert_eq!(
            plan(&idle(0, 300, 900)),
            [
                (Kind::DisplayOff, 300),
                (Kind::LockedDisplayOff, 30),
                (Kind::Suspend, 900)
            ]
        );
        assert_eq!(
            plan(&idle(0, 10, 0)),
            [(Kind::DisplayOff, 10), (Kind::LockedDisplayOff, 10)]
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
    fn keep_awake_holds_everything_off() {
        let mut policy = Policy::default();
        policy.idled(Kind::DisplayOff, false);
        assert_eq!(policy.set_keep_awake(true), [Do::DisplaysOn]);
        for kind in [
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
