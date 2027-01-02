//! What happens to notifications: which are on screen and for how long, which
//! wait, which stay in the list, and what their senders are told. Plain data;
//! the clock is the `now` passed in.

use std::rc::Rc;
use std::time::{Duration, Instant};

use halfling_ipc::notification::{Action, Urgency};

use super::image::Image;
use super::markup::Body;

/// Popups that may wait for a free place, critical ones and others counted
/// apart. The oldest beyond this are only in the list.
const MOST_WAITING: usize = 100;

/// The key of the action that clicking a notification invokes.
pub const DEFAULT: &str = "default";

/// A notification as it arrived, already made safe.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Notification {
    /// Given by [`Center::notify`].
    pub id: u32,
    pub app_name: String,
    /// An icon name or an absolute path.
    pub app_icon: Option<String>,
    pub desktop_entry: Option<String>,
    /// A picture: data sent with it, or an icon name or a path.
    pub image: Option<Image>,
    pub image_path: Option<String>,
    pub summary: String,
    pub body: Body,
    pub actions: Vec<Action>,
    pub urgency: Urgency,
    pub transient: bool,
    pub resident: bool,
    /// Seconds since 1970.
    pub time: i64,
}

impl Notification {
    pub fn has_default(&self) -> bool {
        self.actions.iter().any(|action| action.key == DEFAULT)
    }
}

/// Whose notifications are shown without what is in them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Private {
    pub all: bool,
    /// Names of desktop files without `.desktop`, or of applications.
    pub apps: Vec<String>,
}

/// In place of a summary that is not shown.
const HIDDEN: &str = "New message";

impl Private {
    fn covers(&self, notification: &Notification) -> bool {
        let names = [
            notification.desktop_entry.as_deref(),
            Some(notification.app_name.as_str()),
        ];
        self.all
            || self.apps.iter().any(|app| {
                let app = app.to_lowercase();
                names
                    .iter()
                    .flatten()
                    .any(|name| name.trim_end_matches(".desktop").to_lowercase() == app)
            })
    }
}

/// `n` without who wrote, what, or a picture of either.
fn redacted(n: &Notification) -> Notification {
    Notification {
        summary: HIDDEN.into(),
        body: Body::default(),
        image: None,
        image_path: None,
        // A path may be to the picture of a person.
        app_icon: n.app_icon.clone().filter(|icon| !icon.contains('/')),
        ..n.clone()
    }
}

/// Why a notification ended, with the specification's numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    Expired = 1,
    Dismissed = 2,
    Closed = 3,
}

/// What a sender is to be told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Signal {
    Closed(u32, Reason),
    Action(u32, String),
    /// The xdg-activation token for the action that follows it, sent first so
    /// that the sender can bring its window forward.
    Token(u32, String),
}

/// `signals` with the token put in front of each action invoked, as the
/// Desktop Notifications specification has it. Without a token, as they were.
pub fn with_token(signals: Vec<Signal>, token: Option<&str>) -> Vec<Signal> {
    let Some(token) = token.filter(|token| !token.is_empty()) else {
        return signals;
    };
    let mut told = Vec::with_capacity(signals.len() + 1);
    for signal in signals {
        if let Signal::Action(id, _) = &signal {
            told.push(Signal::Token(*id, token.to_owned()));
        }
        told.push(signal);
    }
    told
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub timeout: Duration,
    pub max_visible: usize,
    pub history_max: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(5),
            max_visible: 3,
            history_max: 50,
        }
    }
}

