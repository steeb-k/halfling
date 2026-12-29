//! Everything the clipboard thread does, apart from speaking the protocol: it
//! is told what the compositor said and says what to tell it back. It owns the
//! history, the files and the pipes.

use std::collections::HashMap;
use std::os::fd::{BorrowedFd, OwnedFd};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustix::event::PollFlags;

use super::keeper::{Keeper, Kept};
use super::model::{Data, Entry, Format, History, TEXT};
use super::offer::{self, Role, Skip, TEXT_NAMES, Want};
use super::store::Disk;
use super::transfer::{Incoming, Outgoing};
use super::{Settings, State};

/// How long the clipboard has to stay empty before the newest entry is offered:
/// some programs empty it just before they fill it.
const SETTLE: Duration = Duration::from_millis(200);
/// Copies being read, and pastes being written, at once.
const CAPTURES: usize = 8;
const SENDS: usize = 32;
/// The most that all unpinned entries together may take.
const BUDGET: usize = 256 * 1024 * 1024;
/// How long after the files could not be written that is tried again.
const SAVE_AGAIN: Duration = Duration::from_secs(60);
/// niri offers a screenshot as this and nothing else.
const PNG: &str = "image/png";
/// How long ago a screenshot may have been offered and still be taken back,
/// and how long one that is announced first is waited for.
const SHOT_PAST: Duration = Duration::from_secs(10);
const SHOT_COMING: Duration = Duration::from_secs(2);
/// A type of our own on each offer, to know it by when it comes back.
const MARKER: &str = "application/x-halfling-clipboard;offer=";

/// What the shell asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Configure(Settings),
    /// Offer this entry, and move it to the top.
    Choose(u64),
    Delete(u64),
    Pin(u64, bool),
    Clear,
    /// Offer this PNG, and record it.
    Put(Data),
    /// The picture niri just copied was not wanted: forget it and offer what
    /// was there before.
    UndoScreenshot,
}

/// What the compositor is to be told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Set the clipboard to an offer of these types, numbered `serial`.
    Offer { serial: u64, mimes: Vec<String> },
    /// Take the offer back.
    Withdraw,
    /// Leave nothing on the clipboard, whoever holds it.
    Empty,
}

/// The last offer from elsewhere of a PNG and nothing else.
struct Shot {
    token: u64,
    /// What it took the place of.
    before: Kept,
    /// The entry made for it, if it was new to the history.
    added: Option<u64>,
    at: Instant,
}

struct Part {
    want: Want,
    reading: Option<Incoming>,
    data: Option<Vec<u8>>,
}

struct Capture {
    token: u64,
    seq: u64,
    parts: Vec<Part>,
}

pub struct Engine {
    /// `None` until first configured: nothing is read or written before.
    settings: Option<Settings>,
    history: History,
    keeper: Keeper,
    disk: Option<Disk>,
    captures: Vec<Capture>,
    sends: Vec<Outgoing>,
    /// The entries of our offers that may still be asked for.
    offers: HashMap<u64, Arc<Entry>>,
    actions: Vec<Action>,
    restore_at: Option<Instant>,
    /// Tells our offers from another halfling's.
    nonce: u64,
    available: bool,
    /// The files are behind the history.
    unsaved: bool,
    /// They could not be brought up to it, and that is tried again then.
    save_again_at: Option<Instant>,
    /// The shell is behind.
    untold: bool,
    shot: Option<Shot>,
    /// An announced screenshot is to be undone when it arrives by then.
    undo_until: Option<Instant>,
}

impl Engine {
    pub fn new(state_dir: Option<&Path>, nonce: u64) -> Self {
        Self {
            settings: None,
            history: History::default(),
            keeper: Keeper::default(),
            disk: state_dir.map(Disk::new),
            captures: Vec::new(),
            sends: Vec::new(),
            offers: HashMap::new(),
            actions: Vec::new(),
            restore_at: None,
            nonce,
            available: false,
            unsaved: false,
            save_again_at: None,
            untold: true,
            shot: None,
            undo_until: None,
        }
    }

    pub fn configured(&self) -> bool {
        self.settings.is_some()
    }

    /// Whether the compositor can be spoken to.
    pub fn set_available(&mut self, available: bool) {
        self.available = available;
        self.untold = true;
        if !available {
            self.captures.clear();
            self.offers.clear();
            self.keeper.lost();
            self.restore_at = None;
            self.shot = None;
            self.undo_until = None;
        }
    }

