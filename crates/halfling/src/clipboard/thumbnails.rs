//! Small pictures of the images in the history, decoded off the main loop one
//! at a time, since each can take much memory while it is decoded.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::{Rc, Weak};

use gtk::gdk::gdk_pixbuf::PixbufLoader;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use halfling_services::clipboard::{Data, Entry, dimensions};

/// A thumbnail fits in this.
pub const WIDTH: i32 = 160;
pub const HEIGHT: i32 = 90;
/// Made this much larger, to be sharp on displays with a scale.
const SHARP: i32 = 2;
/// Larger pictures are not decoded at all.
const SIDE: u32 = 16384;
const PIXELS: u64 = 40_000_000;

/// The entry and when its content was set.
pub type Key = (u64, u64);

pub fn key(entry: &Entry) -> Key {
    (entry.id, entry.content)
}

fn fits(width: u32, height: u32) -> bool {
    width <= SIDE && height <= SIDE && u64::from(width) * u64::from(height) <= PIXELS
}

/// Blocks: not for the main loop.
fn decode(data: &[u8]) -> Option<gdk::Texture> {
    let (width, height) = dimensions(data)?;
    if !fits(width, height) {
        return None;
    }
    let loader = PixbufLoader::new();
    loader.connect_size_prepared(|loader, width, height| {
        // The header may not have told the truth; no size stops the loading.
        if !fits(width.max(0) as u32, height.max(0) as u32) {
            loader.set_size(0, 0);
            return;
        }
        let scale = (f64::from(WIDTH * SHARP) / f64::from(width))
            .min(f64::from(HEIGHT * SHARP) / f64::from(height))
            .min(1.0);
        let side = |side: i32| ((f64::from(side) * scale).round() as i32).max(1);
        loader.set_size(side(width), side(height));
    });
    let written = loader.write(data);
    // Closed whatever came of writing.
    let closed = loader.close();
    written.ok()?;
    closed.ok()?;
    Some(gdk::Texture::for_pixbuf(&loader.pixbuf()?))
}

/// The picture at the size it is shown at, which is less than it has pixels.
pub fn sized(texture: &gdk::Texture) -> Option<gdk::Paintable> {
    let (width, height) = (texture.width() as f32, texture.height() as f32);
    let scale = (WIDTH as f32 / width).min(HEIGHT as f32 / height).min(1.0);
    let (width, height) = (width * scale, height * scale);
    let snapshot = gtk::Snapshot::new();
    snapshot.append_scaled_texture(
        texture,
        gtk::gsk::ScalingFilter::Trilinear,
        &gtk::graphene::Rect::new(0.0, 0.0, width, height),
    );
    snapshot.to_paintable(Some(&gtk::graphene::Size::new(width, height)))
}

/// Told when a picture has been made, or could not be.
type Done = Box<dyn Fn(Key, Option<&gdk::Texture>)>;

#[derive(Default)]
struct Inner {
    /// `None` for what is no picture.
    made: HashMap<Key, Option<gdk::Texture>>,
    wanted: VecDeque<(Key, Data)>,
    queued: HashSet<Key>,
    busy: bool,
    done: Option<Rc<Done>>,
}

#[derive(Clone, Default)]
pub struct Thumbnails(Rc<RefCell<Inner>>);

impl Thumbnails {
    pub fn on_done(&self, done: impl Fn(Key, Option<&gdk::Texture>) + 'static) {
        self.0.borrow_mut().done = Some(Rc::new(Box::new(done)));
    }

    /// The picture of an image entry if there is one already; else it is made.
    pub fn get(&self, entry: &Entry) -> Option<Option<gdk::Texture>> {
        let key = key(entry);
        let data = entry.image()?.data.clone();
        let mut inner = self.0.borrow_mut();
        if let Some(made) = inner.made.get(&key) {
            return Some(made.clone());
        }
        if inner.queued.insert(key) {
            inner.wanted.push_back((key, data));
        }
        drop(inner);
        next(Rc::downgrade(&self.0));
        None
    }

    /// Forgets the pictures of entries that are gone.
    pub fn keep(&self, entries: &[std::sync::Arc<Entry>]) {
        let there: HashSet<Key> = entries.iter().map(|entry| key(entry)).collect();
        let mut inner = self.0.borrow_mut();
        inner.made.retain(|key, _| there.contains(key));
        inner.wanted.retain(|(key, _)| there.contains(key));
        let waiting: HashSet<Key> = inner.wanted.iter().map(|(key, _)| *key).collect();
        inner.queued.retain(|key| waiting.contains(key));
    }
}

fn next(weak: Weak<RefCell<Inner>>) {
    let Some(inner) = weak.upgrade() else { return };
    let (key, data) = {
        let mut inner = inner.borrow_mut();
        if inner.busy {
            return;
        }
        // The last asked for is what is on screen now.
        let Some(job) = inner.wanted.pop_back() else {
            return;
        };
        inner.busy = true;
        job
    };
    glib::spawn_future_local(async move {
        let texture = gio::spawn_blocking(move || decode(&data.0))
            .await
            .ok()
            .flatten();
        let Some(inner) = weak.upgrade() else { return };
        let done = {
            let mut inner = inner.borrow_mut();
            inner.busy = false;
            inner.queued.remove(&key);
            inner.made.insert(key, texture.clone());
            inner.done.clone()
        };
        if let Some(done) = done {
            done(key, texture.as_ref());
        }
        next(weak);
    });
}
