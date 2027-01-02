//! Whether the launcher may wait for typing in the overview.
//!
//! What keeps a password out of the search is niri (patch `0013`): it knows how
//! the overview was opened, what a window is and who moved the focus, and it
//! handles the key and the window in one place. It says when it would hand a
//! key on, and this follows it, so that nothing waits where niri would give it
//! no key. To that it adds what only halfling knows.

/// What is known at one moment.
#[derive(Debug, Clone, Copy)]
pub struct Facts {
    pub overview: bool,
    /// niri would hand a typed key on.
    pub ready: bool,
    /// The window in front is a known password prompt. Typing does not search
    /// while it is there.
    pub password_prompt: bool,
    /// The lock or another of halfling's surfaces is there. Nothing is waited
    /// for until the overview is opened again.
    pub barred: bool,
}

#[derive(Debug, Default)]
pub struct Arm {
    /// Something of halfling's has had the keyboard in this overview.
    spent: bool,
}

impl Arm {
    /// Takes in how things are now, and returns whether typing may be waited for.
    pub fn see(&mut self, facts: Facts) -> bool {
        self.spent = facts.overview && (self.spent || facts.barred);
        facts.overview && facts.ready && !facts.password_prompt && !self.spent
    }
}

/// Whether an open launcher is to go when the overview opens. The launcher holds
/// the keyboard, so that what is typed over the overview would go into a
/// surface that the overview hides. Gone, it is waited for again as any
/// closed launcher is, and the first character typed opens it.
#[derive(Debug, Default)]
pub struct Cover {
    overview: bool,
}

impl Cover {
    /// Takes in how things are now. Only the moment the overview opens counts:
    /// a launcher opened after that, by the user or by typing, stays.
    pub fn see(&mut self, overview: bool, launcher_open: bool) -> bool {
        let opened = overview && !self.overview;
        self.overview = overview;
        opened && launcher_open
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OPEN: Facts = Facts {
        overview: true,
        ready: true,
        password_prompt: false,
        barred: false,
    };

    #[test]
    fn niri_decides() {
        let mut arm = Arm::default();
        assert!(arm.see(OPEN));
        // The user has navigated onto a window that may be a prompt, and off it.
        assert!(!arm.see(Facts {
            ready: false,
            ..OPEN
        }));
        assert!(arm.see(OPEN));
        assert!(!arm.see(Facts {
            overview: false,
            ..OPEN
        }));
    }

    #[test]
    fn a_known_prompt_counts_while_it_is_in_front() {
        let mut arm = Arm::default();
        let prompt = Facts {
            password_prompt: true,
            ..OPEN
        };
        assert!(!arm.see(prompt));
        assert!(arm.see(OPEN));
        assert!(!arm.see(prompt));
        assert!(arm.see(OPEN));
    }

    #[test]
    fn a_surface_of_halflings_lasts_until_the_overview_is_opened_again() {
        let mut arm = Arm::default();
        let barred = Facts {
            barred: true,
            ..OPEN
        };
        let closed = Facts {
            overview: false,
            ..OPEN
        };
        assert!(!arm.see(barred));
        assert!(!arm.see(OPEN));
        arm.see(closed);
        assert!(arm.see(OPEN));
        // One that has gone before the overview opens does not count.
        arm.see(Facts {
            overview: false,
            ..barred
        });
        assert!(arm.see(OPEN));
    }

    #[test]
    fn an_open_launcher_goes_when_the_overview_opens() {
        let mut cover = Cover::default();
        assert!(!cover.see(false, true));
        assert!(cover.see(true, true));
        // Not again while it stays open, nor when the launcher is shown or typed
        // into being over it.
        assert!(!cover.see(true, true));
        assert!(!cover.see(true, false));
        assert!(!cover.see(true, true));
    }

    #[test]
    fn nothing_is_closed_that_is_not_there_and_closing_the_overview_opens_nothing() {
        let mut cover = Cover::default();
        assert!(!cover.see(true, false));
        assert!(!cover.see(false, false));
        assert!(!cover.see(false, true));
        // Opened again with the launcher open: it goes again.
        assert!(cover.see(true, true));
        assert!(!cover.see(false, true));
    }

    /// With niri's word as patch `0013` gives it, nothing is waited for after a
    /// disarming event, of niri's or of halfling's, until the user next opens
    /// the overview, whatever is navigated to in between.
    #[test]
    fn no_key_is_taken_after_a_disarming_event() {
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = move |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        for run in 0..2000 {
            let mut arm = Arm::default();
            let (mut overview, mut by_user, mut disarmed) = (false, false, false);
            // What is in front: new or a dialog, or a known prompt.
            let (mut young, mut prompt, mut barred) = (false, false, false);
            // What niri has of it, which knows nothing of halfling's reasons.
            let mut niri_disarmed = false;
            let mut done = Vec::new();
            for _ in 0..30 {
                let step = next(9);
                done.push(step);
                match step {
                    // Opened by the user, or by a program.
                    0 | 1 if !overview => {
                        overview = true;
                        by_user = step == 0;
                        disarmed = false;
                        niri_disarmed = false;
                    }
                    2 => overview = false,
                    // A window, a request, urgency, another's focus.
                    3 if overview => {
                        disarmed = true;
                        niri_disarmed = true;
                    }
                    // The user navigates onto something, or off it.
                    4 => young = !young,
                    5 => prompt = !prompt,
                    6 => barred = true,
                    7 => barred = false,
                    _ => {}
                }
                disarmed |= overview && barred;
                let armed = arm.see(Facts {
                    overview,
                    ready: overview && by_user && !young && !niri_disarmed,
                    password_prompt: prompt,
                    barred,
                });
                let may = overview && by_user && !young && !prompt && !disarmed;
                assert_eq!(armed, may, "run {run}: {done:?}");
            }
        }
    }
}
