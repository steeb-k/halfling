//! Notifications of halfling's own: they go through the same list and popups
//! as anyone's, and their actions come back to the shell instead of going out
//! on the bus. There is one of each [`Slot`] at a time, and each replaces the
//! one before.
//!
//! Also here: niri's own notification about a screenshot, which is left out
//! while halfling is taking that screenshot and will say so itself.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use halfling_ipc::notification::{Action, Urgency};

use super::Notifications;
use super::image::Image;
use super::markup;
use super::model::{Notification, Signal};

/// Who it is from. No bus name looks like this.
const SENDER: &str = "halfling";

/// What halfling has to say.
#[derive(Debug, Clone, Default)]
pub struct Post {
    pub app_name: &'static str,
    /// An icon name.
    pub icon: &'static str,
    pub summary: String,
    /// Plain text.
    pub body: String,
    pub image: Option<Image>,
    /// Keys and labels. [`super::DEFAULT`] is what a click on it does.
    pub actions: Vec<(&'static str, &'static str)>,
}

type Listener = Rc<dyn Fn(&str)>;

/// What a notification of halfling's is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    Screenshot,
    Recording,
    Wallpaper,
    /// A password or a pairing to be answered.
    Prompt,
    /// Something went wrong with the power button or the lid.
    Power,
    /// Halfling's lock screen stood in for a custom one.
    Lock,
}

const SLOTS: [Slot; 6] = [
    Slot::Screenshot,
    Slot::Recording,
    Slot::Wallpaper,
    Slot::Prompt,
    Slot::Power,
    Slot::Lock,
];

#[derive(Default)]
struct Held {
    id: Cell<Option<u32>>,
    listener: RefCell<Option<Listener>>,
}

#[derive(Default)]
pub(super) struct Own {
    held: [Held; 6],
    /// The screenshot files halfling has asked niri for.
    niris: RefCell<Vec<PathBuf>>,
}

impl Own {
    /// Whether this is niri's, about a file halfling asked for. One about a
    /// picture without a file could be anyone's, and is not left out. niri's
    /// arguments: app "niri", the file's URI as the icon, transient.
    pub(super) fn is_niris(&self, notification: &Notification) -> bool {
        notification.app_name == "niri"
            && notification.summary == "Screenshot captured"
            && notification.transient
            && notification
                .app_icon
                .as_deref()
                .is_some_and(|file| self.niris.borrow().iter().any(|known| known == file))
    }

    fn slot(&self, slot: Slot) -> &Held {
        &self.held[slot as usize]
    }

    fn slot_of(&self, id: u32) -> Option<Slot> {
        SLOTS
            .into_iter()
            .find(|&slot| self.slot(slot).id.get() == Some(id))
    }

    /// Someone on the bus has replaced `id`, which is theirs from now on.
    pub(super) fn taken(&self, id: u32) {
        if let Some(slot) = self.slot_of(id) {
            self.slot(slot).id.set(None);
        }
    }

    /// The actions invoked on our own, and the signals for everyone else.
    pub(super) fn split(&self, signals: &[Signal]) -> (Vec<(Slot, String)>, Vec<Signal>) {
        let (mut invoked, mut others) = (Vec::new(), Vec::new());
        for signal in signals {
            let id = match signal {
                Signal::Closed(id, _) | Signal::Action(id, _) => *id,
            };
            let Some(slot) = self.slot_of(id) else {
                others.push(signal.clone());
                continue;
            };
            // An expired popup is reported closed and stays in the list.
            if let Signal::Action(_, key) = signal {
                invoked.push((slot, key.clone()));
            }
        }
        (invoked, others)
    }

    pub(super) fn heard(&self, slot: Slot, key: &str) {
        let listener = self.slot(slot).listener.borrow().clone();
        if let Some(listener) = listener {
            listener(key);
        }
    }
}