    /// The state, if it has changed since it was last taken.
    pub fn take_state(&mut self) -> Option<State> {
        std::mem::take(&mut self.untold).then(|| State {
            ready: self.settings.is_some(),
            available: self.available,
            enabled: self.settings.as_ref().is_some_and(|s| s.enabled),
            entries: Arc::new(self.history.entries().to_vec()),
        })
    }

    pub fn take_actions(&mut self) -> Vec<Action> {
        std::mem::take(&mut self.actions)
    }

    fn changed(&mut self) {
        self.unsaved = true;
        self.untold = true;
    }

    /// Brings the files up to the history if it has changed: writes them, or
    /// sees to it that there are none if it is not to be kept.
    pub fn save(&mut self, now: Instant) {
        let (Some(settings), Some(disk)) = (&self.settings, &mut self.disk) else {
            return;
        };
        if !std::mem::take(&mut self.unsaved) {
            return;
        }
        let (result, failure) = if settings.persist {
            (disk.save(&self.history), "not saved")
        } else {
            (disk.wipe(), "not removed from disk")
        };
        let again = self.save_again_at.take().is_some();
        if let Err(error) = result {
            if !again {
                log::warn!("the clipboard history was {failure}: {error}");
            }
            self.save_again_at = Some(now + SAVE_AGAIN);
        }
    }

    pub fn command(&mut self, command: Command, now: Instant) {
        match command {
            Command::Configure(settings) => self.configure(settings),
            Command::Choose(id) => {
                if self.history.bump(id) {
                    self.changed();
                    self.offer(id);
                }
            }
            Command::Delete(id) => {
                if self.history.remove(id) {
                    self.forget(id);
                    self.changed();
                }
            }
            Command::Pin(id, pinned) => {
                if self.history.set_pinned(id, pinned) {
                    self.trim();
                    self.changed();
                }
            }
            Command::Clear => {
                // What is still being read was copied before this was asked.
                self.captures.clear();
                for id in self.history.clear() {
                    self.forget(id);
                }
                self.changed();
            }
            Command::Put(data) => self.put(data),
            Command::UndoScreenshot => {
                let here = self.shot.as_ref().is_some_and(|shot| {
                    now.saturating_duration_since(shot.at) <= SHOT_PAST
                        && self.keeper.holds(shot.token)
                });
                if here {
                    self.undo_shot();
                } else {
                    self.undo_until = Some(now + SHOT_COMING);
                }
            }
        }
        self.run(now);
    }

    fn put(&mut self, data: Data) {
        let format = Format { mime: PNG, data };
        let record = self.settings.as_ref().is_some_and(|s| s.enabled);
        if record {
            let seq = self.history.take_seq();
            let id = self.history.insert(vec![format], seq);
            self.changed();
            self.offer(id);
            self.trim();
        } else {
            // Offered without being remembered.
            self.offer_entry(Arc::new(Entry {
                id: 0,
                seq: 0,
                content: 0,
                pinned: false,
                formats: vec![format],
            }));
        }
    }

    /// Takes the screenshot in `shot` off the clipboard and out of the history.
    fn undo_shot(&mut self) {
        self.undo_until = None;
        let Some(shot) = self.shot.take() else {
            return;
        };
        self.captures.retain(|capture| capture.token != shot.token);
        if let Some(id) = shot.added
            && self.history.remove(id)
        {
            self.forget(id);
            self.changed();
        }
        match shot.before {
            Kept::Entry(id) if self.history.get(id).is_some() => self.offer(id),
            // What was there cannot be had again: a password, say, or nothing.
            _ => {
                self.restore_at = None;
                self.keeper.lost();
                self.offers.clear();
                self.actions.push(Action::Empty);
            }
        }
    }

    fn configure(&mut self, settings: Settings) {
        match &self.settings {
            None => {
                if settings.persist
                    && let Some(disk) = &mut self.disk
                {
                    self.history = disk.load(BUDGET);
                }
                // Rids the directory of what nothing names, or of everything.
                self.unsaved = true;
            }
            Some(old) if old.persist != settings.persist => self.unsaved = true,
            Some(_) => {}
        }
        if !settings.enabled {
            self.captures.clear();
        }
        if !settings.enabled || !settings.keep_alive {
            self.restore_at = None;
        }
        self.settings = Some(settings);
        self.trim();
        self.untold = true;
    }

