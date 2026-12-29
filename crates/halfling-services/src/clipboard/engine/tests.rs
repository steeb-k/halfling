//! The engine against stand-ins for the compositor and for the programs that
//! copy and paste: pipes within the test. No clipboard is touched.

use std::fs::{self, File};
use std::io::{Read as _, Write as _};
use std::os::fd::OwnedFd;
use std::path::PathBuf;

use rustix::pipe::{PipeFlags, pipe_with};

use super::*;
use crate::clipboard::model::{HTML, URIS};

const PNG: &str = "image/png";

fn settings() -> Settings {
    Settings {
        enabled: true,
        persist: true,
        max_entries: 200,
        max_text_bytes: 1 << 20,
        max_image_bytes: 20 << 20,
        images: true,
        keep_alive: true,
    }
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("halfling-clip-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

struct Test {
    engine: Engine,
    now: Instant,
}

impl Test {
    fn new(state_dir: Option<&Path>, settings: Settings) -> Self {
        let mut engine = Engine::new(state_dir, 42);
        let now = Instant::now();
        engine.command(Command::Configure(settings), now);
        engine.set_available(true);
        engine.save(now);
        Self { engine, now }
    }

    fn command(&mut self, command: Command) {
        self.engine.command(command, self.now);
        self.engine.save(self.now);
    }

    fn pass(&mut self, time: Duration) {
        self.now += time;
        self.engine.run(self.now);
        self.engine.save(self.now);
    }

    /// A program copies these. Returns the types that were asked for.
    fn copy(&mut self, offered: &[(&str, &[u8])]) -> Vec<String> {
        let mimes: Vec<String> = offered.iter().map(|(mime, _)| (*mime).to_owned()).collect();
        let mut asked = Vec::new();
        self.engine.selection(
            Some(&mimes),
            |mime, to| {
                asked.push(mime.to_owned());
                let data = offered.iter().find(|(m, _)| *m == mime).unwrap().1;
                // Small enough for a pipe's buffer.
                File::from(to).write_all(data).unwrap();
            },
            self.now,
        );
        self.pass(Duration::ZERO);
        asked
    }

    fn text(&mut self, text: &str) {
        self.copy(&[(TEXT, text.as_bytes())]);
    }

    fn empty(&mut self) {
        self.engine
            .selection(None, |_, _| panic!("nothing to ask for"), self.now);
        self.pass(Duration::ZERO);
    }

    fn texts(&mut self) -> Vec<String> {
        self.engine
            .history
            .entries()
            .iter()
            .map(|e| e.text().unwrap_or("<no text>").to_owned())
            .collect()
    }

    fn id(&self, text: &str) -> u64 {
        self.engine
            .history
            .entries()
            .iter()
            .find(|e| e.text() == Some(text))
            .unwrap()
            .id
    }

    /// Pastes `mime` from our offer.
    fn paste(&mut self, serial: u64, mime: &str) -> Vec<u8> {
        let (from, to): (OwnedFd, OwnedFd) = pipe_with(PipeFlags::CLOEXEC).unwrap();
        self.engine.send(serial, mime, to, self.now);
        let mut from = File::from(from);
        let reader = std::thread::spawn(move || {
            let mut read = Vec::new();
            from.read_to_end(&mut read).unwrap();
            read
        });
        while self.engine.waits().next().is_some() {
            self.pass(Duration::ZERO);
            std::thread::yield_now();
        }
        reader.join().unwrap()
    }
}

fn offered(actions: &[Action]) -> (u64, Vec<String>) {
    match actions {
        [Action::Offer { serial, mimes }] => (*serial, mimes.clone()),
        other => panic!("not one offer: {other:?}"),
    }
}

#[test]
fn copies_are_recorded_and_duplicates_move_up() {
    let mut test = Test::new(None, settings());
    test.text("one");
    test.text("two");
    test.text("one");
    assert_eq!(test.texts(), ["one", "two"]);
    test.text(" \n\t ");
    test.copy(&[("application/x-thing", b"x")]);
    test.copy(&[(TEXT, &[0xff, 0xfe])]);
    assert_eq!(test.texts(), ["one", "two"]);
    // From an X11 program.
    test.copy(&[("UTF8_STRING", b"three\0"), ("TARGETS", b"")]);
    assert_eq!(test.texts(), ["three", "one", "two"]);
}

#[test]
fn formats_beside_text_are_kept_and_offered_back() {
    let mut test = Test::new(None, settings());
    let asked = test.copy(&[
        (HTML, b"<b>bold</b>"),
        ("text/plain", b"plain"),
        (TEXT, b"bold"),
        (URIS, b"https://example.org\r\n"),
        (PNG, b"\x89PNG"),
    ]);
    assert_eq!(asked, [TEXT, HTML, URIS]);
    let id = test.id("bold");
    test.command(Command::Choose(id));
    let (serial, mimes) = offered(&test.engine.take_actions());
    for mime in [TEXT, "UTF8_STRING", "text/plain", HTML, URIS] {
        assert!(mimes.iter().any(|m| m == mime), "{mime}");
    }
    assert_eq!(test.paste(serial, "UTF8_STRING"), b"bold");
    assert_eq!(test.paste(serial, HTML), b"<b>bold</b>");
    assert_eq!(test.paste(serial, PNG), b"");
    // The echo of our own offer is not a copy.
    test.engine
        .selection(Some(&mimes), |_, _| panic!("asked for our own"), test.now);
}

#[test]
fn a_secret_is_never_asked_for_or_stored() {
    let dir = scratch("secret");
    let mut test = Test::new(Some(&dir), settings());
    test.text("ordinary");
    let asked = test.copy(&[(TEXT, b"hunter2"), (offer::SECRET_HINT, b"secret")]);
    assert!(asked.is_empty());
    assert_eq!(test.texts(), ["ordinary"]);
    // The password manager empties the clipboard; nothing older is put there.
    test.empty();
    test.pass(SETTLE * 2);
    assert!(test.engine.take_actions().is_empty());
    for file in fs::read_dir(dir.join("clipboard")).unwrap() {
        let bytes = fs::read(file.unwrap().path()).unwrap();
        assert!(!bytes.windows(7).any(|w| w == b"hunter2"));
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_abandoned_clipboard_is_offered_again_and_let_go() {
    let mut test = Test::new(None, settings());
    test.text("kept");
    test.empty();
    assert!(test.engine.take_actions().is_empty(), "too soon");
    test.pass(SETTLE);
    let (serial, mimes) = offered(&test.engine.take_actions());
    test.engine
        .selection(Some(&mimes), |_, _| panic!("ours"), test.now);
    assert_eq!(test.paste(serial, TEXT), b"kept");

    // Another takes over.
    test.engine.canceled(serial);
    test.text("theirs");
    test.pass(SETTLE * 2);
    assert!(test.engine.take_actions().is_empty());
    assert_eq!(test.paste(serial, TEXT), b"", "the old offer is dead");

    // Emptied just before being filled again: nothing is done.
    test.empty();
    test.text("next");
    test.pass(SETTLE * 2);
    assert!(test.engine.take_actions().is_empty());
}

#[test]
fn emptying_our_offer_is_respected() {
    let mut test = Test::new(None, settings());
    test.text("kept");
    test.empty();
    test.pass(SETTLE);
    let (serial, mimes) = offered(&test.engine.take_actions());
    test.engine
        .selection(Some(&mimes), |_, _| panic!("ours"), test.now);
    test.engine.canceled(serial);
    test.empty();
    test.pass(SETTLE * 2);
    assert!(test.engine.take_actions().is_empty());
}

#[test]
fn replaced_offers_are_not_held_on_to() {
    let mut test = Test::new(None, settings());
    test.text("a");
    test.text("b");
    for text in ["a", "b", "a"] {
        test.command(Command::Choose(test.id(text)));
    }
    assert_eq!(test.engine.offers.len(), 1);
}

#[test]
fn after_a_lost_connection_it_starts_afresh() {
    let mut test = Test::new(None, settings());
    test.text("a");
    test.command(Command::Choose(test.id("a")));
    let (_, mimes) = offered(&test.engine.take_actions());
    test.engine.set_available(false);
    test.engine.set_available(true);
    test.empty();
    test.pass(SETTLE * 2);
    assert!(test.engine.take_actions().is_empty());
    // Nothing of before is taken for an offer of ours.
    assert!(test.engine.offers.is_empty());
    test.engine.selection(Some(&mimes), |_, _| {}, test.now);
    assert_eq!(test.engine.captures.len(), 1);
}

#[test]
fn keep_alive_can_be_turned_off() {
    let mut test = Test::new(
        None,
        Settings {
            keep_alive: false,
            ..settings()
        },
    );
    test.text("kept");
    test.empty();
    test.pass(SETTLE * 2);
    assert!(test.engine.take_actions().is_empty());
}

#[test]
fn a_source_gone_before_it_was_read_is_still_kept_alive() {
    let mut test = Test::new(None, settings());
    let mut held = None;
    test.engine
        .selection(Some(&[TEXT.to_owned()]), |_, to| held = Some(to), test.now);
    test.empty();
    test.pass(SETTLE * 2);
    assert!(test.engine.take_actions().is_empty());
    File::from(held.take().unwrap()).write_all(b"late").unwrap();
    test.pass(Duration::ZERO);
    test.pass(Duration::ZERO);
    offered(&test.engine.take_actions());
}

#[test]
fn silent_endless_and_closing_sources_are_bounded() {
    let mut test = Test::new(
        None,
        Settings {
            max_text_bytes: 1024,
            ..settings()
        },
    );
    // Never writes: given up on in time.
    let mut held = None;
    test.engine
        .selection(Some(&[TEXT.to_owned()]), |_, to| held = Some(to), test.now);
    assert!(test.engine.deadline().is_some());
    test.pass(crate::clipboard::transfer::READ_TIME);
    assert_eq!(test.engine.waits().count(), 0);
    // Writes without end: given up on at the limit.
    let mut endless = None;
    test.engine.selection(
        Some(&[TEXT.to_owned()]),
        |_, to| endless = Some(to),
        test.now,
    );
    File::from(endless.take().unwrap())
        .write_all(&[b'a'; 4096])
        .unwrap();
    test.pass(Duration::ZERO);
    assert_eq!(test.engine.waits().count(), 0);
    // Closes at once.
    test.copy(&[(TEXT, b"")]);
    // Just over and just at the limit.
    test.text(&"b".repeat(1025));
    assert!(test.texts().is_empty());
    test.text(&"c".repeat(1024));
    assert_eq!(test.texts().len(), 1);
    // Text too long takes its HTML with it.
    test.copy(&[(TEXT, &[b'd'; 2000]), (HTML, b"<p>d</p>")]);
    assert_eq!(test.texts().len(), 1);
}

#[test]
fn a_reader_that_does_not_read_is_given_up_on() {
    let mut test = Test::new(None, settings());
    let big = "x".repeat(900_000);
    let mut to = None;
    test.engine
        .selection(Some(&[TEXT.to_owned()]), |_, fd| to = Some(fd), test.now);
    let (bytes, mut writer) = (big.clone(), File::from(to.take().unwrap()));
    let writing = std::thread::spawn(move || writer.write_all(bytes.as_bytes()).unwrap());
    while test.engine.waits().next().is_some() {
        test.pass(Duration::ZERO);
    }
    writing.join().unwrap();
    test.command(Command::Choose(test.id(&big)));
    let (serial, _) = offered(&test.engine.take_actions());
    let (_from, to) = pipe_with(PipeFlags::CLOEXEC).unwrap();
    test.engine.send(serial, TEXT, to, test.now);
    assert_eq!(test.engine.waits().count(), 1);
    test.pass(crate::clipboard::transfer::WRITE_TIME);
    assert_eq!(test.engine.waits().count(), 0);
}

#[test]
fn limits_trim_the_oldest_but_not_the_pinned() {
    let mut test = Test::new(
        None,
        Settings {
            max_entries: 3,
            ..settings()
        },
    );
    test.text("pinned");
    test.command(Command::Pin(test.id("pinned"), true));
    for n in 0..10 {
        test.text(&n.to_string());
    }
    assert_eq!(test.texts(), ["9", "8", "7", "pinned"]);
    test.command(Command::Configure(Settings {
        max_entries: 1,
        ..settings()
    }));
    assert_eq!(test.texts(), ["9", "pinned"]);
    test.command(Command::Clear);
    assert_eq!(test.texts(), ["pinned"]);
}

#[test]
fn removing_what_is_offered_takes_it_off_the_clipboard() {
    let mut test = Test::new(None, settings());
    test.text("a");
    test.text("b");
    test.command(Command::Choose(test.id("a")));
    assert_eq!(test.texts(), ["a", "b"]);
    let (serial, _) = offered(&test.engine.take_actions());
    test.command(Command::Delete(test.id("b")));
    assert!(test.engine.take_actions().is_empty());
    test.command(Command::Delete(test.id("a")));
    assert_eq!(test.engine.take_actions(), [Action::Withdraw]);
    assert_eq!(test.paste(serial, TEXT), b"");
    // And it is not brought back.
    test.empty();
    test.pass(SETTLE * 2);
    assert!(test.engine.take_actions().is_empty());
}

#[test]
fn off_records_nothing_and_images_can_be_left_out() {
    let mut test = Test::new(
        None,
        Settings {
            images: false,
            ..settings()
        },
    );
    assert!(test.copy(&[(PNG, b"\x89PNG")]).is_empty());
    test.command(Command::Configure(Settings {
        enabled: false,
        ..settings()
    }));
    assert!(test.copy(&[(TEXT, b"unseen")]).is_empty());
    assert!(test.texts().is_empty());
    test.command(Command::Configure(settings()));
    test.copy(&[("image/jpeg", b"jpeg"), (PNG, b"\x89PNG"), (HTML, b"<img>")]);
    let entry = test.engine.history.entries()[0].clone();
    assert_eq!(entry.formats.len(), 1);
    assert_eq!(entry.formats[0].mime, PNG);
}

#[test]
fn it_is_kept_across_restarts_and_not_without_persist() {
    use std::os::unix::fs::PermissionsExt;

    let dir = scratch("persist");
    let clipboard = dir.join("clipboard");
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let mut test = Test::new(Some(&dir), settings());
    test.copy(&[(TEXT, b"words"), (HTML, b"<i>words</i>")]);
    test.copy(&[(PNG, b"\x89PNG picture")]);
    test.command(Command::Pin(test.id("words"), true));
    assert_eq!(mode(&clipboard), 0o700);
    let files: Vec<_> = fs::read_dir(&clipboard)
        .unwrap()
        .map(|file| file.unwrap().path())
        .collect();
    assert_eq!(files.len(), 4);
    assert!(files.iter().all(|file| mode(file) == 0o600));

    let mut again = Test::new(Some(&dir), settings());
    assert_eq!(
        again.engine.history.entries(),
        test.engine.history.entries()
    );
    again.text("more");
    assert!(again.id("more") > test.engine.history.entries()[0].id);
    again.command(Command::Clear);
    assert_eq!(fs::read_dir(&clipboard).unwrap().count(), 3);

    again.command(Command::Configure(Settings {
        persist: false,
        ..settings()
    }));
    assert!(!clipboard.exists());
    again.text("memory only");
    assert!(!clipboard.exists());
    again.command(Command::Configure(settings()));
    assert!(clipboard.join("index.json").is_file());
    // Off at start: what is there goes.
    Test::new(
        Some(&dir),
        Settings {
            persist: false,
            ..settings()
        },
    );
    assert!(!clipboard.exists());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_broken_or_hostile_index_loses_only_what_is_broken() {
    let dir = scratch("broken");
    let clipboard = dir.join("clipboard");
    let index = clipboard.join("index.json");
    for broken in ["", "nonsense", "[1]", "{\"entries\":5}", "{\"next_id\":-1}"] {
        fs::create_dir_all(&clipboard).unwrap();
        fs::write(&index, broken).unwrap();
        // Lying about under the name the first entry will take.
        fs::write(clipboard.join("1-1-0.blob"), "stale").unwrap();
        let mut test = Test::new(Some(&dir), settings());
        assert!(test.texts().is_empty(), "{broken}");
        test.text("fresh");
        let again = &mut Test::new(Some(&dir), settings());
        assert_eq!(again.texts(), ["fresh"], "{broken}");
        fs::remove_dir_all(&clipboard).unwrap();
    }

    fs::create_dir_all(&clipboard).unwrap();
    fs::write(clipboard.join("1-1-0.blob"), "good").unwrap();
    fs::write(clipboard.join("9-9-0.blob"), "orphan").unwrap();
    std::os::unix::fs::symlink("/etc/hostname", clipboard.join("5-5-0.blob")).unwrap();
    rustix::fs::mknodat(
        rustix::fs::CWD,
        clipboard.join("6-6-0.blob"),
        rustix::fs::FileType::Fifo,
        0o600.into(),
        0,
    )
    .unwrap();
    let entry = |id: u64, mime: &str| {
        format!("{{\"id\":{id},\"seq\":{id},\"content\":{id},\"formats\":[\"{mime}\"]}}")
    };
    let entries = [
        entry(1, TEXT),
        entry(1, TEXT),
        entry(2, TEXT),
        entry(3, "application/x-evil"),
        entry(4, "../../etc/passwd"),
        entry(5, TEXT),
        entry(6, TEXT),
        entry(u64::MAX, TEXT),
        "7".into(),
        "{\"id\":\"x\"}".into(),
    ];
    fs::write(
        &index,
        format!(
            "{{\"next_id\":18446744073709551615,\"entries\":[{}]}}",
            entries.join(",")
        ),
    )
    .unwrap();
    let mut test = Test::new(Some(&dir), settings());
    assert_eq!(test.texts(), ["good"]);
    assert!(!clipboard.join("9-9-0.blob").exists());
    test.text("new");
    assert_eq!(test.texts(), ["new", "good"]);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn what_cannot_be_written_does_not_keep_the_rest_from_disk() {
    let dir = scratch("unwritable");
    let clipboard = dir.join("clipboard");
    let mut test = Test::new(Some(&dir), settings());
    test.text("old");
    let old = clipboard.join("1-1-0.blob");
    assert!(old.is_file());
    // Neither the index nor the next entry can be put in place, which is what
    // a full disk comes to.
    fs::remove_file(clipboard.join("index.json")).unwrap();
    fs::create_dir_all(clipboard.join("index.json/x")).unwrap();
    fs::create_dir_all(clipboard.join("2-2-0.blob/x")).unwrap();
    test.text("new");
    test.command(Command::Clear);
    assert!(!old.exists(), "removed all the same");
    assert!(test.engine.deadline().is_some());

    test.text("newer");
    test.text("newest");
    fs::remove_dir_all(clipboard.join("index.json")).unwrap();
    test.pass(SAVE_AGAIN);
    assert!(test.engine.deadline().is_none());
    assert_eq!(
        Test::new(Some(&dir), settings()).texts(),
        ["newest", "newer"]
    );
    // Not halfling's, whatever they are called.
    for name in ["notes.tmp", "a-b-c.blob", "1-2.blob"] {
        fs::write(clipboard.join(name), "").unwrap();
    }
    test.command(Command::Configure(Settings {
        persist: false,
        ..settings()
    }));
    assert_eq!(fs::read_dir(&clipboard).unwrap().count(), 4);
    fs::remove_dir_all(dir).unwrap();
}

/// What the engine says to the compositor after `run`.
fn said(test: &mut Test, command: Command) -> Vec<Action> {
    test.engine.take_actions();
    test.command(command);
    test.engine.take_actions()
}

fn offered_text(test: &mut Test, actions: &[Action]) -> bool {
    let [Action::Offer { serial, mimes }] = actions else {
        return false;
    };
    test.engine
        .selection(Some(mimes), |_, _| panic!("our own"), test.now);
    *serial > 0 && mimes.iter().any(|mime| mime == TEXT)
}

#[test]
fn an_unwanted_screenshot_gives_way_to_what_was_there() {
    let mut test = Test::new(None, settings());
    test.text("kept");
    test.copy(&[(PNG, b"shot")]);
    assert_eq!(test.engine.history.entries().len(), 2);
    let actions = said(&mut test, Command::UndoScreenshot);
    assert!(offered_text(&mut test, &actions), "{actions:?}");
    assert_eq!(test.texts(), ["kept"]);
    assert_eq!(test.engine.history.entries().len(), 1);
}

#[test]
fn a_screenshot_announced_before_it_arrives_is_undone_on_arrival() {
    let mut test = Test::new(None, settings());
    test.text("kept");
    assert!(said(&mut test, Command::UndoScreenshot).is_empty());
    test.copy(&[(PNG, b"shot")]);
    let actions = test.engine.take_actions();
    assert!(offered_text(&mut test, &actions), "{actions:?}");
    assert_eq!(test.engine.history.entries().len(), 1);
    // Not for ever.
    said(&mut test, Command::UndoScreenshot);
    test.pass(Duration::from_secs(3));
    test.copy(&[(PNG, b"wanted")]);
    assert_eq!(test.engine.history.entries().len(), 2);
}

#[test]
fn a_later_copy_is_not_undone_and_a_secret_is_not_brought_back() {
    let mut test = Test::new(None, settings());
    test.text("old");
    test.copy(&[(PNG, b"shot")]);
    test.text("newer");
    assert!(said(&mut test, Command::UndoScreenshot).is_empty());
    assert_eq!(test.engine.history.entries().len(), 3);

    let mut test = Test::new(None, settings());
    test.text("old");
    test.copy(&[(TEXT, b"pw"), ("x-kde-passwordManagerHint", b"secret")]);
    test.copy(&[(PNG, b"shot")]);
    assert_eq!(said(&mut test, Command::UndoScreenshot), [Action::Empty]);
    assert_eq!(test.texts(), ["old"]);
}

#[test]
fn a_picture_given_by_the_shell_is_offered_even_with_the_history_off() {
    for enabled in [true, false] {
        let mut test = Test::new(
            None,
            Settings {
                enabled,
                ..settings()
            },
        );
        let actions = said(&mut test, Command::Put(b"png".to_vec().into()));
        assert!(
            matches!(&actions[..], [Action::Offer { mimes, .. }] if mimes[0] == PNG),
            "{actions:?}"
        );
        assert_eq!(test.engine.history.entries().len(), usize::from(enabled));
    }
}
