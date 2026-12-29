//! A notification of halfling's own: it goes through the same list and popups
//! as anyone's, and its actions come back to the shell instead of going out on
//! the bus. There is one at a time, and each replaces the one before.
//!
//! Also here: niri's own notification about a screenshot, which is left out
//! while halfling is taking that screenshot and will say so itself.

use std::cell::{Cell, RefCell};
use std::path::Path;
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

/// Which notifications of niri's about screenshots are halfling's to say.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Niris {
    /// One without a file may be being waited for.
    pub any_unsaved: bool,
    /// The file's name is not halfling's to know: any is.
    pub any_file: bool,
    /// The names of the files asked for.
    pub files: Vec<String>,
}

impl Niris {
    /// Whether niri's notification, naming `file` or none, is one of these.
    fn expects(&self, file: Option<&str>) -> bool {
        match file.and_then(|path| Path::new(path).file_name()) {
            Some(name) => self.any_file || self.files.iter().any(|known| name == known.as_str()),
            None => self.any_unsaved,
        }
    }
}

type Listener = Rc<dyn Fn(&str)>;

#[derive(Default)]
pub(super) struct Own {
    id: Cell<Option<u32>>,
    listener: RefCell<Option<Listener>>,
    niris: RefCell<Niris>,
}

impl Own {
    /// niri's arguments: app "niri", the file's URI as the icon, transient.
    pub(super) fn is_niris(&self, notification: &Notification) -> bool {
        notification.app_name == "niri"
            && notification.summary == "Screenshot captured"
            && notification.transient
            && self
                .niris
                .borrow()
                .expects(notification.app_icon.as_deref())
    }

    /// Someone on the bus has replaced `id`, which is theirs from now on.
    pub(super) fn taken(&self, id: u32) {
        if self.id.get() == Some(id) {
            self.id.set(None);
        }
    }

    /// The actions invoked on our own, and the signals for everyone else.
    pub(super) fn split(&self, signals: &[Signal]) -> (Vec<String>, Vec<Signal>) {
        let (mut invoked, mut others) = (Vec::new(), Vec::new());
        for signal in signals {
            let id = match signal {
                Signal::Closed(id, _) | Signal::Action(id, _) => *id,
            };
            if self.id.get() != Some(id) {
                others.push(signal.clone());
                continue;
            }
            // An expired popup is reported closed and stays in the list.
            if let Signal::Action(_, key) = signal {
                invoked.push(key.clone());
            }
        }
        (invoked, others)
    }

    pub(super) fn heard(&self, key: &str) {
        let listener = self.listener.borrow().clone();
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
    /// Shows `post` in place of the one before; `listener` hears its actions.
    pub fn post(&self, post: Post, listener: impl Fn(&str) + 'static) {
        let own = &self.0.own;
        own.listener.replace(Some(Rc::new(listener)));
        let (id, signals) = {
            let mut center = self.0.center.borrow_mut();
            let replaces = own.id.get().filter(|&id| center.from(id, SENDER));
            center.notify(
                notification(post),
                replaces.unwrap_or(0),
                -1,
                SENDER,
                Instant::now(),
            )
        };
        own.id.set(Some(id));
        self.0.after(&signals);
    }

    /// Dismisses halfling's own, if it is still there.
    pub fn dismiss_own(&self) {
        let own = self.0.own.id.get();
        if let Some(id) = own.filter(|&id| self.0.center.borrow().from(id, SENDER)) {
            self.dismiss(id);
        }
    }

    /// Takes halfling's own popup off the screen, so that it is not in the
    /// next picture of it. It stays in the list.
    pub fn retire_own(&self) {
        let Some(id) = self.0.own.id.get() else {
            return;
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

    /// Which of niri's screenshot notifications to leave out.
    pub fn expect_niris(&self, expected: Niris) {
        self.0.own.niris.replace(expected);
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
        own.niris.replace(Niris {
            files: vec!["a.png".into()],
            ..Niris::default()
        });
        assert!(own.is_niris(&niris));
        niris.app_icon = Some("/x/shots/b.png".into());
        assert!(!own.is_niris(&niris));
        niris.app_icon = None;
        assert!(!own.is_niris(&niris));
        own.niris.borrow_mut().any_unsaved = true;
        assert!(own.is_niris(&niris));
        niris.app_name = "other".into();
        assert!(!own.is_niris(&niris));
    }

    #[test]
    fn its_signals_stay_off_the_bus() {
        let own = Own::default();
        own.id.set(Some(4));
        let signals = [
            Signal::Action(4, "open".into()),
            Signal::Closed(4, Reason::Expired),
            Signal::Closed(5, Reason::Dismissed),
        ];
        let (invoked, others) = own.split(&signals);
        assert_eq!(invoked, ["open"]);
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
