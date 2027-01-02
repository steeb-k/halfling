//! halfling as the session's notification server.
//!
//! [`model`] decides what happens, [`markup`] and [`image`] make what was sent
//! safe, and `server` speaks `org.freedesktop.Notifications`.

mod image;
mod markup;
mod model;
mod own;
mod server;

use std::cell::{Cell, RefCell};
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

pub use halfling_ipc::notification::{Action, Entry, Urgency};
pub use image::Image;
pub use markup::Body;
pub use model::{DEFAULT, Limits, Notification, Private, Shown, grouped};
pub use own::{Post, Slot};

use crate::Subscription;
use crate::store::Store;
use model::{Center, Signal, with_token};

const DND_FILE: &str = "notifications.json";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    /// This process holds the bus name.
    pub available: bool,
    pub do_not_disturb: bool,
    pub unread: usize,
    /// On screen now, the newest first.
    pub popups: Vec<Shown>,
    /// The list, the latest first.
    pub history: Vec<Shown>,
}

impl State {
    /// The list as plain data.
    pub fn entries(&self) -> Vec<Entry> {
        self.history.iter().map(entry).collect()
    }
}

/// Characters of a summary and of a body that the listing carries.
const LISTED_SUMMARY: usize = 200;
const LISTED_BODY: usize = 500;

fn entry(shown: &Shown) -> Entry {
    let n = &shown.notification;
    Entry {
        id: n.id,
        app_name: n.app_name.clone(),
        summary: n.summary.chars().take(LISTED_SUMMARY).collect(),
        body: n.body.text.chars().take(LISTED_BODY).collect(),
        urgency: n.urgency,
        time: n.time,
        actions: if shown.live {
            n.actions.clone()
        } else {
            Vec::new()
        },
        unread: shown.unread,
    }
}

struct Inner {
    store: Store<State>,
    center: RefCell<Center>,
    available: Cell<bool>,
    server: RefCell<server::Server>,
    /// Wakes for the next popup to expire.
    timer: RefCell<Option<glib::SourceId>>,
    dnd_file: Option<PathBuf>,
    /// halfling's own notification, and what hears its actions.
    own: own::Own,
}

#[derive(Clone)]
pub struct Notifications(Rc<Inner>);

impl Notifications {
    /// Asks for the bus name, waiting in line behind another server. Do Not
    /// Disturb is remembered in `state_dir`.
    pub(crate) fn new(state_dir: Option<&Path>) -> Self {
        let dnd_file = state_dir.map(|dir| dir.join(DND_FILE));
        let do_not_disturb = dnd_file.as_deref().is_some_and(load_dnd);
        let inner = Rc::new(Inner {
            store: Store::new(),
            center: RefCell::new(Center::new(do_not_disturb)),
            available: Cell::default(),
            server: RefCell::default(),
            timer: RefCell::default(),
            dnd_file,
            own: own::Own::default(),
        });
        let weak = Rc::downgrade(&inner);
        inner
            .store
            .set_reader(move || weak.upgrade().map(|inner| read(&inner)).unwrap_or_default());
        inner.store.invalidate();
        server::own(&inner);
        Self(inner)
    }

    pub fn state(&self) -> State {
        read(&self.0)
    }

    pub fn subscribe(&self, callback: impl Fn(&State) + 'static) -> Subscription {
        self.0.store.subscribe(callback)
    }

    fn act<R>(&self, act: impl FnOnce(&mut Center, Instant) -> (R, Vec<Signal>)) -> R {
        let (result, signals) = act(&mut self.0.center.borrow_mut(), Instant::now());
        self.0.after(&signals);
        result
    }

    /// False if there is no such notification.
    pub fn dismiss(&self, id: u32) -> bool {
        self.act(|center, now| match center.dismiss(id, now) {
            Some(signals) => (true, signals),
            None => (false, Vec::new()),
        })
    }

    pub fn clear(&self) {
        self.act(|center, now| ((), center.clear(now)));
    }

    /// Invokes the action called `key`. `token` is an xdg-activation token for
    /// the click, which the sender is told of first.
    pub fn invoke(&self, id: u32, key: &str, token: Option<&str>) {
        self.act(|center, now| ((), with_token(center.invoke(id, key, now), token)));
    }

    /// A click on the notification itself.
    pub fn activate(&self, id: u32, token: Option<&str>) {
        self.act(|center, now| ((), with_token(center.activate(id, now), token)));
    }

    /// The pointer is on a popup, whose time then stands still.
    pub fn hover(&self, id: u32, hovered: bool) {
        self.act(|center, now| {
            center.hover(id, hovered, now);
            ((), Vec::new())
        });
    }

    /// Takes the popups out of the way of a panel, or brings them back.
    pub fn set_held(&self, held: bool) {
        if self.0.center.borrow().held() == held {
            return;
        }
        self.act(|center, now| {
            center.set_held(held, now);
            ((), Vec::new())
        });
    }

