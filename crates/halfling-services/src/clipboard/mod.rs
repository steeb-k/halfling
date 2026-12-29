//! The clipboard history: what was copied, offered back.
//!
//! A thread of its own watches the clipboard, keeps it alive, and keeps the
//! history and its files (`engine`, `wayland`). The handle here holds the last
//! state it sent and passes it what is asked for.

mod engine;
mod keeper;
mod model;
mod offer;
mod store;
mod transfer;
mod wayland;

use std::cell::RefCell;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc;
use std::thread;

use futures_util::StreamExt as _;
use rustix::pipe::{PipeFlags, pipe_with};

pub use model::{Data, Entry, Format, HTML, Kind, Preview, TEXT, URIS, dimensions, listed};

use crate::store::Store;
use crate::{Error, Subscription};
use engine::{Command, Engine};

/// What the `[clipboard]` config says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Settings {
    pub enabled: bool,
    pub persist: bool,
    pub max_entries: u32,
    pub max_text_bytes: u32,
    pub max_image_bytes: u32,
    pub images: bool,
    pub keep_alive: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    /// The history has been read.
    pub ready: bool,
    /// The clipboard can be watched and set.
    pub available: bool,
    /// What is copied is being recorded.
    pub enabled: bool,
    /// The latest first.
    pub entries: Arc<Vec<Arc<Entry>>>,
}

impl State {
    pub fn get(&self, id: u64) -> Option<&Arc<Entry>> {
        self.entries.iter().find(|entry| entry.id == id)
    }
}

struct Thread {
    commands: mpsc::Sender<Command>,
    wake: OwnedFd,
}

struct Inner {
    store: Store<State>,
    state_dir: Option<PathBuf>,
    thread: RefCell<Option<Thread>>,
}

#[derive(Clone)]
pub struct Clipboard(Rc<Inner>);

impl Clipboard {
    /// Does nothing until first configured.
    pub(crate) fn new(state_dir: Option<&Path>) -> Self {
        Self(Rc::new(Inner {
            store: Store::new(),
            state_dir: state_dir.map(Path::to_owned),
            thread: RefCell::default(),
        }))
    }

    /// Applies the settings, starting to watch the first time.
    pub fn configure(&self, settings: Settings) {
        if self.0.thread.borrow().is_none() {
            match self.start() {
                Ok(thread) => *self.0.thread.borrow_mut() = Some(thread),
                Err(error) => {
                    log::error!("there is no clipboard history: {error}");
                    return;
                }
            }
        }
        self.tell(Command::Configure(settings));
    }

    fn start(&self) -> std::io::Result<Thread> {
        let (commands, inbox) = mpsc::channel();
        let (woken, wake) = pipe_with(PipeFlags::CLOEXEC | PipeFlags::NONBLOCK)?;
        let (publish, mut states) = futures_channel::mpsc::unbounded();
        let engine = Engine::new(self.0.state_dir.as_deref(), std::process::id().into());
        thread::Builder::new()
            .name("clipboard".into())
            .spawn(move || {
                wayland::run(engine, &inbox, &woken, |state| {
                    // Fails only during shutdown.
                    let _ = publish.unbounded_send(state);
                });
            })?;
        let store = self.0.store.clone();
        glib::MainContext::ref_thread_default().spawn_local(async move {
            while let Some(state) = states.next().await {
                store.publish(state);
            }
        });
        Ok(Thread { commands, wake })
    }

    fn tell(&self, command: Command) {
        if let Some(thread) = self.0.thread.borrow().as_ref()
            && thread.commands.send(command).is_ok()
        {
            // A full pipe will wake it as well.
            let _ = rustix::io::write(&thread.wake, &[0]);
        }
    }

    pub fn state(&self) -> State {
        self.0.store.get()
    }

    pub fn subscribe(&self, callback: impl Fn(&State) + 'static) -> Subscription {
        self.0.store.subscribe(callback)
    }

    fn entry(&self, id: u64) -> Result<(), Error> {
        match self.state().get(id) {
            Some(_) => Ok(()),
            None => Err(Error::Invalid(format!("there is no clipboard entry {id}"))),
        }
    }

    /// Puts an entry on the clipboard, and moves it to the top.
    pub fn choose(&self, id: u64) -> Result<(), Error> {
        if !self.state().available {
            return Err(Error::Unavailable("the clipboard cannot be reached"));
        }
        self.entry(id)?;
        self.tell(Command::Choose(id));
        Ok(())
    }

    pub fn delete(&self, id: u64) -> Result<(), Error> {
        self.entry(id)?;
        self.tell(Command::Delete(id));
        Ok(())
    }

    pub fn set_pinned(&self, id: u64, pinned: bool) -> Result<(), Error> {
        self.entry(id)?;
        self.tell(Command::Pin(id, pinned));
        Ok(())
    }

    /// Removes all that is not pinned.
    pub fn clear(&self) {
        self.tell(Command::Clear);
    }

    /// Puts a PNG on the clipboard.
    pub fn put_png(&self, png: Vec<u8>) -> Result<(), Error> {
        if !self.state().available {
            return Err(Error::Unavailable("the clipboard cannot be reached"));
        }
        self.tell(Command::Put(png.into()));
        Ok(())
    }

    /// The screenshot niri just took is not to stay on the clipboard: what was
    /// there before is put back, as far as it was recorded.
    pub fn undo_screenshot(&self) {
        self.tell(Command::UndoScreenshot);
    }
}
