//! Entries and the history of them, as plain data: order, duplicates, limits,
//! what an entry looks like in a list and which ones a search finds. Contents
//! never appear in `Debug` output, so that they cannot reach a log by accident.

use std::fmt;
use std::sync::Arc;

/// The name the plain text of an entry is stored under.
pub const TEXT: &str = "text/plain;charset=utf-8";
pub const HTML: &str = "text/html";
pub const URIS: &str = "text/uri-list";
/// The image types kept, the preferred one first.
pub const IMAGES: [&str; 6] = [
    "image/png",
    "image/jpeg",
    "image/webp",
    "image/tiff",
    "image/bmp",
    "image/gif",
];

/// The bytes of one format.
#[derive(Clone, PartialEq, Eq)]
pub struct Data(pub Arc<[u8]>);

impl From<Vec<u8>> for Data {
    fn from(bytes: Vec<u8>) -> Self {
        Self(bytes.into())
    }
}

impl fmt::Debug for Data {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} bytes", self.0.len())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Format {
    pub mime: &'static str,
    pub data: Data,
}

/// The mime type as stored, if it is one that is.
pub fn known_mime(mime: &str) -> Option<&'static str> {
    [TEXT, HTML, URIS]
        .into_iter()
        .chain(IMAGES)
        .find(|known| *known == mime)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: u64,
    /// When it was last copied or chosen: larger is later.
    pub seq: u64,
    /// The `seq` at which the formats were set; names the files on disk.
    pub content: u64,
    pub pinned: bool,
    pub formats: Vec<Format>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Text,
    /// Text that is one web address.
    Link,
    Files,
    Image,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Link => "link",
            Self::Files => "files",
            Self::Image => "image",
        }
    }
}

/// What a list shows of an entry.
#[derive(Clone, PartialEq, Eq)]
pub struct Preview {
    pub kind: Kind,
    /// The first lines, or the names of the files. Empty for an image.
    pub text: String,
    /// Lines, or files, left out of `text`.
    pub more: usize,
}

impl Entry {
    pub fn format(&self, mime: &str) -> Option<&Format> {
        self.formats.iter().find(|format| format.mime == mime)
    }

    pub fn text(&self) -> Option<&str> {
        std::str::from_utf8(&self.format(TEXT)?.data.0).ok()
    }

    pub fn image(&self) -> Option<&Format> {
        self.formats
            .iter()
            .find(|format| IMAGES.contains(&format.mime))
    }

    /// The size of all formats together.
    pub fn bytes(&self) -> usize {
        self.formats.iter().map(|format| format.data.0.len()).sum()
    }

    /// What two entries have to share to be the same thing copied twice.
    fn primary(&self) -> Option<&Format> {
        self.format(TEXT)
            .or_else(|| self.image())
            .or_else(|| self.format(URIS))
    }

    fn uris(&self) -> Vec<&str> {
        self.format(URIS)
            .map(|list| uris(&list.data.0).collect())
            .unwrap_or_default()
    }

    pub fn kind(&self) -> Kind {
        if self.image().is_some() {
            return Kind::Image;
        }
        if self.uris().iter().any(|uri| uri.starts_with("file:")) || self.text().is_none() {
            return Kind::Files;
        }
        let text = self.text().unwrap_or_default().trim();
        let link = ["http://", "https://"]
            .iter()
            .any(|scheme| text.starts_with(scheme))
            && !text.contains(char::is_whitespace);
        if link { Kind::Link } else { Kind::Text }
    }

    /// The first `lines` lines, each no longer than `width` characters, with
    /// nothing in them that could steer a terminal.
    pub fn preview(&self, lines: usize, width: usize) -> Preview {
        let kind = self.kind();
        let (text, more) = match kind {
            Kind::Image => (String::new(), 0),
            Kind::Files => {
                let uris = self.uris();
                if uris.is_empty() {
                    first_lines(self.text().unwrap_or_default(), lines, width)
                } else {
                    let names: Vec<_> = uris.iter().take(lines).map(|uri| name_of(uri)).collect();
                    let names: Vec<_> = names.iter().map(|name| clip(name, width)).collect();
                    (names.join("\n"), uris.len().saturating_sub(lines))
                }
            }
            Kind::Text | Kind::Link => first_lines(self.text().unwrap_or_default(), lines, width),
        };
        Preview { kind, text, more }
    }

