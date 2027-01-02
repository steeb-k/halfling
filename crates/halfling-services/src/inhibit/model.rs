//! What programs have asked to hold back, and what that comes to. Plain Rust:
//! [`super::portal`] puts it on the bus.

use std::collections::BTreeMap;

/// The flags of `org.freedesktop.impl.portal.Inhibit`.
pub const LOGOUT: u32 = 1;
pub const USER_SWITCH: u32 = 2;
pub const SUSPEND: u32 = 4;
pub const IDLE: u32 = 8;
const KNOWN: u32 = LOGOUT | USER_SWITCH | SUSPEND | IDLE;

/// The most requests held at once, so that a program that asks over and over
/// cannot use up the descriptors.
pub const MOST: usize = 256;

/// One request: who wants what held back, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The application id; empty for a program that is not sandboxed.
    pub app: String,
    pub reason: String,
    /// Only the known flags.
    pub flags: u32,
}

impl Entry {
    /// What to call the program.
    pub fn who(&self) -> &str {
        if self.app.is_empty() {
            "An application"
        } else {
            &self.app
        }
    }
}

/// What all the requests together hold back.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Summary {
    /// The screen is not to go idle: no dimming, locking or switching off.
    pub idle: bool,
    /// The machine is not to suspend.
    pub suspend: bool,
    /// Who wants the session not to end, and why.
    pub logout: Vec<Entry>,
    /// Every request, oldest first.
    pub all: Vec<Entry>,
}

struct Live {
    handle: String,
    sender: String,
    entry: Entry,
}

/// Why a request was not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// There is a request with that handle.
    Taken,
    TooMany,
}

#[derive(Default)]
pub struct Registry {
    next: u64,
    live: BTreeMap<u64, Live>,
}

impl Registry {
    /// Takes a request. Returns the number it is known by.
    pub fn add(
        &mut self,
        handle: &str,
        sender: &str,
        app: &str,
        reason: &str,
        flags: u32,
    ) -> Result<u64, Refused> {
        if self.live.values().any(|live| live.handle == handle) {
            return Err(Refused::Taken);
        }
        if self.live.len() >= MOST {
            return Err(Refused::TooMany);
        }
        self.next += 1;
        self.live.insert(
            self.next,
            Live {
                handle: handle.to_owned(),
                sender: sender.to_owned(),
                entry: Entry {
                    app: app.to_owned(),
                    reason: reason.to_owned(),
                    flags: flags & KNOWN,
                },
            },
        );
        Ok(self.next)
    }

    pub fn entry(&self, number: u64) -> Option<&Entry> {
        self.live.get(&number).map(|live| &live.entry)
    }

    /// Ends the request with this handle, if `sender` made it.
    pub fn close(&mut self, handle: &str, sender: &str) -> Option<u64> {
        let number = self
            .live
            .iter()
            .find(|(_, live)| live.handle == handle && live.sender == sender)
            .map(|(number, _)| *number)?;
        self.live.remove(&number);
        Some(number)
    }

    /// Ends all the requests `sender` made.
    pub fn sender_gone(&mut self, sender: &str) -> Vec<u64> {
        let gone: Vec<u64> = self
            .live
            .iter()
            .filter(|(_, live)| live.sender == sender)
            .map(|(number, _)| *number)
            .collect();
        for number in &gone {
            self.live.remove(number);
        }
        gone
    }

    pub fn summary(&self) -> Summary {
        let with = |flag: u32| self.live.values().any(|live| live.entry.flags & flag != 0);
        Summary {
            idle: with(IDLE),
            suspend: with(SUSPEND),
            logout: self
                .live
                .values()
                .filter(|live| live.entry.flags & LOGOUT != 0)
                .map(|live| live.entry.clone())
                .collect(),
            all: self.live.values().map(|live| live.entry.clone()).collect(),
        }
    }
}

/// The reason as it is shown and given to logind: one line, not long.
pub fn reason(text: &str) -> String {
    let line: String = crate::plain(text.lines().next().unwrap_or_default())
        .chars()
        .take(200)
        .collect();
    line.trim().to_owned()
}

