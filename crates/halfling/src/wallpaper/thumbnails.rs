//! The small pictures of the browser: made off the main loop one at a time,
//! those on screen first, kept on disk, and only a couple of hundred of them
//! in memory.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::DirBuilder;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::time::Duration;

use gtk::gdk::gdk_pixbuf::{Colorspace, Pixbuf};
use gtk::{gdk, gio, glib};
use halfling_config::Accent;
use halfling_config::wallpaper::{Fit, GENERATED};
use halfling_screen::generated;
use halfling_screen::picture::{self, Limits};
use halfling_services::wallpaper::cache;

/// The size of the files, twice the tile's so as to be sharp at a scale of 2.
pub const PIXELS: (u32, u32) = (280, 176);
/// Textures kept while the browser is open.
const IN_MEMORY: usize = 240;
/// Small pictures made between cleanings of the cache.
const CLEAN_EVERY: usize = 200;
/// The longest one is waited for; it is made to the end all the same, and found
/// in the cache the next time.
const LONGEST: Duration = Duration::from_secs(5);
/// What the cache's own files are read within.
const OWN: Limits = Limits {
    bytes: 1 << 20,
    side: 512,
    pixels: 512 * 512,
};

/// `$XDG_CACHE_HOME/halfling/wallpapers`.
pub fn directory() -> Option<PathBuf> {
    let absolute = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    let cache =
        absolute("XDG_CACHE_HOME").or_else(|| absolute("HOME").map(|home| home.join(".cache")))?;
    Some(cache.join("halfling/wallpapers"))
}

/// The logical width the tile of the generated wallpaper is a small picture
/// of.
const SCREEN: f64 = 1280.0;

/// The logo is lifted by this much of it: a wide tile cuts off the lower edge,
/// and the check mark sits in the corner.
const LIFTED: u32 = 190;

/// The generated wallpaper's tile: drawn anew each time, never kept on disk.
pub fn generated_spec(seed: u32, accent: Accent) -> generated::Spec {
    let scale = f64::from(PIXELS.0) / SCREEN;
    generated::Spec::new(PIXELS, scale, seed, accent).reserving((0, LIFTED))
}

/// Blocks: the small picture of `path`, from the cache or made now. The flag
/// says that the cache has a new file.
fn make(path: &Path, dir: Option<&Path>) -> (Option<gdk::Texture>, bool) {
    let Some(stamp) = picture::stamp(path) else {
        return (None, false);
    };
    let cached = dir.map(|dir| {
        let name = cache::name(path, stamp.size, stamp.modified);
        (dir, dir.join(&name), name)
    });
    if let Some((_, file, _)) = &cached
        && let Ok((data, _)) = picture::read_file(file, OWN.bytes)
        && let Ok(found) = picture::decode(&data, false, OWN, Box::new(|_, _, _| 1.0))
    {
        cache::used(file);
        return (Some(gdk::Texture::for_pixbuf(&found.pixbuf)), false);
    }
    let Ok((canvas, _)) = picture::render(path, Fit::Fill, PIXELS, [0x80; 3], 1.0) else {
        return (None, false);
    };
    let mut made = false;
    if let Some((dir, _, name)) = cached {
        let pixbuf = Pixbuf::from_bytes(
            &glib::Bytes::from(&canvas.data),
            Colorspace::Rgb,
            false,
            8,
            canvas.width as i32,
            canvas.height as i32,
            canvas.width as i32 * 3,
        );
        match pixbuf.save_to_bufferv("jpeg", &[("quality", "82")]) {
            Ok(data) => {
                let stored = DirBuilder::new()
                    .recursive(true)
                    .mode(0o700)
                    .create(dir)
                    .and_then(|()| cache::store(dir, &name, &data));
                match stored {
                    Ok(()) => made = true,
                    Err(error) => log::debug!("{}: {error}", dir.display()),
                }
            }
            Err(error) => log::debug!("cannot write a small picture: {error}"),
        }
    }
    (Some(canvas.texture()), made)
}

/// Cleans the cache, on another thread.
pub fn clean() {
    if let Some(dir) = directory() {
        gio::spawn_blocking(move || cache::clean(&dir, cache::MOST_BYTES, cache::MOST_FILES));
    }
}

/// Told when a small picture has been made, or could not be.
type Done = Box<dyn Fn(&Path, Option<&gdk::Texture>)>;
/// Whether a file's tile is on screen.
type OnScreen = Box<dyn Fn(&Path) -> bool>;

#[derive(Default)]
struct Inner {
    /// What the generated wallpaper's tile is drawn from.
    generated: Option<generated::Spec>,
    /// `None` for what is no picture.
    made: HashMap<PathBuf, Option<gdk::Texture>>,
    /// The order they were made in, the oldest first.
    order: VecDeque<PathBuf>,
    wanted: Vec<PathBuf>,
    queued: HashSet<PathBuf>,
    /// Still being made, and no longer waited for.
    slow: HashSet<PathBuf>,
    busy: bool,
    done: Option<Rc<Done>>,
    on_screen: Option<Rc<OnScreen>>,
}