fn notification(post: Post) -> Notification {
    Notification {
        id: 0,
        app_name: post.app_name.to_owned(),
        app_icon: Some(post.icon.to_owned()),
        desktop_entry: None,
        image: post.image,
        image_path: None,
        summary: markup::line(&post.summary, 512),
        // Plain text, so what could read as markup is escaped.
        body: markup::body(
            &post
                .body
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;"),
        ),
        actions: post
            .actions
            .iter()
            .map(|(key, label)| Action {
                key: (*key).to_owned(),
                label: (*label).to_owned(),
            })
            .collect(),
        urgency: Urgency::Normal,
        transient: false,
        // Each action says for itself whether the notification goes.
        resident: true,
        time: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs() as i64),
    }
}

impl Notifications {
    /// Shows `post` in place of the one before in `slot`; `listener` hears its
    /// actions.
    pub fn post(&self, slot: Slot, post: Post, listener: impl Fn(&str) + 'static) {
        let held = self.0.own.slot(slot);
        held.listener.replace(Some(Rc::new(listener)));
        let (id, signals) = {
            let mut center = self.0.center.borrow_mut();
            let replaces = held.id.get().filter(|&id| center.from(id, SENDER));
            center.notify(
                notification(post),
                replaces.unwrap_or(0),
                -1,
                SENDER,
                Instant::now(),
            )
        };
        held.id.set(Some(id));
        self.0.after(&signals);
    }

    /// Dismisses the one in `slot`, if it is still there.
    pub fn dismiss_own(&self, slot: Slot) {
        let own = self.0.own.slot(slot).id.get();
        if let Some(id) = own.filter(|&id| self.0.center.borrow().from(id, SENDER)) {
            self.dismiss(id);
        }
    }

    /// Takes halfling's own popups off the screen, so that they are not in the
    /// next picture of it. They stay in the list.
    pub fn retire_own(&self) {
        for slot in SLOTS {
            let Some(id) = self.0.own.slot(slot).id.get() else {
                continue;
            };
            self.act(|center, now| {
                let signals = if center.from(id, SENDER) {
                    center.retire(id, now)
                } else {
                    Vec::new()
                };
                ((), signals)
            });
        }
    }

    /// The files, by their canonical paths, that niri's notification is to be
    /// left out for.
    pub fn expect_niris(&self, files: Vec<PathBuf>) {
        self.0.own.niris.replace(files);
    }
}

#[cfg(test)]
mod tests {
    use super::super::model::{Center, Reason};
    use super::*;

    #[test]
    fn only_the_screenshot_being_waited_for_is_left_out() {
        let own = Own::default();
        let mut niris = Notification {
            app_name: "niri".into(),
            summary: "Screenshot captured".into(),
            app_icon: Some("/x/shots/a.png".into()),
            transient: true,
            ..Notification::default()
        };
        assert!(!own.is_niris(&niris));
        own.niris.replace(vec!["/x/shots/a.png".into()]);
        assert!(own.is_niris(&niris));
        for others in [Some("/x/shots/b.png".into()), Some("/y/a.png".into()), None] {
            niris.app_icon = others;
            assert!(!own.is_niris(&niris));
        }
        niris.app_icon = Some("/x/shots/a.png".into());
        niris.app_name = "other".into();
        assert!(!own.is_niris(&niris));
    }

    #[test]
    fn its_signals_stay_off_the_bus() {
        let own = Own::default();
        own.slot(Slot::Recording).id.set(Some(4));
        let signals = [
            Signal::Action(4, "open".into()),
            Signal::Closed(4, Reason::Expired),
            Signal::Closed(5, Reason::Dismissed),
        ];
        let (invoked, others) = own.split(&signals);
        assert_eq!(invoked, [(Slot::Recording, "open".to_owned())]);
        assert_eq!(others, [signals[2].clone()]);
        own.taken(4);
        assert_eq!(own.split(&signals).1.len(), 3);
    }

    #[test]
    fn a_post_is_plain_text_and_replaces_only_its_own() {
        let made = notification(Post {
            body: "<b>x</b> & y".into(),
            ..Post::default()
        });
        assert_eq!(made.body.text, "<b>x</b> & y");
        let mut center = Center::new(false);
        let now = Instant::now();
        let (id, _) = center.notify(made, 0, -1, SENDER, now);
        assert!(center.from(id, SENDER) && !center.from(id, ":1.2"));
        center.retire(id, now);
        assert!(center.popups().is_empty());
        assert_eq!(center.history().len(), 1);
    }
}