    fn trim(&mut self) {
        let Some(settings) = &self.settings else {
            return;
        };
        let dropped = self.history.trim(settings.max_entries as usize, BUDGET);
        if !dropped.is_empty() {
            self.changed();
        }
    }

    /// The entry `id` is gone: stop offering it.
    fn forget(&mut self, id: u64) {
        self.offers.retain(|_, entry| entry.id != id);
        if self.keeper.dropped(id) {
            self.actions.push(Action::Withdraw);
        }
    }

    /// Makes halfling the source of the clipboard, with the entry `id`.
    fn offer(&mut self, id: u64) {
        if let Some(entry) = self.history.get(id).cloned() {
            self.offer_entry(entry);
        }
    }

    fn offer_entry(&mut self, entry: Arc<Entry>) {
        let serial = self.keeper.serve(entry.id);
        self.restore_at = None;
        let mut mimes: Vec<String> = Vec::new();
        for format in &entry.formats {
            if format.mime == TEXT {
                mimes.extend(TEXT_NAMES.map(str::to_owned));
            } else {
                mimes.push(format.mime.to_owned());
            }
        }
        mimes.push(format!("{MARKER}{}.{serial}", self.nonce));
        // The one before is destroyed when this one is set, and asks for nothing
        // more. Nor is it told that it was canceled.
        self.offers.clear();
        self.offers.insert(serial, entry);
        self.actions.push(Action::Offer { serial, mimes });
    }

    fn marked(&self, mimes: &[String]) -> Option<u64> {
        mimes.iter().find_map(|mime| {
            let (nonce, serial) = mime.strip_prefix(MARKER)?.split_once('.')?;
            (nonce.parse() == Ok(self.nonce))
                .then(|| serial.parse().ok())
                .flatten()
        })
    }

    /// The clipboard now holds something of these types, or nothing. `receive`
    /// asks its source for one of them, to be written to the pipe given.
    pub fn selection(
        &mut self,
        mimes: Option<&[String]>,
        mut receive: impl FnMut(&str, OwnedFd),
        now: Instant,
    ) {
        let Some(mimes) = mimes else {
            self.keeper.emptied();
            let keep = self
                .settings
                .as_ref()
                .is_some_and(|s| s.enabled && s.keep_alive);
            if keep && self.keeper.restorable().is_some() {
                self.restore_at = Some(now + SETTLE);
            }
            return;
        };
        if let Some(serial) = self.marked(mimes)
            && self.keeper.echo(serial)
        {
            return;
        }
        self.restore_at = None;
        let before = self.keeper.current();
        let token = self.keeper.offered();
        let is_shot = matches!(mimes, [only] if only == PNG);
        self.shot = is_shot.then_some(Shot {
            token,
            before,
            added: None,
            at: now,
        });
        let wanted = self
            .settings
            .as_ref()
            .filter(|s| s.enabled)
            .ok_or(Skip::Nothing)
            .and_then(|s| Ok((offer::choose(mimes, s.images)?, s)));
        let (wanted, settings) = match wanted {
            Ok(wanted) => wanted,
            Err(skip) => {
                if skip == Skip::Secret {
                    log::debug!("a password was copied, which is not recorded");
                }
                self.keeper.read(token, None);
                self.undo_arrived(is_shot, now);
                return;
            }
        };
        let parts: Vec<_> = wanted
            .into_iter()
            .filter_map(|want| {
                let limit = if want.role == Role::Image {
                    settings.max_image_bytes
                } else {
                    settings.max_text_bytes
                };
                match Incoming::new(limit as usize, now) {
                    Ok((reading, to)) => {
                        receive(&want.offered, to);
                        Some(Part {
                            want,
                            reading: Some(reading),
                            data: None,
                        })
                    }
                    Err(error) => {
                        log::warn!("cannot make a pipe: {error}");
                        None
                    }
                }
            })
            .collect();
        if self.captures.len() >= CAPTURES {
            let oldest = self.captures.remove(0);
            self.keeper.read(oldest.token, None);
        }
        // Taken now, so that the order is that of copying, not of arriving.
        let seq = self.history.take_seq();
        self.captures.push(Capture { token, seq, parts });
        self.undo_arrived(is_shot, now);
    }

    /// A screenshot that was announced before it arrived.
    fn undo_arrived(&mut self, is_shot: bool, now: Instant) {
        if is_shot && self.undo_until.is_some_and(|until| now <= until) {
            self.undo_shot();
        }
    }