    /// Whether a search for `words` (already lowercase) finds it. Images are
    /// found only by an empty search.
    fn matches(&self, words: &[String]) -> bool {
        if words.is_empty() {
            return true;
        }
        let text = self
            .text()
            .or_else(|| std::str::from_utf8(&self.format(URIS)?.data.0).ok());
        let Some(text) = text else { return false };
        let text = text[..text.floor_char_boundary(SEARCHED)].to_lowercase();
        words.iter().all(|word| text.contains(word.as_str()))
    }
}

/// The addresses in a `text/uri-list`.
pub fn uris(list: &[u8]) -> impl Iterator<Item = &str> {
    std::str::from_utf8(list)
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
}

/// Characters that make what follows run the other way, which could make a
/// preview say something else than the text does.
fn turns_direction(c: char) -> bool {
    matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// Starts a new line where one is shown, though `lines` does not split there.
fn breaks_line(c: char) -> bool {
    matches!(c, '\u{2028}' | '\u{2029}')
}

/// How far into a text a search looks, in bytes.
const SEARCHED: usize = 64 * 1024;

fn clip(line: &str, width: usize) -> String {
    let mut clipped: String = line
        .chars()
        .take(width)
        .filter(|&c| !turns_direction(c))
        .map(|c| match c {
            c if c.is_control() || breaks_line(c) => ' ',
            c => c,
        })
        .collect();
    if line.chars().nth(width).is_some() {
        clipped.push('…');
    }
    clipped
}

fn first_lines(text: &str, lines: usize, width: usize) -> (String, usize) {
    let mut all = text.trim().lines();
    let first: Vec<_> = all
        .by_ref()
        .take(lines)
        .map(|line| clip(line.trim_end(), width))
        .collect();
    (first.join("\n"), all.count())
}

/// The file name a URI ends in, or the URI if there is none.
fn name_of(uri: &str) -> String {
    let path = uri.trim_end_matches('/');
    let last = path.rsplit('/').next().unwrap_or(path);
    if !uri.starts_with("file:") || last.is_empty() || last == "file:" {
        return uri.to_owned();
    }
    let bytes = last.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let escaped = (bytes[at] == b'%')
            .then(|| bytes.get(at + 1..at + 3))
            .flatten()
            .and_then(|hex| u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok());
        match escaped {
            Some(byte) => {
                decoded.push(byte);
                at += 3;
            }
            None => {
                decoded.push(bytes[at]);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

/// The size in the first directory of a TIFF, whose numbers `read` reads (at
/// an offset, of so many bytes).
fn tiff_size(read: impl Fn(usize, usize) -> Option<u32>) -> Option<(u32, u32)> {
    let directory = read(4, 4)? as usize;
    let (mut width, mut height) = (None, None);
    for entry in 0..read(directory, 2)? as usize {
        let at = directory + 2 + entry * 12;
        let value = || match read(at + 2, 2)? {
            // Short and long; a short stands first in its four bytes.
            3 => read(at + 8, 2),
            4 => read(at + 8, 4),
            _ => None,
        };
        match read(at, 2)? {
            256 => width = value(),
            257 => height = value(),
            _ => {}
        }
        if let (Some(width), Some(height)) = (width, height) {
            return Some((width, height));
        }
    }
    None
}

/// Width and height in pixels, as an image's header gives them.
pub fn dimensions(data: &[u8]) -> Option<(u32, u32)> {
    let be = |at: usize, len: usize| {
        data.get(at..at + len)
            .map(|b| b.iter().fold(0u32, |n, &b| n << 8 | u32::from(b)))
    };
    let le = |at: usize, len: usize| {
        data.get(at..at + len)
            .map(|b| b.iter().rev().fold(0u32, |n, &b| n << 8 | u32::from(b)))
    };
    let size = if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        (be(16, 4)?, be(20, 4)?)
    } else if data.starts_with(b"GIF8") {
        (le(6, 2)?, le(8, 2)?)
    } else if data.starts_with(b"BM") {
        // A negative height means the rows run downwards.
        (le(18, 4)?, (le(22, 4)? as i32).unsigned_abs())
    } else if data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP") {
        match data.get(12..16)? {
            b"VP8 " => (le(26, 2)? & 0x3fff, le(28, 2)? & 0x3fff),
            b"VP8L" => {
                let bits = le(21, 4)?;
                ((bits & 0x3fff) + 1, (bits >> 14 & 0x3fff) + 1)
            }
            b"VP8X" => (le(24, 3)? + 1, le(27, 3)? + 1),
            _ => return None,
        }
    } else if data.starts_with(&[0xff, 0xd8]) {
        // Segment by segment, up to the one that starts the frame.
        let mut at = 2;
        loop {
            if *data.get(at)? != 0xff {
                return None;
            }
            let marker = *data.get(at + 1)?;
            match marker {
                0xff => at += 1,
                0x01 | 0xd0..=0xd8 => at += 2,
                0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => {
                    break (be(at + 7, 2)?, be(at + 5, 2)?);
                }
                0xd9 | 0xda => return None,
                _ => at += 2 + be(at + 2, 2)? as usize,
            }
        }
    } else if data.starts_with(b"II*\0") {
        tiff_size(le)?
    } else if data.starts_with(b"MM\0*") {
        tiff_size(be)?
    } else {
        return None;
    };
    (size.0 > 0 && size.1 > 0).then_some(size)
}

/// What a picker or a listing shows, in its order: pinned entries first, and
/// the latest first within each; only those a search for `query` finds.
pub fn listed(entries: &[Arc<Entry>], query: &str) -> Vec<Arc<Entry>> {
    let words: Vec<_> = query.split_whitespace().map(str::to_lowercase).collect();
    let mut found: Vec<_> = entries
        .iter()
        .filter(|entry| entry.matches(&words))
        .cloned()
        .collect();
    found.sort_by_key(|entry| (!entry.pinned, std::cmp::Reverse(entry.seq)));
    found
}

/// The entries, the latest first.
#[derive(Debug, Default)]
pub struct History {
    entries: Vec<Arc<Entry>>,
    next_id: u64,
    next_seq: u64,
}

impl History {
    /// What was read back from disk.
    pub fn restore(mut entries: Vec<Arc<Entry>>, next_id: u64) -> Self {
        entries.sort_by_key(|entry| std::cmp::Reverse(entry.seq));
        let after =
            |of: fn(&Entry) -> u64| entries.iter().map(|entry| of(entry) + 1).max().unwrap_or(1);
        let next_id = next_id.max(after(|entry| entry.id));
        let next_seq = after(|entry| entry.seq.max(entry.content));
        Self {
            entries,
            next_id,
            next_seq,
        }
    }

    pub fn entries(&self) -> &[Arc<Entry>] {
        &self.entries
    }

    pub fn next_id(&self) -> u64 {
        self.next_id.max(1)
    }

    pub fn get(&self, id: u64) -> Option<&Arc<Entry>> {
        self.entries.iter().find(|entry| entry.id == id)
    }

    /// A place in the order, later than all before it.
    pub fn take_seq(&mut self) -> u64 {
        let seq = self.next_seq.max(1);
        self.next_seq = seq + 1;
        seq
    }

    fn place(&mut self, entry: Arc<Entry>) {
        let at = self.entries.partition_point(|other| other.seq > entry.seq);
        self.entries.insert(at, entry);
    }

    fn take(&mut self, id: u64) -> Option<Arc<Entry>> {
        let at = self.entries.iter().position(|entry| entry.id == id)?;
        Some(self.entries.remove(at))
    }

    /// Records something copied at `seq`. If it is already there, that entry
    /// moves up instead. Returns its id.
    pub fn insert(&mut self, formats: Vec<Format>, seq: u64) -> u64 {
        let new = Entry {
            id: self.next_id(),
            seq,
            content: seq,
            pinned: false,
            formats,
        };
        let same = self
            .entries
            .iter()
            .find(|old| old.primary() == new.primary())
            .map(|old| old.id);
        let entry = match same.and_then(|id| self.take(id)) {
            Some(mut old) => {
                // An older copy that only now arrived changes nothing.
                if seq > old.seq {
                    let entry = Arc::make_mut(&mut old);
                    entry.seq = seq;
                    if entry.formats != new.formats {
                        entry.formats = new.formats;
                        entry.content = seq;
                    }
                }
                old
            }
            None => {
                self.next_id = new.id + 1;
                Arc::new(new)
            }
        };
        let id = entry.id;
        self.place(entry);
        id
    }

    /// Moves an entry to the top. False if there is none.
    pub fn bump(&mut self, id: u64) -> bool {
        let seq = self.take_seq();
        let Some(mut entry) = self.take(id) else {
            return false;
        };
        Arc::make_mut(&mut entry).seq = seq;
        self.place(entry);
        true
    }

    pub fn set_pinned(&mut self, id: u64, pinned: bool) -> bool {
        let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == id) else {
            return false;
        };
        if entry.pinned != pinned {
            Arc::make_mut(entry).pinned = pinned;
        }
        true
    }

    pub fn remove(&mut self, id: u64) -> bool {
        self.take(id).is_some()
    }

    /// Removes all that is not pinned, and says which those were.
    pub fn clear(&mut self) -> Vec<u64> {
        self.drop_where(|_| true)
    }

    fn drop_where(&mut self, mut gone: impl FnMut(&Entry) -> bool) -> Vec<u64> {
        let mut dropped = Vec::new();
        self.entries.retain(|entry| {
            let drop = !entry.pinned && gone(entry);
            if drop {
                dropped.push(entry.id);
            }
            !drop
        });
        dropped
    }

    /// Keeps at most `most` entries that are not pinned, and no more than
    /// `budget` bytes of them; the latest one stays whatever its size.
    pub fn trim(&mut self, most: usize, budget: usize) -> Vec<u64> {
        let (mut count, mut bytes) = (0, 0usize);
        self.drop_where(|entry| {
            count += 1;
            bytes = bytes.saturating_add(entry.bytes());
            count > most || (count > 1 && bytes > budget)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn formats(mime: &'static str, data: &[u8]) -> Vec<Format> {
        vec![Format {
            mime,
            data: data.to_vec().into(),
        }]
    }

    fn history(texts: &[&str]) -> History {
        let mut history = History::default();
        for text in texts {
            let seq = history.take_seq();
            history.insert(formats(TEXT, text.as_bytes()), seq);
        }
        history
    }

    fn texts(entries: &[Arc<Entry>]) -> Vec<&str> {
        entries.iter().map(|e| e.text().unwrap_or("-")).collect()
    }

    #[test]
    fn a_duplicate_keeps_its_id_and_pin() {
        let mut history = history(&["a", "b"]);
        let a = history.entries()[1].id;
        history.set_pinned(a, true);
        let seq = history.take_seq();
        assert_eq!(history.insert(formats(TEXT, b"a"), seq), a);
        assert_eq!(texts(history.entries()), ["a", "b"]);
        assert!(history.get(a).unwrap().pinned);
        // The same with more beside it: the newer formats are kept.
        let mut richer = formats(TEXT, b"a");
        richer.extend(formats(HTML, b"<a>"));
        let seq = history.take_seq();
        history.insert(richer, seq);
        assert_eq!(history.get(a).unwrap().formats.len(), 2);
        assert_eq!(history.get(a).unwrap().content, seq);
    }

    #[test]
    fn order_is_that_of_copying() {
        let mut history = History::default();
        let (first, second) = (history.take_seq(), history.take_seq());
        history.insert(formats(TEXT, b"second"), second);
        history.insert(formats(TEXT, b"first"), first);
        assert_eq!(texts(history.entries()), ["second", "first"]);
    }

    #[test]
    fn a_budget_of_bytes_keeps_the_newest() {
        let mut history = history(&["aaaa", "bbbb", "cccc"]);
        assert!(history.trim(10, 12).is_empty());
        assert_eq!(history.trim(10, 8).len(), 1);
        history.trim(10, 1);
        assert_eq!(texts(history.entries()), ["cccc"]);
    }

    #[test]
    fn pinned_come_first_and_search_needs_every_word() {
        let mut history = history(&["Hello World", "other", "help"]);
        let image = history.take_seq();
        history.insert(formats("image/png", b"png"), image);
        let hello = history.entries()[3].id;
        history.set_pinned(hello, true);
        let all = listed(history.entries(), "  ");
        assert_eq!(texts(&all), ["Hello World", "-", "help", "other"]);
        assert_eq!(
            texts(&listed(history.entries(), "hel")),
            ["Hello World", "help"]
        );
        assert_eq!(
            texts(&listed(history.entries(), "WORLD hel")),
            ["Hello World"]
        );
        assert!(listed(history.entries(), "png").is_empty());
    }

    #[test]
    fn previews_are_trimmed_and_counted() {
        let entry = |formats| Entry {
            id: 1,
            seq: 1,
            content: 1,
            pinned: false,
            formats,
        };
        let text = entry(formats(TEXT, b"\n\n  one\x1b[31m\ntwo  \nthree\nfour\n\n"));
        let preview = text.preview(2, 80);
        assert_eq!((preview.text.as_str(), preview.more), ("one [31m\ntwo", 2));
        assert_eq!(text.preview(1, 2).text, "on…");
        let tricky = entry(formats(TEXT, "a\u{202e}cod\u{2029}b\u{2066}c".as_bytes()));
        assert_eq!(tricky.preview(3, 80).text, "acod bc");

        let link = entry(formats(TEXT, b" https://example.org/a \n"));
        assert_eq!(link.kind(), Kind::Link);
        assert_eq!(entry(formats(TEXT, b"https://a b")).kind(), Kind::Text);

        let mut files = formats(TEXT, b"/tmp/a b\n/tmp/c");
        files.extend(formats(
            URIS,
            b"# comment\r\nfile:///tmp/a%20b\r\nfile:///tmp/c%2\r\nfile:///d/\r\n",
        ));
        let files = entry(files).preview(2, 80);
        assert_eq!(files.kind, Kind::Files);
        assert_eq!((files.text.as_str(), files.more), ("a b\nc%2", 1));
        assert_eq!(entry(formats("image/png", b"x")).preview(3, 80).text, "");
    }

    #[test]
    fn contents_stay_out_of_debug_output() {
        let history = history(&["hunter2"]);
        let shown = format!("{:?}", history.entries());
        assert!(!shown.contains("hunter2") && !shown.contains("104, 117"));
        assert!(shown.contains("7 bytes"));
    }

    #[test]
    fn dimensions_come_from_the_header() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        png.extend([0, 0, 2, 128, 0, 0, 1, 224]);
        assert_eq!(dimensions(&png), Some((640, 480)));
        assert_eq!(dimensions(b"GIF89a\x80\x02\xe0\x01"), Some((640, 480)));
        let jpeg = [
            0xff, 0xd8, 0xff, 0xe0, 0, 4, 1, 2, 0xff, 0xc0, 0, 11, 8, 1, 224, 2, 128, 1,
        ];
        assert_eq!(dimensions(&jpeg), Some((640, 480)));
        // A long and a short, in either byte order.
        let mut tiff = b"II*\0\x08\0\0\0\x02\0".to_vec();
        tiff.extend([0, 1, 4, 0, 1, 0, 0, 0, 0x80, 2, 0, 0]);
        tiff.extend([1, 1, 3, 0, 1, 0, 0, 0, 0xe0, 1, 0, 0]);
        assert_eq!(dimensions(&tiff), Some((640, 480)));
        assert_eq!(dimensions(&tiff[..30]), None);
        let mut tiff = b"MM\0*\0\0\0\x08\0\x02".to_vec();
        tiff.extend([1, 0, 0, 4, 0, 0, 0, 1, 0, 0, 2, 0x80]);
        tiff.extend([1, 1, 0, 3, 0, 0, 0, 1, 1, 0xe0, 0, 0]);
        assert_eq!(dimensions(&tiff), Some((640, 480)));
        for broken in [
            &b""[..],
            b"\x89PNG\r\n\x1a\n",
            b"II*\0\xff\xff\xff\xff",
            &[0xff, 0xd8, 0xff, 0xe0, 0],
        ] {
            assert_eq!(dimensions(broken), None);
        }
    }
}
