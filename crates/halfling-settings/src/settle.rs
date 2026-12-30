//! A number that is still changing is written once it stops. What is still
//! waiting when the window goes is written then, not lost.

use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::time::Duration;

use gtk::glib;

/// How long after the last change.
const SETTLE: Duration = Duration::from_millis(400);

struct Waiting {
    source: glib::SourceId,
    work: Box<dyn FnOnce()>,
}

type Slot = RefCell<Option<Waiting>>;

thread_local! {
    static ALL: RefCell<Vec<Weak<Slot>>> = const { RefCell::new(Vec::new()) };
}

/// One value's wait.
#[derive(Clone, Default)]
pub struct Settle(Rc<Slot>);

impl Settle {
    /// Runs `work` once nothing newer has come for a while.
    pub fn put(&self, work: impl FnOnce() + 'static) {
        self.cancel();
        // Kept alive by the wait, so that a row rebuilt meanwhile loses nothing.
        let slot = self.0.clone();
        let source = glib::timeout_add_local_once(SETTLE, move || {
            let waiting = slot.borrow_mut().take();
            if let Some(waiting) = waiting {
                (waiting.work)();
            }
        });
        self.0.replace(Some(Waiting {
            source,
            work: Box::new(work),
        }));
        ALL.with_borrow_mut(|all| {
            all.retain(|slot| slot.strong_count() > 0);
            if !all.iter().any(|slot| slot.as_ptr() == Rc::as_ptr(&self.0)) {
                all.push(Rc::downgrade(&self.0));
            }
        });
    }

    pub fn is_waiting(&self) -> bool {
        self.0.borrow().is_some()
    }

    /// Forgets what was waiting.
    pub fn cancel(&self) {
        let waiting = self.0.borrow_mut().take();
        if let Some(waiting) = waiting {
            waiting.source.remove();
        }
    }
}

/// Does everything that is waiting, now.
pub fn flush() {
    let all = ALL.with_borrow(Clone::clone);
    for slot in all.iter().filter_map(Weak::upgrade) {
        let waiting = slot.borrow_mut().take();
        if let Some(waiting) = waiting {
            waiting.source.remove();
            (waiting.work)();
        }
    }
}