    /// A program pastes from our offer numbered `serial`.
    pub fn send(&mut self, serial: u64, mime: &str, to: OwnedFd, now: Instant) {
        let Some(entry) = self.offers.get(&serial) else {
            return;
        };
        let stored = if TEXT_NAMES.contains(&mime) {
            TEXT
        } else {
            mime
        };
        // Dropping `to` tells the reader there is nothing.
        let Some(format) = entry.format(stored) else {
            return;
        };
        match Outgoing::new(to, format.data.0.clone(), now) {
            Ok(mut send) => {
                if !send.step(now) {
                    if self.sends.len() >= SENDS {
                        self.sends.remove(0);
                    }
                    self.sends.push(send);
                }
            }
            Err(error) => log::warn!("cannot paste: {error}"),
        }
    }

    /// Our offer numbered `serial` is no longer the clipboard.
    pub fn canceled(&mut self, serial: u64) {
        self.keeper.canceled(serial);
        self.offers.remove(&serial);
    }

    /// The pipes to wait on.
    pub fn waits(&self) -> impl Iterator<Item = (BorrowedFd<'_>, PollFlags)> {
        let reads = self
            .captures
            .iter()
            .flat_map(|capture| &capture.parts)
            .filter_map(|part| part.reading.as_ref())
            .map(|reading| (reading.fd(), PollFlags::IN));
        let writes = self.sends.iter().map(|send| (send.fd(), PollFlags::OUT));
        reads.chain(writes)
    }

    /// When `run` is next to be called, if nothing happens before.
    pub fn deadline(&self) -> Option<Instant> {
        let reads = self
            .captures
            .iter()
            .flat_map(|capture| &capture.parts)
            .filter_map(|part| part.reading.as_ref())
            .map(Incoming::deadline);
        let writes = self.sends.iter().map(Outgoing::deadline);
        reads
            .chain(writes)
            .chain(self.restore_at)
            .chain(self.save_again_at)
            .min()
    }

    /// Moves what can be moved and does what has come due.
    pub fn run(&mut self, now: Instant) {
        self.sends.retain_mut(|send| !send.step(now));
        for capture in &mut self.captures {
            for part in &mut capture.parts {
                let Some(reading) = &mut part.reading else {
                    continue;
                };
                if let Some(result) = reading.step(now) {
                    part.reading = None;
                    match result {
                        Ok(data) => part.data = Some(data),
                        Err(failure) => {
                            log::info!("a copy was not read: {failure:?}");
                        }
                    }
                }
            }
        }
        while let Some(at) = self
            .captures
            .iter()
            .position(|capture| capture.parts.iter().all(|part| part.reading.is_none()))
        {
            let capture = self.captures.remove(at);
            self.record(capture, now);
        }
        if self.save_again_at.is_some_and(|at| now >= at) {
            self.unsaved = true;
        }
        if self.restore_at.is_some_and(|at| now >= at) {
            self.restore_at = None;
            if let Some(Kept::Entry(id)) = self.keeper.restorable() {
                self.offer(id);
            }
        }
    }

    fn record(&mut self, capture: Capture, now: Instant) {
        // Without the text, HTML and a list of files beside it mean nothing.
        let text_lost = capture
            .parts
            .iter()
            .any(|part| part.want.role == Role::Text && part.data.is_none());
        let parts: Vec<_> = capture
            .parts
            .into_iter()
            .filter_map(|part| Some((part.want, part.data?)))
            .collect();
        let formats = (!text_lost).then(|| offer::build(parts)).flatten();
        let id = formats.map(|formats| {
            let next = self.history.next_id();
            let id = self.history.insert(formats, capture.seq);
            if id == next
                && let Some(shot) = &mut self.shot
                && shot.token == capture.token
            {
                shot.added = Some(id);
            }
            let bytes = self.history.get(id).map_or(0, |entry| entry.bytes());
            log::debug!("clipboard entry {id}: {bytes} bytes");
            self.changed();
            self.trim();
            id
        });
        self.keeper.read(capture.token, id);
        // Its program went while it was being read.
        let keep = self
            .settings
            .as_ref()
            .is_some_and(|s| s.enabled && s.keep_alive);
        if keep
            && self.restore_at.is_none()
            && matches!(self.keeper.restorable(), Some(Kept::Entry(_)))
        {
            self.restore_at = Some(now);
        }
    }
}

#[cfg(test)]
mod tests;
