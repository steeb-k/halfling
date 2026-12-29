//! Who holds the clipboard, and when the newest entry is to be offered again.
//!
//! It is offered only when the program that held it has let it go and nobody
//! else took it: never while another holds it, never after somebody emptied
//! what halfling itself was offering, and never for something that was not
//! recorded (a password, say). So two programs cannot push each other around.

/// What is known of what was copied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kept {
    /// Still being read.
    Reading,
    Entry(u64),
    /// Not recorded.
    Nothing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Holder {
    /// Nobody, with what the last one had.
    Nobody {
        token: u64,
        kept: Kept,
    },
    Other {
        token: u64,
        kept: Kept,
    },
    Us {
        serial: u64,
        id: u64,
    },
    /// Our offer of the entry `id` was canceled; who has it now is about to
    /// be said.
    Yielded {
        id: u64,
    },
}

#[derive(Debug)]
pub struct Keeper {
    holder: Holder,
    /// Counts our offers.
    serial: u64,
    /// Counts other people's.
    token: u64,
    /// Our offer that has not been canceled, and its entry.
    live: Option<(u64, u64)>,
}

impl Default for Keeper {
    fn default() -> Self {
        Self {
            holder: Holder::Nobody {
                token: 0,
                kept: Kept::Nothing,
            },
            serial: 0,
            token: 0,
            live: None,
        }
    }
}

impl Keeper {
    /// Somebody else offers something. Returns the number to report what was
    /// made of it under.
    pub fn offered(&mut self) -> u64 {
        self.token += 1;
        self.holder = Holder::Other {
            token: self.token,
            kept: Kept::Reading,
        };
        self.token
    }

    /// The compositor announces an offer of ours numbered `serial`. False if it
    /// is not one that stands: then it is somebody else's copy of its types,
    /// unless it is merely the echo of an offer already replaced.
    pub fn echo(&mut self, serial: u64) -> bool {
        match self.live {
            Some((live, id)) if live == serial => {
                self.holder = Holder::Us { serial, id };
                true
            }
            Some((live, _)) => serial < live,
            None => false,
        }
    }

    /// The clipboard is empty.
    pub fn emptied(&mut self) {
        self.holder = match self.holder {
            Holder::Other { token, kept } | Holder::Nobody { token, kept } => {
                Holder::Nobody { token, kept }
            }
            // Ours cannot go away by itself: somebody emptied it on purpose.
            Holder::Us { .. } | Holder::Yielded { .. } => Holder::Nobody {
                token: 0,
                kept: Kept::Nothing,
            },
        };
    }

    pub fn canceled(&mut self, serial: u64) {
        if self.live.is_some_and(|(live, _)| live == serial) {
            self.live = None;
            if let Holder::Us { id, .. } = self.holder {
                self.holder = Holder::Yielded { id };
            }
        }
    }

    /// The compositor is gone, and our offer with it.
    pub fn lost(&mut self) {
        self.live = None;
        self.holder = Self::default().holder;
    }

    /// The offer numbered `token` has been read.
    pub fn read(&mut self, token: u64, entry: Option<u64>) {
        let made = entry.map_or(Kept::Nothing, Kept::Entry);
        match &mut self.holder {
            Holder::Other { token: now, kept } | Holder::Nobody { token: now, kept }
                if *now == token =>
            {
                *kept = made;
            }
            _ => {}
        }
    }

    /// What is on the clipboard, or was last until its program let go.
    pub fn current(&self) -> Kept {
        match self.holder {
            Holder::Nobody { kept, .. } | Holder::Other { kept, .. } => kept,
            Holder::Us { id, .. } | Holder::Yielded { id } => Kept::Entry(id),
        }
    }

    /// Whether the clipboard is still as the offer numbered `token` left it.
    pub fn holds(&self, token: u64) -> bool {
        matches!(
            self.holder,
            Holder::Other { token: now, .. } | Holder::Nobody { token: now, .. } if now == token
        )
    }

    /// What is to be offered now that nobody holds the clipboard: an entry, or
    /// one still being read.
    pub fn restorable(&self) -> Option<Kept> {
        match self.holder {
            Holder::Nobody { kept, .. } if kept != Kept::Nothing => Some(kept),
            _ => None,
        }
    }

    /// halfling offers the entry `id`. Returns the offer's number.
    pub fn serve(&mut self, id: u64) -> u64 {
        self.serial += 1;
        self.live = Some((self.serial, id));
        self.holder = Holder::Us {
            serial: self.serial,
            id,
        };
        self.serial
    }

