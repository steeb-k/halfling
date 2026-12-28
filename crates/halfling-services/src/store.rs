//! A topic's current state and who wants to hear about it.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

/// Bursts of notifications within this become one update.
const COALESCE: Duration = Duration::from_millis(30);

type Callback<S> = Rc<dyn Fn(&S)>;

struct Inner<S> {
    state: RefCell<S>,
    subscribers: RefCell<Vec<(u64, Callback<S>)>>,
    next_id: Cell<u64>,
    /// A refresh is already on its way.
    scheduled: Cell<bool>,
    reader: RefCell<Option<Rc<dyn Fn() -> S>>>,
}

/// Holds a state, reads it again when told that something changed, and tells
/// subscribers when it really did.
pub(crate) struct Store<S>(Rc<Inner<S>>);

impl<S> Clone for Store<S> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<S: Clone + PartialEq + Default + 'static> Store<S> {
    pub fn new() -> Self {
        Self(Rc::new(Inner {
            state: RefCell::default(),
            subscribers: RefCell::default(),
            next_id: Cell::new(0),
            scheduled: Cell::new(false),
            reader: RefCell::default(),
        }))
    }

    /// Sets how the state is read from its source.
    pub fn set_reader(&self, reader: impl Fn() -> S + 'static) {
        *self.0.reader.borrow_mut() = Some(Rc::new(reader));
    }

    pub fn get(&self) -> S {
        self.0.state.borrow().clone()
    }

    /// Calls `callback` with each new state, until the result is dropped.
    pub fn subscribe(&self, callback: impl Fn(&S) + 'static) -> Subscription {
        let id = self.0.next_id.get();
        self.0.next_id.set(id + 1);
        self.0
            .subscribers
            .borrow_mut()
            .push((id, Rc::new(callback)));
        let inner: Weak<Inner<S>> = Rc::downgrade(&self.0);
        Subscription(Some(Box::new(move || {
            if let Some(inner) = inner.upgrade() {
                inner.subscribers.borrow_mut().retain(|(n, _)| *n != id);
            }
        })))
    }

    /// Stores `state` and tells subscribers, unless nothing changed.
    pub fn publish(&self, state: S) {
        if *self.0.state.borrow() == state {
            return;
        }
        self.0.state.replace(state.clone());
        // Taken out first: a callback may subscribe or act on the service.
        let callbacks: Vec<_> = self
            .0
            .subscribers
            .borrow()
            .iter()
            .map(|(_, callback)| callback.clone())
            .collect();
        for callback in callbacks {
            callback(&state);
        }
    }

    /// Reads and publishes now.
    pub fn refresh(&self) {
        let reader = self.0.reader.borrow().clone();
        if let Some(reader) = reader {
            self.publish(reader());
        }
    }

    /// Something changed: refresh shortly, once however often this is called
    /// before then.
    pub fn invalidate(&self) {
        if self.0.scheduled.replace(true) {
            return;
        }
        let store = Rc::downgrade(&self.0);
        glib::MainContext::ref_thread_default().spawn_local(async move {
            glib::timeout_future(COALESCE).await;
            if let Some(inner) = store.upgrade() {
                inner.scheduled.set(false);
                Store(inner).refresh();
            }
        });
    }

    /// Refreshes after `delay`, whatever else happens in between.
    pub fn refresh_after(&self, delay: Duration) {
        let store = Rc::downgrade(&self.0);
        glib::MainContext::ref_thread_default().spawn_local(async move {
            glib::timeout_future(delay).await;
            if let Some(inner) = store.upgrade() {
                Store(inner).refresh();
            }
        });
    }

    /// A weak way back, for signal handlers on objects the service holds.
    pub fn notifier(&self) -> impl Fn() + Clone + 'static {
        let store = Rc::downgrade(&self.0);
        move || {
            if let Some(inner) = store.upgrade() {
                Store(inner).invalidate();
            }
        }
    }
}

/// Ends the subscription when dropped.
#[must_use = "dropping this unsubscribes"]
pub struct Subscription(Option<Box<dyn FnOnce()>>);

impl Drop for Subscription {
    fn drop(&mut self) {
        if let Some(cancel) = self.0.take() {
            cancel();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    /// Records what a subscriber was given.
    fn record(store: &Store<u32>) -> (Rc<RefCell<Vec<u32>>>, Subscription) {
        let seen = Rc::new(RefCell::new(Vec::new()));
        let sink = seen.clone();
        let subscription = store.subscribe(move |n| sink.borrow_mut().push(*n));
        (seen, subscription)
    }

    #[test]
    fn only_changes_are_published_and_dropping_unsubscribes() {
        let store = Store::<u32>::new();
        let (seen, subscription) = record(&store);
        for n in [0, 1, 1, 2] {
            store.publish(n);
        }
        assert_eq!(*seen.borrow(), [1, 2]);
        drop(subscription);
        store.publish(3);
        assert_eq!(*seen.borrow(), [1, 2]);
        assert_eq!(store.get(), 3);
    }

    #[test]
    fn a_burst_of_changes_is_one_update() {
        let context = glib::MainContext::new();
        context
            .with_thread_default(|| {
                let store = Store::<u32>::new();
                let source = Rc::new(Cell::new(0));
                let value = source.clone();
                store.set_reader(move || value.get());
                let (seen, _subscription) = record(&store);
                let changed = store.notifier();
                for n in 1..=50 {
                    source.set(n);
                    changed();
                }
                assert!(seen.borrow().is_empty());
                let start = Instant::now();
                while seen.borrow().is_empty() && start.elapsed() < Duration::from_secs(5) {
                    context.iteration(true);
                }
                assert_eq!(*seen.borrow(), [50]);
            })
            .unwrap();
    }
}
