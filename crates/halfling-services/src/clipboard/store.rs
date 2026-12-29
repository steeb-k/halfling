//! The history on disk: an index beside one file for each format, in a
//! directory only the user can read. Every file is replaced in one step. What
//! is read back is not trusted.

use std::collections::HashSet;
use std::fs::{self, DirBuilder, File, OpenOptions, Permissions};
use std::io::{self, Read, Write as _};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::model::{Entry, Format, History, IMAGES, TEXT, known_mime};

const DIRECTORY: &str = "clipboard";
const INDEX: &str = "index.json";
const BLOB: &str = ".blob";
const PARTIAL: &str = ".tmp";
/// Larger than any index halfling writes.
const LARGEST_INDEX: u64 = 4 * 1024 * 1024;
/// The largest files read back: the most the config allows.
const LARGEST_TEXT: u64 = 8 << 20;
const LARGEST_IMAGE: u64 = 100 << 20;
/// The most entries looked at.
const MOST: usize = 4000;
/// Numbers in the index stay below this, so that counting on never overflows.
const TOO_BIG: u64 = 1 << 53;

#[derive(Serialize, Deserialize)]
struct Record {
    id: u64,
    seq: u64,
    content: u64,
    #[serde(default)]
    pinned: bool,
    formats: Vec<String>,
}

pub struct Disk {
    directory: PathBuf,
    /// The files known to hold what their names stand for. A file found lying
    /// there is not taken on trust.
    known: HashSet<String>,
}

fn blob(id: u64, content: u64, at: usize) -> String {
    format!("{id}-{content}-{at}{BLOB}")
}

/// Whether halfling makes files of this name.
fn ours(name: &str) -> bool {
    let name = name.strip_suffix(PARTIAL).unwrap_or(name);
    let number = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    name == INDEX
        || name
            .strip_suffix(BLOB)
            .is_some_and(|name| name.split('-').count() == 3 && name.split('-').all(number))
}