    /// The entry `id` has been removed. True if it is being offered by us, and
    /// the offer is to be withdrawn.
    pub fn dropped(&mut self, id: u64) -> bool {
        match &mut self.holder {
            Holder::Other { kept, .. } | Holder::Nobody { kept, .. }
                if *kept == Kept::Entry(id) =>
            {
                *kept = Kept::Nothing;
            }
            _ => {}
        }
        if self.live.is_some_and(|(_, offered)| offered == id) {
            self.live = None;
            self.holder = Holder::Nobody {
                token: 0,
                kept: Kept::Nothing,
            };
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A program copies, and what it copied is recorded.
    fn copied(keeper: &mut Keeper, id: u64) {
        let token = keeper.offered();
        keeper.read(token, Some(id));
    }

    #[test]
    fn offered_again_only_when_its_program_lets_go() {
        let mut keeper = Keeper::default();
        // Empty at start: nothing to do.
        keeper.emptied();
        assert_eq!(keeper.restorable(), None);
        copied(&mut keeper, 7);
        assert_eq!(keeper.restorable(), None);
        keeper.emptied();
        assert_eq!(keeper.restorable(), Some(Kept::Entry(7)));
        // Somebody copies before that happens.
        keeper.offered();
        assert_eq!(keeper.restorable(), None);
    }

    #[test]
    fn a_read_may_finish_after_the_program_is_gone() {
        let mut keeper = Keeper::default();
        let token = keeper.offered();
        keeper.emptied();
        assert_eq!(keeper.restorable(), Some(Kept::Reading));
        keeper.read(token, Some(3));
        assert_eq!(keeper.restorable(), Some(Kept::Entry(3)));
        // A read of something older says nothing about now.
        let newer = keeper.offered();
        keeper.read(token, Some(3));
        keeper.emptied();
        assert_eq!(keeper.restorable(), Some(Kept::Reading));
        keeper.read(newer, None);
        assert_eq!(keeper.restorable(), None);
    }

    #[test]
    fn what_was_not_recorded_is_not_replaced_by_something_older() {
        let mut keeper = Keeper::default();
        copied(&mut keeper, 1);
        // A password, then the password manager empties the clipboard.
        let token = keeper.offered();
        keeper.read(token, None);
        keeper.emptied();
        assert_eq!(keeper.restorable(), None);
    }

    #[test]
    fn our_own_offers_do_not_loop() {
        let mut keeper = Keeper::default();
        copied(&mut keeper, 1);
        keeper.emptied();
        let serial = keeper.serve(1);
        assert!(keeper.echo(serial));
        assert_eq!(keeper.restorable(), None);
        // Somebody empties the clipboard on purpose while it is ours.
        keeper.canceled(serial);
        keeper.emptied();
        assert_eq!(keeper.restorable(), None);
    }

    #[test]
    fn it_lets_go_when_another_takes_over() {
        let mut keeper = Keeper::default();
        let serial = keeper.serve(1);
        assert!(keeper.echo(serial));
        keeper.canceled(serial);
        // A clipboard manager serving our types back is not us.
        assert!(!keeper.echo(serial));
        copied(&mut keeper, 2);
        keeper.emptied();
        assert_eq!(keeper.restorable(), Some(Kept::Entry(2)));
    }

    #[test]
    fn echoes_arrive_late_and_out_of_step() {
        let mut keeper = Keeper::default();
        let first = keeper.serve(1);
        let second = keeper.serve(2);
        // The echo of the replaced one is ignored.
        assert!(keeper.echo(first));
        keeper.canceled(first);
        assert!(keeper.echo(second));
        // Somebody's copy crossed our offer on the way: ours is the later.
        let third = keeper.serve(1);
        copied(&mut keeper, 9);
        assert!(keeper.echo(third));
        keeper.emptied();
        assert_eq!(keeper.restorable(), None);
    }

    #[test]
    fn removing_what_is_offered_withdraws_it() {
        let mut keeper = Keeper::default();
        keeper.serve(4);
        assert!(!keeper.dropped(5));
        assert!(keeper.dropped(4));
        // Removing what another program holds only forgets it.
        copied(&mut keeper, 6);
        assert!(!keeper.dropped(6));
        keeper.emptied();
        assert_eq!(keeper.restorable(), None);
    }
}