#[derive(Clone, Default)]
pub struct Thumbnails {
    inner: Rc<RefCell<Inner>>,
    stored: Rc<Cell<usize>>,
}

impl Thumbnails {
    pub fn connect(
        &self,
        done: impl Fn(&Path, Option<&gdk::Texture>) + 'static,
        on_screen: impl Fn(&Path) -> bool + 'static,
    ) {
        let mut inner = self.inner.borrow_mut();
        inner.done = Some(Rc::new(Box::new(done)));
        inner.on_screen = Some(Rc::new(Box::new(on_screen)));
    }

    /// The arrangement and accent of the generated wallpaper's tile. Drawn at
    /// once: it is a few milliseconds' work.
    pub fn set_generated(&self, spec: generated::Spec) {
        let mut inner = self.inner.borrow_mut();
        if inner.generated.replace(spec) != Some(spec) {
            inner.made.remove(Path::new(GENERATED));
            inner.order.retain(|path| path != Path::new(GENERATED));
        }
    }

    /// The small picture if there is one already; else it is made.
    pub fn get(&self, path: &Path) -> Option<Option<gdk::Texture>> {
        let mut inner = self.inner.borrow_mut();
        if path == Path::new(GENERATED) {
            let spec = inner.generated?;
            let made = inner
                .made
                .entry(path.to_owned())
                .or_insert_with(|| generated::render(&spec).map(|canvas| canvas.texture()));
            return Some(made.clone());
        }
        if let Some(made) = inner.made.get(path) {
            return Some(made.clone());
        }
        if inner.slow.contains(path) {
            return Some(None);
        }
        if inner.queued.insert(path.to_owned()) {
            inner.wanted.push(path.to_owned());
        }
        drop(inner);
        self.next();
        None
    }

    /// A tile no longer shows `path`.
    pub fn unwanted(&self, path: &Path) {
        let mut inner = self.inner.borrow_mut();
        if let Some(at) = inner.wanted.iter().position(|wanted| wanted == path) {
            inner.wanted.remove(at);
            inner.queued.remove(path);
        }
    }

    /// Lets every texture go; the files stay.
    pub fn forget(&self) {
        let mut inner = self.inner.borrow_mut();
        inner.made.clear();
        inner.order.clear();
        inner.wanted.clear();
        inner.queued.clear();
    }

    fn next(&self) {
        let (on_screen, wanted) = {
            let inner = self.inner.borrow();
            if inner.busy || inner.wanted.is_empty() {
                return;
            }
            (inner.on_screen.clone(), inner.wanted.clone())
        };
        // Outside the borrow: it looks at widgets.
        let at = on_screen
            .and_then(|seen| wanted.iter().position(|path| seen(path)))
            .unwrap_or(0);
        let path = {
            let mut inner = self.inner.borrow_mut();
            inner.busy = true;
            inner.wanted.remove(at)
        };
        let weak: Weak<RefCell<Inner>> = Rc::downgrade(&self.inner);
        let stored = self.stored.clone();
        glib::spawn_future_local(async move {
            let (file, dir) = (path.clone(), directory());
            let mut making = Box::pin(gio::spawn_blocking(move || make(&file, dir.as_deref())));
            let answer = glib::future_with_timeout(LONGEST, making.as_mut()).await;
            if answer.is_err()
                && let Some(inner) = weak.upgrade()
            {
                inner.borrow_mut().slow.insert(path.clone());
                let (weak, path) = (weak.clone(), path.clone());
                glib::spawn_future_local(async move {
                    let _ = making.await;
                    if let Some(inner) = weak.upgrade() {
                        inner.borrow_mut().slow.remove(&path);
                    }
                });
            }
            let (texture, made) = answer.ok().and_then(Result::ok).unwrap_or((None, false));
            if made {
                stored.set(stored.get() + 1);
                if stored.get().is_multiple_of(CLEAN_EVERY) {
                    clean();
                }
            }
            let Some(inner) = weak.upgrade() else { return };
            let done = {
                let mut inner = inner.borrow_mut();
                inner.busy = false;
                // Not for a browser that has closed meanwhile.
                if inner.queued.remove(&path) {
                    inner.made.insert(path.clone(), texture.clone());
                    inner.order.push_back(path.clone());
                    while inner.order.len() > IN_MEMORY {
                        if let Some(oldest) = inner.order.pop_front() {
                            inner.made.remove(&oldest);
                        }
                    }
                    inner.done.clone()
                } else {
                    None
                }
            };
            if let Some(done) = done {
                done(&path, texture.as_ref());
            }
            Thumbnails { inner, stored }.next();
        });
    }
}