/// A regular file no larger than `most`. Not a link, a pipe or a device.
fn read_file(path: &Path, most: u64) -> io::Result<Vec<u8>> {
    let flags = rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(flags.bits() as i32)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > most {
        return Err(io::Error::other("not a file of the clipboard history"));
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(most).read_to_end(&mut bytes)?;
    Ok(bytes)
}

impl Disk {
    pub fn new(state_dir: &Path) -> Self {
        Self {
            directory: state_dir.join(DIRECTORY),
            known: HashSet::new(),
        }
    }

    /// What can be read; the rest is left out, and removed at the next save.
    /// Unpinned entries beyond `budget` bytes are not read at all.
    pub fn load(&mut self, budget: usize) -> History {
        let index = self.directory.join(INDEX);
        let value: Value = match read_file(&index, LARGEST_INDEX)
            .and_then(|bytes| Ok(serde_json::from_slice(&bytes)?))
        {
            Ok(value) => value,
            Err(error) => {
                if error.kind() != io::ErrorKind::NotFound {
                    log::warn!("{}: {error}", index.display());
                }
                return History::default();
            }
        };
        let next_id = value["next_id"].as_u64().filter(|&n| n < TOO_BIG);
        let mut records: Vec<Record> = value["entries"]
            .as_array()
            .into_iter()
            .flatten()
            .take(MOST)
            .filter_map(|entry| Record::deserialize(entry).ok())
            .filter(|r| r.id < TOO_BIG && r.seq < TOO_BIG && r.content < TOO_BIG)
            .collect();
        records.sort_by_key(|record| std::cmp::Reverse(record.seq));

        let mut seen = HashSet::new();
        let mut entries = Vec::new();
        let mut total = 0usize;
        for record in records {
            if !seen.insert(record.id) || (!record.pinned && total > budget) {
                continue;
            }
            match self.read_entry(&record) {
                Ok(entry) => {
                    total = total.saturating_add(entry.bytes());
                    let names = 0..entry.formats.len();
                    self.known
                        .extend(names.map(|at| blob(entry.id, entry.content, at)));
                    entries.push(Arc::new(entry));
                }
                Err(error) => log::warn!("clipboard entry {} is lost: {error}", record.id),
            }
        }
        History::restore(entries, next_id.unwrap_or(1))
    }

    fn read_entry(&self, record: &Record) -> io::Result<Entry> {
        let bad = || io::Error::other("a format halfling does not keep");
        if record.formats.is_empty() || record.formats.len() > 3 {
            return Err(bad());
        }
        let formats = record
            .formats
            .iter()
            .enumerate()
            .map(|(at, mime)| {
                let mime = known_mime(mime).ok_or_else(bad)?;
                let most = if IMAGES.contains(&mime) {
                    LARGEST_IMAGE
                } else {
                    LARGEST_TEXT
                };
                let path = self.directory.join(blob(record.id, record.content, at));
                let data = read_file(&path, most)?;
                if mime == TEXT && std::str::from_utf8(&data).is_err() {
                    return Err(io::Error::other("its text is damaged"));
                }
                Ok(Format {
                    mime,
                    data: data.into(),
                })
            })
            .collect::<io::Result<_>>()?;
        Ok(Entry {
            id: record.id,
            seq: record.seq,
            content: record.content,
            pinned: record.pinned,
            formats,
        })
    }

    fn make_directory(&self) -> io::Result<()> {
        if let Some(parent) = self.directory.parent() {
            fs::create_dir_all(parent)?;
        }
        match DirBuilder::new().mode(0o700).create(&self.directory) {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
            _ => {}
        }
        fs::set_permissions(&self.directory, Permissions::from_mode(0o700))
    }

    /// Writes `name` in one step, readable by the user alone.
    fn write(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        let partial = self.directory.join(format!("{name}{PARTIAL}"));
        // One left by a shell that was killed is not reused: its mode and what
        // it may be a link to are unknown.
        let _ = fs::remove_file(&partial);
        let written = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&partial)
            .and_then(|mut file| {
                file.set_permissions(Permissions::from_mode(0o600))?;
                file.write_all(bytes)?;
                file.sync_all()
            })
            .and_then(|()| fs::rename(&partial, self.directory.join(name)));
        if written.is_err() {
            // On a full disk it would be in the way of the next one.
            let _ = fs::remove_file(&partial);
        }
        written
    }

    /// Brings the directory in line with the history: new files first, then the
    /// index, then what nothing names any longer goes. That goes even if the
    /// rest cannot be written: what was removed must not outlive a full disk.
    pub fn save(&mut self, history: &History) -> io::Result<()> {
        self.make_directory()?;
        let mut named: HashSet<String> = history
            .entries()
            .iter()
            .flat_map(|entry| (0..entry.formats.len()).map(|at| blob(entry.id, entry.content, at)))
            .collect();
        named.insert(INDEX.to_owned());
        let written = self.write_history(history);
        let removed = self.remove_files(|name| !named.contains(name));
        self.known.retain(|name| named.contains(name));
        if written.is_err() {
            // There may be room now.
            self.write_history(history)?;
        }
        removed?;
        File::open(&self.directory)?.sync_all()
    }

    /// Writes the files that are not there yet, and the index. An entry that
    /// cannot be written is left out, and does not keep the others from it.
    fn write_history(&mut self, history: &History) -> io::Result<()> {
        let mut failed = None;
        let mut records = Vec::new();
        for entry in history.entries() {
            if let Err(error) = self.write_entry(entry) {
                failed = failed.or(Some(error));
                continue;
            }
            records.push(Record {
                id: entry.id,
                seq: entry.seq,
                content: entry.content,
                pinned: entry.pinned,
                formats: entry.formats.iter().map(|f| f.mime.to_owned()).collect(),
            });
        }
        let index = serde_json::json!({
            "version": 1,
            "next_id": history.next_id(),
            "entries": records,
        });
        self.write(INDEX, &serde_json::to_vec(&index)?)?;
        failed.map_or(Ok(()), Err)
    }

    fn write_entry(&mut self, entry: &Entry) -> io::Result<()> {
        for (at, format) in entry.formats.iter().enumerate() {
            let name = blob(entry.id, entry.content, at);
            let there = self.known.contains(&name)
                && fs::symlink_metadata(self.directory.join(&name))
                    .is_ok_and(|m| m.is_file() && m.len() == format.data.0.len() as u64);
            if !there {
                self.write(&name, &format.data.0)?;
                self.known.insert(name);
            }
        }
        Ok(())
    }

    /// Removes those of our files that are `gone`, as many as it can.
    fn remove_files(&self, gone: impl Fn(&str) -> bool) -> io::Result<()> {
        let listing = match fs::read_dir(&self.directory) {
            Ok(listing) => listing,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        let mut failed = None;
        for file in listing {
            let file = file?;
            let name = file.file_name();
            // A link counts as itself. A directory was not made by halfling.
            let doomed = name.to_str().is_some_and(|name| ours(name) && gone(name))
                && !file.file_type().is_ok_and(|kind| kind.is_dir());
            if doomed && let Err(error) = fs::remove_file(file.path()) {
                failed = failed.or(Some(error));
            }
        }
        failed.map_or(Ok(()), Err)
    }

    /// Removes the history from disk.
    pub fn wipe(&mut self) -> io::Result<()> {
        self.known.clear();
        self.remove_files(|_| true)?;
        // Stays if somebody put something else in it.
        let _ = fs::remove_dir(&self.directory);
        Ok(())
    }
}