    pub fn set_list_open(&self, open: bool) {
        if self.0.center.borrow().list_open() == open {
            return;
        }
        self.act(|center, _| {
            center.set_list_open(open);
            ((), Vec::new())
        });
    }

    pub fn configure(&self, limits: Limits) {
        self.act(|center, now| ((), center.set_limits(limits, now)));
    }

    /// Whose contents are not shown, from now on and of those there are.
    pub fn set_private(&self, private: Private) {
        self.act(|center, _| {
            center.set_private(private);
            ((), Vec::new())
        });
    }

    pub fn get(&self, id: u32) -> Option<Shown> {
        self.0.center.borrow().get(id)
    }

    /// Holds popups back as Do Not Disturb does, without being it: nothing is
    /// remembered, so it cannot outlive the shell.
    pub fn set_silenced(&self, on: bool) {
        self.act(|center, now| ((), center.set_silenced(on, now)));
    }

    pub fn do_not_disturb(&self) -> bool {
        self.0.center.borrow().do_not_disturb()
    }

    pub fn set_do_not_disturb(&self, on: bool) {
        if let Some(file) = &self.0.dnd_file
            && let Err(error) = save_dnd(file, on)
        {
            log::warn!("Do Not Disturb will not be remembered: {error}");
        }
        self.act(|center, now| ((), center.set_do_not_disturb(on, now)));
    }
}

impl Inner {
    /// Tells senders, sets the clock and tells subscribers.
    fn after(self: &Rc<Self>, signals: &[Signal]) {
        let (invoked, others) = self.own.split(signals);
        self.server.borrow().emit(&others);
        self.schedule();
        self.store.invalidate();
        // Last: what hears it may ask for more.
        for (slot, key) in invoked {
            self.own.heard(slot, &key);
        }
    }

    fn schedule(self: &Rc<Self>) {
        if let Some(timer) = self.timer.borrow_mut().take() {
            timer.remove();
        }
        let Some(deadline) = self.center.borrow().next_deadline() else {
            return;
        };
        // A millisecond late rather than early, so as not to wake twice.
        let wait = deadline.saturating_duration_since(Instant::now()) + Duration::from_millis(1);
        let weak: Weak<Self> = Rc::downgrade(self);
        let timer = glib::timeout_add_local_once(wait, move || {
            let Some(inner) = weak.upgrade() else { return };
            // The source is gone once this runs, and must not be removed.
            inner.timer.borrow_mut().take();
            let signals = inner.center.borrow_mut().expire(Instant::now());
            inner.after(&signals);
        });
        self.timer.replace(Some(timer));
    }
}

fn read(inner: &Inner) -> State {
    let center = inner.center.borrow();
    State {
        available: inner.available.get(),
        do_not_disturb: center.do_not_disturb(),
        unread: center.unread(),
        popups: center.popups(),
        history: center.history(),
    }
}

#[derive(Serialize, Deserialize)]
struct Saved {
    do_not_disturb: bool,
}

/// Off if there is nothing saved, or nothing readable.
fn load_dnd(file: &Path) -> bool {
    let text = match fs::read(file) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return false,
        Err(error) => {
            log::warn!("{}: {error}", file.display());
            return false;
        }
    };
    match serde_json::from_slice::<Saved>(&text) {
        Ok(saved) => saved.do_not_disturb,
        Err(error) => {
            log::warn!("{}: {error}", file.display());
            false
        }
    }
}

/// Replaced in one step.
fn save_dnd(file: &Path, on: bool) -> io::Result<()> {
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    let partial = file.with_extension("tmp");
    let mut to = fs::File::create(&partial)?;
    to.write_all(&serde_json::to_vec(&Saved { do_not_disturb: on })?)?;
    to.sync_all()?;
    fs::rename(partial, file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn do_not_disturb_is_remembered() {
        let dir = std::env::temp_dir().join(format!("halfling-dnd-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let file = dir.join("state").join(DND_FILE);
        assert!(!load_dnd(&file));
        save_dnd(&file, true).unwrap();
        assert!(load_dnd(&file));
        assert!(Center::new(load_dnd(&file)).do_not_disturb());
        save_dnd(&file, false).unwrap();
        assert!(!load_dnd(&file));
        fs::write(&file, "nonsense").unwrap();
        assert!(!load_dnd(&file));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_listing_drops_actions_nobody_would_hear() {
        let shown = Shown {
            notification: Rc::new(Notification {
                id: 1,
                summary: "s".repeat(1000),
                actions: vec![Action {
                    key: "a".into(),
                    label: "A".into(),
                }],
                ..Notification::default()
            }),
            live: false,
            unread: true,
        };
        let listed = entry(&shown);
        assert_eq!(listed.summary.len(), LISTED_SUMMARY);
        assert!(listed.actions.is_empty() && listed.unread);
    }
}