/// How long a popup stays; `None` until it is dismissed. `expire_timeout` is
/// the sender's: milliseconds, 0 for never and negative for "as configured".
pub fn timeout(expire_timeout: i32, urgency: Urgency, configured: Duration) -> Option<Duration> {
    if urgency == Urgency::Critical {
        return None;
    }
    match u64::try_from(expire_timeout) {
        Ok(0) => None,
        Ok(milliseconds) => Some(Duration::from_millis(milliseconds)),
        Err(_) => Some(configured),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Popup {
    None,
    Waiting,
    Shown {
        /// Time left when it last started running; `None` for no timeout.
        left: Option<Duration>,
        /// `None` while paused.
        since: Option<Instant>,
    },
}

#[derive(Debug)]
struct Entry {
    notification: Rc<Notification>,
    /// The bus name it came from.
    sender: String,
    expire_timeout: i32,
    popup: Popup,
    hovered: bool,
    /// In the list.
    listed: bool,
    /// The sender has been told that it is over.
    closed: bool,
    sender_gone: bool,
    seen: bool,
    /// When it first arrived, and when it last changed, as counts.
    born: u64,
    updated: u64,
}

impl Entry {
    fn critical(&self) -> bool {
        self.notification.urgency == Urgency::Critical
    }

    fn shown(&self) -> bool {
        matches!(self.popup, Popup::Shown { .. })
    }
}

/// One notification as the shell shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    pub notification: Rc<Notification>,
    /// Its actions can still be invoked: the sender is there.
    pub live: bool,
    pub unread: bool,
}

#[derive(Debug, Default)]
pub struct Center {
    limits: Limits,
    private: Private,
    entries: Vec<Entry>,
    last_id: u32,
    count: u64,
    do_not_disturb: bool,
    /// A panel is open: popups that are not critical are out of the way, and
    /// their time stands still.
    held: bool,
    /// Held back for a recording; see [`Center::set_silenced`].
    silenced: bool,
    list_open: bool,
}

impl Center {
    pub fn new(do_not_disturb: bool) -> Self {
        Self {
            do_not_disturb,
            ..Self::default()
        }
    }

    pub fn do_not_disturb(&self) -> bool {
        self.do_not_disturb
    }

    pub fn held(&self) -> bool {
        self.held
    }

    pub fn list_open(&self) -> bool {
        self.list_open
    }

    fn position(&self, id: u32) -> Option<usize> {
        self.entries.iter().position(|e| e.notification.id == id)
    }

    fn free_id(&mut self) -> u32 {
        loop {
            self.last_id = self.last_id.wrapping_add(1);
            if self.last_id != 0 && self.position(self.last_id).is_none() {
                return self.last_id;
            }
        }
    }

    /// Takes in a notification. `replaces` is 0 for a new one. Returns its id
    /// and what senders are to be told.
    pub fn notify(
        &mut self,
        mut notification: Notification,
        replaces: u32,
        expire_timeout: i32,
        sender: &str,
        now: Instant,
    ) -> (u32, Vec<Signal>) {
        let id = if replaces == 0 {
            self.free_id()
        } else {
            replaces
        };
        notification.id = id;
        self.count += 1;
        let count = self.count;
        let quiet = self.quiet() && notification.urgency != Urgency::Critical;
        let listed = !notification.transient;
        let notification = Rc::new(notification);
        let mut entry = Entry {
            notification,
            sender: sender.to_owned(),
            expire_timeout,
            popup: if quiet { Popup::None } else { Popup::Waiting },
            hovered: false,
            listed,
            closed: false,
            sender_gone: false,
            seen: self.list_open,
            born: count,
            updated: count,
        };
        match self.position(id) {
            Some(at) => {
                let old = &self.entries[at];
                entry.born = old.born;
                // A card that is up changes where it is, with its time anew.
                if !quiet && old.shown() {
                    entry.hovered = old.hovered;
                    entry.popup = Popup::Shown {
                        left: timeout(
                            expire_timeout,
                            entry.notification.urgency,
                            self.limits.timeout,
                        ),
                        since: (!self.held && !old.hovered).then_some(now),
                    };
                }
                self.entries[at] = entry;
            }
            None => self.entries.push(entry),
        }
        (id, self.settle(now))
    }

    /// Whether `id` is there and came from `sender`.
    pub fn from(&self, id: u32, sender: &str) -> bool {
        self.position(id)
            .is_some_and(|at| self.entries[at].sender == sender)
    }

    /// Takes a popup off the screen, keeping the notification in the list.
    pub fn retire(&mut self, id: u32, now: Instant) -> Vec<Signal> {
        if let Some(at) = self.position(id) {
            self.entries[at].popup = Popup::None;
        }
        self.settle(now)
    }

    /// The sender takes it back.
    pub fn close(&mut self, id: u32, now: Instant) -> Vec<Signal> {
        self.remove(id, Reason::Closed, now)
    }

    /// The person is done with it. `None` if there is no such notification.
    pub fn dismiss(&mut self, id: u32, now: Instant) -> Option<Vec<Signal>> {
        self.position(id)?;
        Some(self.remove(id, Reason::Dismissed, now))
    }

    fn remove(&mut self, id: u32, reason: Reason, now: Instant) -> Vec<Signal> {
        let Some(at) = self.position(id) else {
            return Vec::new();
        };
        let entry = self.entries.remove(at);
        let mut signals = Vec::new();
        if !entry.closed {
            signals.push(Signal::Closed(id, reason));
        }
        signals.extend(self.settle(now));
        signals
    }

    /// Invokes one of its actions. It goes away unless it is resident.
    pub fn invoke(&mut self, id: u32, key: &str, now: Instant) -> Vec<Signal> {
        let Some(at) = self.position(id) else {
            return Vec::new();
        };
        let entry = &self.entries[at];
        let known = entry.notification.actions.iter().any(|a| a.key == key);
        if !known || entry.sender_gone {
            return Vec::new();
        }
        let mut signals = vec![Signal::Action(id, key.to_owned())];
        if !entry.notification.resident {
            signals.extend(self.remove(id, Reason::Dismissed, now));
        }
        signals
    }

    /// A click on the card itself: the default action if there is one, else it
    /// is dismissed.
    pub fn activate(&mut self, id: u32, now: Instant) -> Vec<Signal> {
        let Some(at) = self.position(id) else {
            return Vec::new();
        };
        let entry = &self.entries[at];
        if entry.notification.has_default() && !entry.sender_gone {
            self.invoke(id, DEFAULT, now)
        } else {
            self.remove(id, Reason::Dismissed, now)
        }
    }

    /// Dismisses everything in the list, and popups that the list was too short
    /// for. Transient ones were never in it.
    pub fn clear(&mut self, now: Instant) -> Vec<Signal> {
        let mut signals = Vec::new();
        self.entries.retain(|entry| {
            let keep = entry.notification.transient;
            if !keep && !entry.closed {
                let id = entry.notification.id;
                signals.push(Signal::Closed(id, Reason::Dismissed));
            }
            keep
        });
        signals.extend(self.settle(now));
        signals
    }

    /// The pointer is on a popup, or has left it.
    pub fn hover(&mut self, id: u32, hovered: bool, now: Instant) {
        if let Some(at) = self.position(id) {
            self.entries[at].hovered = hovered;
            self.run_clocks(now);
        }
    }

    /// Takes all popups but critical ones out of the way, their time standing
    /// still, or brings them back.
    pub fn set_held(&mut self, held: bool, now: Instant) {
        if self.held != held {
            self.held = held;
            // What is not on screen is not under the pointer.
            for entry in self.entries.iter_mut().filter(|e| !e.critical()) {
                entry.hovered = false;
            }
            self.run_clocks(now);
        }
    }

    /// Stops and starts the clocks of the popups as they are paused or not.
    fn run_clocks(&mut self, now: Instant) {
        let held = self.held;
        for entry in &mut self.entries {
            let paused = (held && !entry.critical()) || entry.hovered;
            if let Popup::Shown { left, since } = &mut entry.popup {
                match (*since, paused) {
                    (Some(started), true) => {
                        *left = left.map(|left| {
                            left.saturating_sub(now.saturating_duration_since(started))
                        });
                        *since = None;
                    }
                    (None, false) => *since = Some(now),
                    _ => {}
                }
            }
        }
    }

    pub fn set_do_not_disturb(&mut self, on: bool, now: Instant) -> Vec<Signal> {
        self.do_not_disturb = on;
        self.hush(now)
    }

    /// As Do Not Disturb, but beside it: turning it off leaves that as it was.
    pub fn set_silenced(&mut self, on: bool, now: Instant) -> Vec<Signal> {
        self.silenced = on;
        self.hush(now)
    }

    fn quiet(&self) -> bool {
        self.do_not_disturb || self.silenced
    }

    fn hush(&mut self, now: Instant) -> Vec<Signal> {
        if self.quiet() {
            for entry in &mut self.entries {
                if !entry.critical() {
                    entry.popup = Popup::None;
                    entry.hovered = false;
                }
            }
        }
        self.settle(now)
    }

    /// While the list is open, everything in it has been seen.
    pub fn set_list_open(&mut self, open: bool) {
        self.list_open = open;
        if open {
            for entry in &mut self.entries {
                entry.seen = true;
            }
        }
    }

    pub fn set_limits(&mut self, limits: Limits, now: Instant) -> Vec<Signal> {
        self.limits = limits;
        self.settle(now)
    }

    /// A bus name left: its notifications can no longer be acted on.
    pub fn sender_gone(&mut self, sender: &str) -> bool {
        let mut any = false;
        for entry in &mut self.entries {
            if entry.sender == sender && !entry.sender_gone {
                entry.sender_gone = true;
                any = true;
            }
        }
        any
    }

    /// Takes down the popups whose time is up. They stay in the list.
    pub fn expire(&mut self, now: Instant) -> Vec<Signal> {
        let mut signals = Vec::new();
        for entry in &mut self.entries {
            let Popup::Shown {
                left: Some(left),
                since: Some(since),
            } = entry.popup
            else {
                continue;
            };
            if now.saturating_duration_since(since) >= left {
                entry.popup = Popup::None;
                if !entry.closed {
                    entry.closed = true;
                    let id = entry.notification.id;
                    signals.push(Signal::Closed(id, Reason::Expired));
                }
            }
        }
        signals.extend(self.settle(now));
        signals
    }

    /// When [`Self::expire`] next has something to do.
    pub fn next_deadline(&self) -> Option<Instant> {
        self.entries
            .iter()
            .filter_map(|entry| match entry.popup {
                Popup::Shown {
                    left: Some(left),
                    since: Some(since),
                } => since.checked_add(left),
                _ => None,
            })
            .min()
    }

    /// Brings the list and the popups within their limits, and gives waiting
    /// popups the free places.
    fn settle(&mut self, now: Instant) -> Vec<Signal> {
        // The list: the latest stay.
        let mut listed: Vec<u64> = self
            .entries
            .iter()
            .filter(|e| e.listed)
            .map(|e| e.updated)
            .collect();
        if listed.len() > self.limits.history_max {
            listed.sort_unstable_by(|a, b| b.cmp(a));
            let oldest_kept = self
                .limits
                .history_max
                .checked_sub(1)
                .map_or(u64::MAX, |at| listed[at]);
            for entry in &mut self.entries {
                entry.listed &= entry.updated >= oldest_kept;
            }
        }

        self.fill();

        // The queue: the oldest beyond its length give up their popup.
        for critical in [false, true] {
            let waits = |e: &Entry| e.popup == Popup::Waiting && e.critical() == critical;
            let mut waiting: Vec<u64> = self
                .entries
                .iter()
                .filter(|e| waits(e))
                .map(|e| e.born)
                .collect();
            if waiting.len() > MOST_WAITING {
                waiting.sort_unstable();
                let first_kept = waiting[waiting.len() - MOST_WAITING];
                for entry in &mut self.entries {
                    if waits(entry) && entry.born < first_kept {
                        entry.popup = Popup::None;
                    }
                }
            }
        }

        // What is neither listed nor about to be shown is over.
        let mut signals = Vec::new();
        self.entries.retain(|entry| {
            let keep = entry.listed || entry.popup != Popup::None;
            if !keep && !entry.closed {
                let id = entry.notification.id;
                signals.push(Signal::Closed(id, Reason::Expired));
            }
            keep
        });
        self.run_clocks(now);
        signals
    }

    /// Critical ones go first, and do not wait behind others that are up.
    fn fill(&mut self) {
        let most = self.limits.max_visible;
        loop {
            let shown = self.entries.iter().filter(|e| e.shown()).count();
            // The youngest that may be made to wait.
            let youngest = self
                .entries
                .iter()
                .enumerate()
                .filter(|(_, e)| e.shown() && !e.critical())
                .max_by_key(|(_, e)| e.born)
                .map(|(at, _)| at);
            let next = self
                .entries
                .iter()
                .enumerate()
                .filter(|(_, e)| e.popup == Popup::Waiting)
                .min_by_key(|(_, e)| (!e.critical(), e.born))
                .map(|(at, e)| (at, e.critical()));
            let over = shown > most;
            let displace = shown == most && next.is_some_and(|(_, critical)| critical);
            if over || displace {
                let victim = youngest.or_else(|| {
                    // Only critical ones are up; if there are too many, the
                    // youngest of those waits.
                    over.then(|| {
                        self.entries
                            .iter()
                            .enumerate()
                            .filter(|(_, e)| e.shown())
                            .max_by_key(|(_, e)| e.born)
                            .map(|(at, _)| at)
                    })?
                });
                if let Some(victim) = victim {
                    self.entries[victim].popup = Popup::Waiting;
                    self.entries[victim].hovered = false;
                    continue;
                }
            }
            let Some((at, _)) = next.filter(|_| shown < most) else {
                return;
            };
            let entry = &mut self.entries[at];
            entry.popup = Popup::Shown {
                left: timeout(
                    entry.expire_timeout,
                    entry.notification.urgency,
                    self.limits.timeout,
                ),
                since: None,
            };
        }
    }

    pub fn set_private(&mut self, private: Private) {
        self.private = private;
    }

    fn describe(&self, entry: &Entry) -> Shown {
        // halfling's own have nobody's messages in them.
        let hidden = entry.sender != super::own::SENDER && self.private.covers(&entry.notification);
        Shown {
            notification: if hidden {
                Rc::new(redacted(&entry.notification))
            } else {
                entry.notification.clone()
            },
            live: !entry.sender_gone,
            unread: entry.listed && !entry.seen,
        }
    }

    pub fn get(&self, id: u32) -> Option<Shown> {
        self.position(id).map(|at| self.describe(&self.entries[at]))
    }

    /// The popups on screen, the newest first. Only critical ones while held.
    pub fn popups(&self) -> Vec<Shown> {
        let mut shown: Vec<_> = self
            .entries
            .iter()
            .filter(|e| e.shown() && (!self.held || e.critical()))
            .collect();
        shown.sort_by_key(|e| std::cmp::Reverse(e.born));
        shown.into_iter().map(|e| self.describe(e)).collect()
    }

    /// The list, the latest first.
    pub fn history(&self) -> Vec<Shown> {
        let mut listed: Vec<_> = self.entries.iter().filter(|e| e.listed).collect();
        listed.sort_by_key(|e| std::cmp::Reverse(e.updated));
        listed.into_iter().map(|e| self.describe(e)).collect()
    }

    pub fn unread(&self) -> usize {
        self.entries.iter().filter(|e| e.listed && !e.seen).count()
    }
}

/// The list by application: each application where its latest one is.
pub fn grouped(history: &[Shown]) -> Vec<(&str, Vec<&Shown>)> {
    let mut groups: Vec<(&str, Vec<&Shown>)> = Vec::new();
    for shown in history {
        let app = shown.notification.app_name.as_str();
        match groups.iter_mut().find(|(name, _)| *name == app) {
            Some((_, entries)) => entries.push(shown),
            None => groups.push((app, vec![shown])),
        }
    }
    groups
}

#[cfg(test)]
mod tests;