/// What to tell a person about what holds the session, a line for each.
pub fn describe(blockers: &[Entry]) -> String {
    blockers
        .iter()
        .map(|entry| {
            if entry.reason.is_empty() {
                format!("{} has asked to stay open.", entry.who())
            } else {
                format!("{} has asked to stay open: {}", entry.who(), entry.reason)
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_come_to_what_is_held() {
        let mut registry = Registry::default();
        assert_eq!(registry.summary(), Summary::default());
        let music = registry
            .add("/r/1", ":1.5", "org.music", "Playing", SUSPEND)
            .unwrap();
        let summary = registry.summary();
        assert!(summary.suspend && !summary.idle && summary.logout.is_empty());
        registry
            .add(
                "/r/2",
                ":1.6",
                "org.editor",
                "Unsaved changes",
                LOGOUT | IDLE,
            )
            .unwrap();
        // Bits nobody defined are dropped.
        registry
            .add("/r/3", ":1.6", "", "", 0xf0 | USER_SWITCH)
            .unwrap();
        let summary = registry.summary();
        assert!(summary.suspend && summary.idle);
        assert_eq!(summary.logout.len(), 1);
        assert_eq!(summary.logout[0].app, "org.editor");
        assert_eq!(summary.all.len(), 3);
        assert_eq!(summary.all[2].flags, USER_SWITCH);
        assert_eq!(registry.entry(music).unwrap().reason, "Playing");
    }

    #[test]
    fn only_the_sender_ends_a_request() {
        let mut registry = Registry::default();
        let number = registry.add("/r/1", ":1.5", "a", "", SUSPEND).unwrap();
        assert_eq!(registry.close("/r/1", ":1.9"), None);
        assert_eq!(registry.close("/r/2", ":1.5"), None);
        assert_eq!(registry.close("/r/1", ":1.5"), Some(number));
        assert_eq!(registry.close("/r/1", ":1.5"), None);
        assert_eq!(registry.summary(), Summary::default());
    }

    #[test]
    fn a_sender_that_leaves_takes_its_requests_with_it() {
        let mut registry = Registry::default();
        let a = registry.add("/r/1", ":1.5", "a", "", SUSPEND).unwrap();
        registry.add("/r/2", ":1.6", "b", "", IDLE).unwrap();
        let c = registry.add("/r/3", ":1.5", "c", "", LOGOUT).unwrap();
        assert_eq!(registry.sender_gone(":1.5"), [a, c]);
        assert_eq!(registry.sender_gone(":1.5"), Vec::<u64>::new());
        let summary = registry.summary();
        assert!(summary.idle && !summary.suspend && summary.logout.is_empty());
    }

    #[test]
    fn handles_are_not_reused_and_the_number_is_bounded() {
        let mut registry = Registry::default();
        registry.add("/r/1", ":1.5", "a", "", IDLE).unwrap();
        assert_eq!(
            registry.add("/r/1", ":1.6", "b", "", IDLE),
            Err(Refused::Taken)
        );
        for n in 2..=MOST {
            registry
                .add(&format!("/r/{n}"), ":1.5", "a", "", IDLE)
                .unwrap();
        }
        assert_eq!(
            registry.add("/r/x", ":1.5", "a", "", IDLE),
            Err(Refused::TooMany)
        );
        // A number is never given twice, so a late answer for an old request
        // cannot be taken for a new one's.
        let first = registry.close("/r/1", ":1.5").unwrap();
        let again = registry.add("/r/1", ":1.5", "a", "", IDLE).unwrap();
        assert!(again > first);
    }

    #[test]
    fn reasons_are_one_short_plain_line() {
        assert_eq!(reason("Playing\nsecond line"), "Playing");
        assert_eq!(reason("  a\u{202e}b "), "a\u{fffd}b");
        assert_eq!(reason(&"x".repeat(500)).len(), 200);
        assert_eq!(reason(""), "");
    }

    #[test]
    fn the_question_names_the_program_and_the_reason() {
        let entries = [
            Entry {
                app: "org.editor".into(),
                reason: "Unsaved changes".into(),
                flags: LOGOUT,
            },
            Entry {
                app: String::new(),
                reason: String::new(),
                flags: LOGOUT,
            },
        ];
        assert_eq!(
            describe(&entries),
            "org.editor has asked to stay open: Unsaved changes\nAn application has asked to stay open."
        );
    }
}
