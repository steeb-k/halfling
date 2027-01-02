//! Changing values in the user file, for `halflingctl config set`, the shell's
//! own switches and the settings application. Comments, order and everything
//! else in the file stay as they are, a change that would make the file invalid
//! is refused, and the file is replaced in one step so that a reader never sees
//! half of it.
//!
//! Several keys are written at once with [`prepare`], whose result can also put
//! the file back as it was ([`restore`]).
//!
//! Two edits made here at the same moment take turns. An editor that saves the
//! file in that moment may still lose, or undo, the change.

use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::gestures::GestureApp;
use crate::niri::{Bind, canonical_key};
use crate::shortcuts::Binds;
use crate::wallpaper::string_array;
use serde::{Deserialize, Serialize};
use toml_edit::{ArrayOfTables, DocumentMut, InlineTable, Item, Key, Table, TableLike, Value};

use crate::rules::WindowRule;
use crate::{Loaded, Paths, load_layers};

/// Why nothing was written.
#[derive(Debug)]
pub enum EditError {
    /// Neither `XDG_CONFIG_HOME` nor `HOME` says where the user file is.
    NoUserFile,
    /// The key path cannot be used.
    Key(String),
    /// The file, as it is or as it would become, is not acceptable.
    Invalid(String),
    Io(PathBuf, io::Error),
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoUserFile => f.write_str("neither XDG_CONFIG_HOME nor HOME is set"),
            Self::Key(message) | Self::Invalid(message) => f.write_str(message),
            Self::Io(path, error) => write!(f, "{}: {error}", path.display()),
        }
    }
}

impl std::error::Error for EditError {}

/// Whether the file was rewritten.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Written,
    /// It already said so.
    Unchanged,
}

/// A value to write.
#[derive(Debug, Clone, PartialEq)]
pub enum Scalar {
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
    List(Vec<Scalar>),
}

impl Scalar {
    fn value(&self) -> Value {
        match self {
            Self::Bool(value) => Value::from(*value),
            Self::Int(value) => Value::from(*value),
            Self::Float(value) => Value::from(*value),
            Self::Text(value) => Value::from(value.as_str()),
            Self::List(values) => Value::Array(values.iter().map(Self::value).collect()),
        }
    }
}

/// One key of a change: the parts of its path, and what it is to say. `None`
/// removes it.
#[derive(Debug, Clone, PartialEq)]
pub struct Edit {
    pub key: Vec<String>,
    pub value: Option<Scalar>,
}

impl Edit {
    pub fn set<S: Into<String>>(key: impl IntoIterator<Item = S>, value: Scalar) -> Self {
        Self {
            key: key.into_iter().map(Into::into).collect(),
            value: Some(value),
        }
    }

    pub fn unset<S: Into<String>>(key: impl IntoIterator<Item = S>) -> Self {
        Self {
            key: key.into_iter().map(Into::into).collect(),
            value: None,
        }
    }
}

/// A change that has been checked and is ready to be written.
#[derive(Debug, Clone)]
pub struct Prepared {
    saved: Saved,
}

/// What [`restore`] needs to take a change back. It can be stored, so that a
/// change is still taken back after a crash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Saved {
    file: PathBuf,
    /// The whole file before the change; `None` if there was none.
    before: Option<String>,
    /// The whole file as the change wrote it.
    after: String,
    /// What each key said before, as TOML; `None` if it was absent.
    previous: Vec<(Vec<String>, Option<String>)>,
    /// Tables the change had to make, outermost first.
    created: Vec<Vec<String>>,
}

impl Prepared {
    /// What halfling would read once this is written.
    pub fn loaded(&self, paths: &Paths) -> Loaded {
        check(paths, &self.saved.file, &self.saved.after)
    }

    pub fn saved(&self) -> &Saved {
        &self.saved
    }

    /// Writes the file, once, unless it has changed since [`prepare`].
    pub fn commit(&self) -> Result<Change, EditError> {
        let Saved {
            file,
            before,
            after,
            ..
        } = &self.saved;
        let _alone = exclusive(file);
        if read_existing(file)? != *before {
            return Err(EditError::Invalid(format!(
                "{} was changed by something else just now",
                file.display()
            )));
        }
        let old = before.as_deref().unwrap_or_default();
        write(file, old, after)
    }
}

/// Applies `edits` to the user file's text without writing it. The result must
/// be acceptable as a whole; keys are not checked one by one, so keys that are
/// only valid together work.
pub fn prepare(paths: &Paths, edits: &[Edit]) -> Result<Prepared, EditError> {
    let file = paths.user.as_deref().ok_or(EditError::NoUserFile)?;
    let _alone = exclusive(file);
    let before = read_existing(file)?;
    let old = before.clone().unwrap_or_default();
    let original = parse(file, &old)?;
    let checked = check(paths, file, &old);

    let mut document = original.clone();
    let mut previous = Vec::new();
    let mut created: Vec<Vec<String>> = Vec::new();
    for edit in edits {
        let name = edit.key.join(".");
        if edit.key.is_empty() {
            return Err(EditError::Key("the key is empty".into()));
        }
        previous.push((edit.key.clone(), value_at(original.as_table(), &edit.key)));
        match &edit.value {
            Some(value) => {
                for length in 1..edit.key.len() {
                    let table = edit.key[..length].to_vec();
                    if !exists(original.as_table(), &table) && !created.contains(&table) {
                        created.push(table);
                    }
                }
                let path = keys(&edit.key);
                set_in(document.as_table_mut(), false, &path, value.value())
                    .map_err(|problem| EditError::Key(format!("`{name}`: {problem}")))?;
            }
            None => remove(&mut document, &keys(&edit.key)),
        }
    }
    let after = document.to_string();
    accept(paths, file, &after, &checked).map_err(EditError::Invalid)?;
    Ok(Prepared {
        saved: Saved {
            file: file.to_owned(),
            before,
            after,
            previous,
            created,
        },
    })
}

/// Writes several keys in one step.
pub fn apply(paths: &Paths, edits: &[Edit]) -> Result<Change, EditError> {
    prepare(paths, edits)?.commit()
}

/// Takes a change back. If nothing else has written the file since, it becomes
/// byte for byte what it was, or goes away if there was none. Otherwise only
/// the changed keys are put back: those that were absent are removed again, and
/// those that no longer say what the change wrote are someone else's now and
/// stay.
pub fn restore(saved: &Saved) -> Result<Change, EditError> {
    let file = &saved.file;
    let _alone = exclusive(file);
    let current = read_existing(file)?;
    if current == saved.before {
        return Ok(Change::Unchanged);
    }
    if current.as_deref() == Some(saved.after.as_str()) {
        let target = resolve(file);
        match &saved.before {
            Some(before) => replace(&target, before),
            None => fs::remove_file(&target),
        }
        .map_err(|error| EditError::Io(target, error))?;
        return Ok(Change::Written);
    }
    let current = current.unwrap_or_default();
    let mut document = parse(file, &current)?;
    let written = parse(file, &saved.after)?;
    for (key, previous) in &saved.previous {
        if value_at(document.as_table(), key) != value_at(written.as_table(), key) {
            continue;
        }
        match previous {
            Some(text) => {
                let value = text.parse::<Value>().map_err(|error| {
                    EditError::Invalid(format!("cannot restore `{}`: {error}", key.join(".")))
                })?;
                set_in(document.as_table_mut(), false, &keys(key), value)
                    .map_err(|problem| EditError::Key(format!("`{}`: {problem}", key.join("."))))?;
            }
            None => remove(&mut document, &keys(key)),
        }
    }
    for table in saved.created.iter().rev() {
        if is_empty_table(document.as_table(), table) {
            remove(&mut document, &keys(table));
        }
    }
    write(file, &current, &document.to_string())
}

fn keys(path: &[String]) -> Vec<Key> {
    path.iter().map(Key::new).collect()
}

fn item_at<'a>(table: &'a Table, path: &[String]) -> Option<&'a Item> {
    let (first, rest) = path.split_first()?;
    let mut item = table.get(first)?;
    for part in rest {
        item = item.as_table_like()?.get(part)?;
    }
    Some(item)
}

fn exists(table: &Table, path: &[String]) -> bool {
    item_at(table, path).is_some_and(|item| !item.is_none())
}

fn is_empty_table(table: &Table, path: &[String]) -> bool {
    item_at(table, path)
        .and_then(Item::as_table_like)
        .is_some_and(TableLike::is_empty)
}

/// The value of a key as TOML text, without comments or surrounding space.
fn value_at(table: &Table, path: &[String]) -> Option<String> {
    // A table is kept as an inline one, which says the same.
    let mut value = item_at(table, path)?.clone().into_value().ok()?;
    value.decor_mut().clear();
    Some(value.to_string())
}

/// Removes a key, keeping comments that are not its own.
fn remove(document: &mut DocumentMut, path: &[Key]) {
    if let Some(Some(comment)) = unset_in(document.as_table_mut(), path) {
        let trailing = document.trailing().as_str().unwrap_or_default().to_owned();
        document.set_trailing(comment + &trailing);
    }
}

/// Takes a folder out of `wallpaper.directories`. Only the list changes:
/// nothing on disk is touched.
pub fn remove_wallpaper_folder(paths: &Paths, entry: &str) -> Result<Change, EditError> {
    let listed = crate::load(paths).config.wallpaper.directories;
    if !listed.iter().any(|known| known == entry) {
        return Ok(Change::Unchanged);
    }
    let kept: Vec<String> = listed.into_iter().filter(|known| known != entry).collect();
    set(paths, "wallpaper.directories", &string_array(&kept))
}

/// Sets `key` (a dotted TOML key, such as `appearance.color_scheme` or
/// `niri.binds."Mod+Alt+Y".action`) in the user file, creating the file if need be.
///
/// `value` is read as a TOML value where that gives an acceptable file
/// (`40`, `true`, `["clock"]`), and otherwise as a plain string (`dark`).
pub fn set(paths: &Paths, key: &str, value: &str) -> Result<Change, EditError> {
    let file = paths.user.as_deref().ok_or(EditError::NoUserFile)?;
    let path = key_path(key)?;
    let _alone = exclusive(file);
    let old = read(file)?;
    let document = parse(file, &old)?;
    let before = check(paths, file, &old);

    let typed = value.parse::<Value>().ok().map(|mut value| {
        value.decor_mut().clear();
        value
    });
    // Quotes say that a string is meant, and are not part of it.
    let quoted = value.starts_with(['"', '\'']);
    let plain = (typed.is_none() || !quoted).then(|| Value::from(value));

    let mut refusal = None;
    for candidate in typed.into_iter().chain(plain) {
        let mut document = document.clone();
        set_in(document.as_table_mut(), false, &path, candidate)
            .map_err(|problem| EditError::Key(format!("`{key}`: {problem}")))?;
        let new = document.to_string();
        match accept(paths, file, &new, &before) {
            Ok(()) => return write(file, &old, &new),
            // The first reason is about the value as it was most likely meant.
            Err(problem) => {
                refusal.get_or_insert(problem);
            }
        }
    }
    Err(EditError::Invalid(refusal.unwrap_or_else(|| {
        format!("`{value}` is not a usable value")
    })))
}

/// Removes `key` from the user file. A key that is not there is not an error.
pub fn unset(paths: &Paths, key: &str) -> Result<Change, EditError> {
    let file = paths.user.as_deref().ok_or(EditError::NoUserFile)?;
    let path = key_path(key)?;
    let _alone = exclusive(file);
    let old = read(file)?;
    let mut document = parse(file, &old)?;
    let before = check(paths, file, &old);

    let Some(orphaned) = unset_in(document.as_table_mut(), &path) else {
        return Ok(Change::Unchanged);
    };
    if let Some(comment) = orphaned {
        let trailing = document.trailing().as_str().unwrap_or_default().to_owned();
        document.set_trailing(comment + &trailing);
    }
    let new = document.to_string();
    accept(paths, file, &new, &before).map_err(EditError::Invalid)?;
    write(file, &old, &new)
}

fn key_path(key: &str) -> Result<Vec<Key>, EditError> {
    Key::parse(key).map_err(|_| {
        EditError::Key(format!(
            "`{key}` is not a key path; quote parts with other characters, as in \
             niri.binds.\"Mod+Alt+Y\".action"
        ))
    })
}

/// The file's text, empty if there is none.
fn read(file: &Path) -> Result<String, EditError> {
    Ok(read_existing(file)?.unwrap_or_default())
}

/// The file's text, `None` if there is none.
fn read_existing(file: &Path) -> Result<Option<String>, EditError> {
    match fs::read_to_string(file) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(EditError::Io(file.to_owned(), error)),
    }
}

/// How long to wait for another program's edit, which takes a few milliseconds.
const LOCK_PATIENCE: Duration = Duration::from_secs(3);

/// Edits from this program take turns here first, however long that takes, so
/// that only one of them at a time waits for the lock other programs see.
static TURN: Mutex<()> = Mutex::new(());

/// What [`exclusive`] gives: nothing else edits the user file while it lives.
struct Alone {
    _directory: Option<fs::File>,
    _turn: MutexGuard<'static, ()>,
}

/// Keeps other edits of the user file out while the result lives, so that of
/// two at once neither is lost. The directory is locked: the file itself is
/// replaced. Where that is not possible, or another program holds it for too
/// long, the edit goes ahead: that is no reason to refuse.
fn exclusive(file: &Path) -> Alone {
    let turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    Alone {
        _directory: locked_directory(file),
        _turn: turn,
    }
}

fn locked_directory(file: &Path) -> Option<fs::File> {
    let target = resolve(file);
    let directory = fs::File::open(target.parent()?).ok()?;
    let deadline = Instant::now() + LOCK_PATIENCE;
    loop {
        match directory.try_lock() {
            Ok(()) => return Some(directory),
            Err(fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(_) => return None,
        }
    }
}

fn parse(file: &Path, text: &str) -> Result<DocumentMut, EditError> {
    text.parse().map_err(|error| {
        EditError::Invalid(format!(
            "{} has a syntax error, which has to be fixed first: {error}",
            file.display()
        ))
    })
}

/// What halfling would make of the system file and this text as the user file.
fn check(paths: &Paths, file: &Path, text: &str) -> Loaded {
    let system = match fs::read_to_string(&paths.system) {
        Ok(text) => Some((paths.system.clone(), Ok(text))),
        // Missing or unreadable, it takes no part in what the user file means.
        Err(_) => None,
    };
    load_layers(
        system
            .into_iter()
            .chain([(file.to_owned(), Ok(text.to_owned()))]),
    )
}

/// Refuses a new text that halfling would reject, or that gained a key it does
/// not know (a typing mistake, most likely).
fn accept(paths: &Paths, file: &Path, new: &str, before: &Loaded) -> Result<(), String> {
    let after = check(paths, file, new);
    if let Some(error) = after.errors.iter().find(|error| error.file == file) {
        return Err(error.to_string());
    }
    if let Some(warning) = after
        .warnings
        .iter()
        .find(|warning| warning.file == file && !before.warnings.contains(warning))
    {
        return Err(format!("unknown key `{}`", warning.key));
    }
    // A key halfling will not take, unless a person's own hand put it there.
    let had = working(&before.config.niri.binds);
    if let Some((key, reason)) = working(&after.config.niri.binds)
        .keys()
        .filter(|key| !had.contains_key(*key))
        .find_map(|key| crate::shortcuts::refusal(key).map(|reason| (key.clone(), reason)))
    {
        return Err(format!("{key} cannot be a shortcut. {reason}"));
    }
    Ok(())
}

fn set_in(
    table: &mut dyn TableLike,
    inline: bool,
    path: &[Key],
    mut value: Value,
) -> Result<(), &'static str> {
    let Some((key, rest)) = path.split_first() else {
        return Err("the key is empty");
    };
    let name = key.get();
    if rest.is_empty() {
        match table.get_mut(name) {
            Some(Item::Value(old)) => {
                // Keeps a comment at the end of the line.
                *value.decor_mut() = old.decor().clone();
                *old = value;
            }
            Some(Item::None) | None => {
                table.insert(name, Item::Value(value));
            }
            Some(_) => return Err("this is a table; set one of the keys in it"),
        }
        return Ok(());
    }
    if !table.contains_key(name) {
        let child = if inline {
            Item::Value(Value::InlineTable(InlineTable::new()))
        } else {
            let mut child = Table::new();
            // No header of its own unless it gets values.
            child.set_implicit(true);
            Item::Table(child)
        };
        table.insert(name, child);
    }
    let item = table.get_mut(name).ok_or("the key is missing")?;
    let inline = item.is_inline_table();
    let child = item
        .as_table_like_mut()
        .ok_or("part of the key path is not a table")?;
    set_in(child, inline, rest, value)
}

/// `None` if the key was not there. Otherwise, comments that stood on their own
/// above it and found no new place.
fn unset_in(table: &mut Table, path: &[Key]) -> Option<Option<String>> {
    let (key, rest) = path.split_first()?;
    let name = key.get();
    if !rest.is_empty() {
        return match table.get_mut(name)? {
            Item::Table(child) => {
                let comment = unset_in(child, rest)?;
                // A heading over nothing says nothing, unless someone wrote
                // something beside it.
                if child.is_empty() && !has_comment(child.decor()) {
                    table.remove(name);
                }
                Some(comment)
            }
            item => remove_inline(item.as_table_like_mut()?, rest).then_some(None),
        };
    }
    if !table.contains_key(name) {
        return None;
    }

    // A comment directly above the key is about it and goes with it. One set
    // off by an empty line (a file's heading, say) is not, and stays.
    let prefix = table
        .key(name)
        .and_then(|key| key.leaf_decor().prefix())
        .and_then(|prefix| prefix.as_str())
        .unwrap_or_default();
    let detached = prefix
        .rfind("\n\n")
        .map(|at| prefix[..at + 2].to_owned())
        .filter(|detached| detached.contains('#'));

    let next = table
        .iter()
        .skip_while(|(other, _)| *other != name)
        .nth(1)
        .map(|(next, _)| next.to_owned());
    table.remove(name);

    // Whatever now follows takes the comment over.
    Some(detached.filter(|detached| !next.is_some_and(|next| prepend(table, &next, detached))))
}

fn has_comment(decor: &toml_edit::Decor) -> bool {
    [decor.prefix(), decor.suffix()]
        .into_iter()
        .flatten()
        .any(|raw| raw.as_str().is_none_or(|text| text.contains('#')))
}

/// Puts `comment` in front of the entry called `name`.
fn prepend(table: &mut Table, name: &str, comment: &str) -> bool {
    let joined = |decor: &toml_edit::Decor, otherwise: &str| {
        let old = decor.prefix().and_then(|prefix| prefix.as_str());
        format!("{comment}{}", old.unwrap_or(otherwise))
    };
    if table.get(name).is_some_and(Item::is_value) {
        return table.key_mut(name).is_some_and(|mut key| {
            let prefix = joined(key.leaf_decor(), "");
            key.leaf_decor_mut().set_prefix(prefix);
            true
        });
    }
    match table.get_mut(name) {
        // `a.b = 1` lines: the comment goes before the first of them.
        Some(Item::Table(child)) if child.is_dotted() => {
            let first = child.iter().next().map(|(first, _)| first.to_owned());
            first.is_some_and(|first| prepend(child, &first, comment))
        }
        Some(Item::Table(child)) if !child.is_implicit() => {
            let prefix = joined(child.decor(), "\n");
            child.decor_mut().set_prefix(prefix);
            true
        }
        _ => false,
    }
}

fn remove_inline(table: &mut dyn TableLike, path: &[Key]) -> bool {
    let Some((key, rest)) = path.split_first() else {
        return false;
    };
    if rest.is_empty() {
        return table.remove(key.get()).is_some();
    }
    table
        .get_mut(key.get())
        .and_then(Item::as_table_like_mut)
        .is_some_and(|child| remove_inline(child, rest))
}

/// A change to `[[niri.window_rules]]`. A rule is named by where it was and
/// what it said, so that a file edited meanwhile is not changed by mistake.
#[derive(Debug, Clone)]
// Made one at a time, by a person.
#[allow(clippy::large_enum_variant)]
pub enum RuleChange {
    /// At the end, where it wins over the others.
    Add(WindowRule),
    Insert {
        at: usize,
        rule: WindowRule,
    },
    Replace {
        at: usize,
        old: WindowRule,
        new: WindowRule,
    },
    Remove {
        at: usize,
        old: WindowRule,
    },
    /// To the position `to`, counted in the list without the rule.
    Move {
        at: usize,
        old: WindowRule,
        to: usize,
    },
}

fn locate(rules: &[WindowRule], at: usize, old: &WindowRule) -> Result<usize, EditError> {
    if rules.get(at) == Some(old) {
        return Ok(at);
    }
    rules.iter().position(|rule| rule == old).ok_or_else(|| {
        EditError::Invalid(format!(
            "the rule \"{}\" was changed in the file meanwhile",
            old.title()
        ))
    })
}

impl RuleChange {
    fn apply(&self, rules: &mut Vec<WindowRule>) -> Result<(), EditError> {
        match self {
            Self::Add(rule) => rules.push(rule.clone()),
            Self::Insert { at, rule } => rules.insert((*at).min(rules.len()), rule.clone()),
            Self::Replace { at, old, new } => {
                let at = locate(rules, *at, old)?;
                rules[at] = new.clone();
            }
            Self::Remove { at, old } => {
                let at = locate(rules, *at, old)?;
                rules.remove(at);
            }
            Self::Move { at, old, to } => {
                let at = locate(rules, *at, old)?;
                let rule = rules.remove(at);
                rules.insert((*to).min(rules.len()), rule);
            }
        }
        Ok(())
    }
}

/// Changes the list of window rules. The list changed is the one the files hold
/// now; if it comes from the system file, the user file gets a whole copy, as
/// a list replaces a list. Rules that stay as they were keep their comments.
pub fn change_window_rules(paths: &Paths, change: &RuleChange) -> Result<Change, EditError> {
    let file = paths.user.as_deref().ok_or(EditError::NoUserFile)?;
    let _alone = exclusive(file);
    let before = read_existing(file)?;
    let old = before.clone().unwrap_or_default();
    let mut document = parse(file, &old)?;
    let checked = check(paths, file, &old);
    // Its rules would be missing from the list, and so be lost.
    if let Some(error) = checked.errors.iter().find(|error| error.file == file) {
        return Err(EditError::Invalid(format!(
            "{error}; this has to be fixed first"
        )));
    }
    let mut rules = checked.config.niri.window_rules.clone();
    change.apply(&mut rules)?;

    let system_has = !check(paths, file, "").config.niri.window_rules.is_empty();
    write_rules(&mut document, &rules, system_has);
    let after = document.to_string();
    accept(paths, file, &after, &checked).map_err(EditError::Invalid)?;
    if check(paths, file, &after).config.niri.window_rules != rules {
        return Err(EditError::Invalid(
            "the rules could not be written without changing them".into(),
        ));
    }
    if read_existing(file)? != before {
        return Err(EditError::Invalid(format!(
            "{} was changed by something else just now",
            file.display()
        )));
    }
    write(file, &old, &after)
}

fn rule_value(value: &toml::Value) -> Value {
    match value {
        toml::Value::String(text) => Value::from(text.as_str()),
        toml::Value::Integer(number) => Value::from(*number),
        toml::Value::Float(number) => Value::from(*number),
        toml::Value::Boolean(on) => Value::from(*on),
        toml::Value::Datetime(time) => Value::from(time.to_string()),
        toml::Value::Array(list) => Value::Array(list.iter().map(rule_value).collect()),
        toml::Value::Table(table) => Value::InlineTable(
            table
                .iter()
                .map(|(key, value)| (key.as_str(), rule_value(value)))
                .collect(),
        ),
    }
}

/// The name and switch first, then what it matches, then what it does.
fn rule_table(rule: &WindowRule) -> Table {
    let mut values = rule.to_table();
    let mut table = Table::new();
    for key in ["name", "enabled", "match", "exclude"] {
        if let Some(value) = values.remove(key) {
            table.insert(key, Item::Value(rule_value(&value)));
        }
    }
    for (key, value) in &values {
        table.insert(key, Item::Value(rule_value(value)));
    }
    table
}

/// The rule a table of the user file says, its sub-tables included.
fn read_table(table: &Table) -> Option<WindowRule> {
    let mut document = DocumentMut::new();
    for (key, item) in table {
        document.insert(key, item.clone());
    }
    WindowRule::from_table(document.to_string().parse().ok()?).ok()
}

/// Puts a table and those inside it together. A `[niri.window_rules.border]`
/// left where it was would become part of another rule.
fn place(table: &mut Table, position: Option<isize>) {
    table.set_position(position);
    for (_, item) in table.iter_mut() {
        match item {
            Item::Table(child) => place(child, position),
            Item::ArrayOfTables(children) => {
                for child in children.iter_mut() {
                    place(child, position);
                }
            }
            _ => {}
        }
    }
}

fn write_rules(document: &mut DocumentMut, rules: &[WindowRule], system_has: bool) {
    let mut old: Vec<(Option<WindowRule>, Table)> = document
        .get("niri")
        .and_then(|niri| niri.get("window_rules"))
        .and_then(Item::as_array_of_tables)
        .map(|tables| {
            tables
                .iter()
                .map(|table| (read_table(table), table.clone()))
                .collect()
        })
        .unwrap_or_default();

    let mut tables = ArrayOfTables::new();
    for rule in rules {
        let same = old
            .iter()
            .position(|(known, _)| known.as_ref() == Some(rule));
        let table = if let Some(at) = same {
            old.remove(at).1
        } else {
            let mut table = rule_table(rule);
            // A comment above the rule of this name stays with it.
            if let Some((_, previous)) = old.iter().find(|(known, _)| {
                known
                    .as_ref()
                    .is_some_and(|known| !rule.name.is_empty() && known.name == rule.name)
            }) {
                *table.decor_mut() = previous.decor().clone();
            }
            table
        };
        tables.push(table);
    }
    // Where each stood says nothing about where it stands now.
    let start = tables.iter().filter_map(Table::position).min();
    for table in tables.iter_mut() {
        place(table, start);
    }

    if tables.is_empty() && !system_has {
        remove(document, &[Key::new("niri"), Key::new("window_rules")]);
        return;
    }
    let niri = document.entry("niri").or_insert_with(|| {
        let mut table = Table::new();
        table.set_implicit(true);
        Item::Table(table)
    });
    match niri {
        Item::Table(niri) if !tables.is_empty() => {
            niri.insert("window_rules", Item::ArrayOfTables(tables));
        }
        // `niri = { … }`, or an empty list that has to be said.
        niri => {
            if let Some(niri) = niri.as_table_like_mut() {
                let list = tables
                    .into_iter()
                    .map(|table| Value::InlineTable(table.into_inline_table()));
                niri.insert("window_rules", Item::Value(Value::Array(list.collect())));
            }
        }
    }
}

fn app_table(app: &GestureApp) -> Table {
    // The schema is made of what TOML can say.
    let mut values = toml::Table::try_from(app).unwrap_or_default();
    let mut table = Table::new();
    for key in ["name", "enabled", "app_id", "left", "right", "trigger"] {
        if let Some(value) = values.remove(key) {
            table.insert(key, Item::Value(rule_value(&value)));
        }
    }
    for (key, value) in &values {
        table.insert(key, Item::Value(rule_value(value)));
    }
    table
}

fn read_app(table: &Table) -> Option<GestureApp> {
    let mut document = DocumentMut::new();
    for (key, item) in table {
        document.insert(key, item.clone());
    }
    toml::from_str(&document.to_string()).ok()
}

fn write_apps(document: &mut DocumentMut, apps: &[GestureApp]) {
    let mut old: Vec<(Option<GestureApp>, Table)> = document
        .get("gestures")
        .and_then(|gestures| gestures.get("apps"))
        .and_then(Item::as_array_of_tables)
        .map(|tables| {
            tables
                .iter()
                .map(|table| (read_app(table), table.clone()))
                .collect()
        })
        .unwrap_or_default();

    let mut tables = ArrayOfTables::new();
    for app in apps {
        // One that stays as it was keeps its comments.
        let same = old
            .iter()
            .position(|(known, _)| known.as_ref() == Some(app));
        tables.push(match same {
            Some(at) => old.remove(at).1,
            None => app_table(app),
        });
    }
    let start = tables.iter().filter_map(Table::position).min();
    for table in tables.iter_mut() {
        place(table, start);
    }

    let gestures = document.entry("gestures").or_insert_with(|| {
        let mut table = Table::new();
        table.set_implicit(true);
        Item::Table(table)
    });
    match gestures {
        Item::Table(gestures) if !tables.is_empty() => {
            gestures.insert("apps", Item::ArrayOfTables(tables));
        }
        // `gestures = { … }`, or no entry at all, which has to be said: the
        // built-in list is not empty.
        gestures => {
            if let Some(gestures) = gestures.as_table_like_mut() {
                let list = tables
                    .into_iter()
                    .map(|table| Value::InlineTable(table.into_inline_table()));
                gestures.insert("apps", Item::Value(Value::Array(list.collect())));
            }
        }
    }
}

/// Replaces `[[gestures.apps]]` in the user file. `old` is the list the change
/// was made from: if the files say something else by now, nothing is written.
pub fn change_gesture_apps(
    paths: &Paths,
    old: &[GestureApp],
    new: &[GestureApp],
) -> Result<Change, EditError> {
    let file = paths.user.as_deref().ok_or(EditError::NoUserFile)?;
    let _alone = exclusive(file);
    let before = read_existing(file)?;
    let text = before.clone().unwrap_or_default();
    let mut document = parse(file, &text)?;
    let checked = check(paths, file, &text);
    if let Some(error) = checked.errors.iter().find(|error| error.file == file) {
        return Err(EditError::Invalid(format!(
            "{error}; this has to be fixed first"
        )));
    }
    if checked.config.gestures.apps != old {
        return Err(EditError::Invalid(
            "the list was changed in the file meanwhile".into(),
        ));
    }
    if old == new {
        return Ok(Change::Unchanged);
    }
    write_apps(&mut document, new);
    let after = document.to_string();
    accept(paths, file, &after, &checked).map_err(EditError::Invalid)?;
    if check(paths, file, &after).config.gestures.apps != new {
        return Err(EditError::Invalid(
            "the list could not be written without changing it".into(),
        ));
    }
    if read_existing(file)? != before {
        return Err(EditError::Invalid(format!(
            "{} was changed by something else just now",
            file.display()
        )));
    }
    write(file, &text, &after)
}

/// What the files say without the user's one: what "reset" goes back to.
pub fn without_user(paths: &Paths) -> Loaded {
    crate::load(&Paths {
        user: None,
        ..paths.clone()
    })
}

/// Checks and readies a change of `[niri.binds]` from `old`, the merged table
/// the change was made from, to `new`. Only the user file is written: an entry
/// says what differs from the layers below, `disabled = true` for a key they
/// bind and `new` does not, and entries the change does not touch stay as they
/// are written.
pub fn prepare_binds(paths: &Paths, old: &Binds, new: &Binds) -> Result<Prepared, EditError> {
    let file = paths.user.as_deref().ok_or(EditError::NoUserFile)?;
    let _alone = exclusive(file);
    let before = read_existing(file)?;
    let text = before.clone().unwrap_or_default();
    let mut document = parse(file, &text)?;
    let checked = check(paths, file, &text);
    if let Some(error) = checked.errors.iter().find(|error| error.file == file) {
        return Err(EditError::Invalid(format!(
            "{error}; this has to be fixed first"
        )));
    }
    if checked.config.niri.binds != *old {
        return Err(EditError::Invalid(
            "the shortcuts were changed in the file meanwhile".into(),
        ));
    }
    let base = without_user(paths).config.niri.binds;
    write_binds(&mut document, &base, old, new);
    let after = document.to_string();
    accept(paths, file, &after, &checked).map_err(EditError::Invalid)?;
    let got = check(paths, file, &after).config.niri.binds;
    if working(&got) != working(new) {
        return Err(EditError::Invalid(
            "the shortcuts could not be written without changing them".into(),
        ));
    }
    Ok(Prepared {
        saved: Saved {
            file: file.to_owned(),
            before,
            after,
            previous: Vec::new(),
            created: Vec::new(),
        },
    })
}

/// The binds that do something.
fn working(binds: &Binds) -> Binds {
    binds
        .iter()
        .filter(|(_, bind)| !bind.disabled && !bind.action.is_empty())
        .map(|(key, bind)| (key.clone(), bind.clone()))
        .collect()
}

fn write_binds(document: &mut DocumentMut, base: &Binds, old: &Binds, new: &Binds) {
    let keys: std::collections::BTreeSet<&String> =
        old.keys().chain(new.keys()).chain(base.keys()).collect();
    let mut set: Vec<(&str, InlineTable)> = Vec::new();
    let mut drop: Vec<&str> = Vec::new();
    for key in keys {
        let wanted = new.get(key);
        if old.get(key) == wanted {
            continue;
        }
        let below = base.get(key);
        match wanted {
            Some(bind) if Some(bind) == below => drop.push(key),
            Some(bind) => {
                let off = Bind {
                    disabled: true,
                    ..below.cloned().unwrap_or_default()
                };
                if below.is_some() && *bind == off {
                    set.push((key, disable_table()));
                } else {
                    set.push((key, bind_table(bind)));
                }
            }
            None if below.is_some() => set.push((key, disable_table())),
            None => drop.push(key),
        }
    }
    let held = |document: &DocumentMut| {
        document
            .get("niri")
            .and_then(|niri| niri.get("binds"))
            .is_some()
    };
    if held(document) {
        // Another spelling of a key being written would be a second entry.
        let spelled: Vec<String> = document
            .get("niri")
            .and_then(|niri| niri.get("binds"))
            .and_then(Item::as_table_like)
            .map(|table| table.iter().map(|(key, _)| key.to_owned()).collect())
            .unwrap_or_default();
        for known in spelled {
            let touched = set
                .iter()
                .map(|(key, _)| *key)
                .chain(drop.iter().copied())
                .any(|key| canonical_key(key) == canonical_key(&known));
            let kept = set.iter().any(|(key, _)| *key == known);
            if touched && !kept {
                remove(
                    document,
                    &[Key::new("niri"), Key::new("binds"), Key::new(&known)],
                );
            }
        }
    }
    for (key, table) in set {
        let path = [Key::new("niri"), Key::new("binds"), Key::new(key)];
        // A `[niri.binds."…"]` header cannot be replaced by a value in place.
        remove(document, &path);
        // The path is made of tables halfling accepted a moment ago.
        let _ = set_in(
            document.as_table_mut(),
            false,
            &path,
            Value::InlineTable(table),
        );
    }
}

fn disable_table() -> InlineTable {
    let mut table = InlineTable::new();
    table.insert("disabled", Value::from(true));
    table
}

fn bind_table(bind: &Bind) -> InlineTable {
    // The schema is made of what TOML can say.
    let mut values = toml::Table::try_from(bind).unwrap_or_default();
    let mut table = InlineTable::new();
    for key in ["action", "args", "title"] {
        if let Some(value) = values.remove(key) {
            table.insert(key, rule_value(&value));
        }
    }
    for (key, value) in &values {
        table.insert(key, rule_value(value));
    }
    table
}

/// The file that writing to `path` should replace: where its symlinks lead, so
/// that a linked config (kept with other dotfiles, say) stays a link.
fn resolve(path: &Path) -> PathBuf {
    let mut path = path.to_owned();
    // As the kernel does, give up on long or circular chains.
    for _ in 0..40 {
        let Ok(target) = fs::read_link(&path) else {
            break;
        };
        path = match path.parent() {
            Some(parent) => parent.join(target),
            None => target,
        };
    }
    path
}

fn write(file: &Path, old: &str, new: &str) -> Result<Change, EditError> {
    if old == new {
        return Ok(Change::Unchanged);
    }
    let target = resolve(file);
    replace(&target, new).map_err(|error| EditError::Io(target, error))?;
    Ok(Change::Written)
}

/// Writes a temporary file beside `target` and renames it over.
fn replace(target: &Path, text: &str) -> io::Result<()> {
    static COUNT: AtomicU32 = AtomicU32::new(0);

    let parent = target
        .parent()
        .ok_or_else(|| io::Error::other("there is no directory to write into"))?;
    fs::create_dir_all(parent)?;
    let temporary = parent.join(format!(
        ".config.toml.{}.{}.tmp",
        std::process::id(),
        COUNT.fetch_add(1, Ordering::Relaxed)
    ));
    let written = (|| {
        let mut file = fs::File::create_new(&temporary)?;
        if let Ok(metadata) = fs::metadata(target) {
            file.set_permissions(metadata.permissions())?;
            // Running as root, the file stays its owner's. Anyone else
            // cannot give it away and is already the owner.
            let _ = std::os::unix::fs::fchown(&file, Some(metadata.uid()), Some(metadata.gid()));
        }
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        fs::rename(&temporary, target)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};

    use super::*;
    use crate::{ColorScheme, Module};

    /// A user file and a system file in a fresh directory.
    struct Scratch {
        dir: PathBuf,
        paths: Paths,
    }

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("halfling-edit-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            let paths = Paths {
                system: dir.join("system.toml"),
                user: Some(dir.join("user/halfling/config.toml")),
                style: None,
                niri: None,
                state: None,
            };
            Self { dir, paths }
        }

        fn user(&self) -> &Path {
            self.paths.user.as_deref().unwrap()
        }

        fn write(&self, text: &str) {
            fs::create_dir_all(self.user().parent().unwrap()).unwrap();
            fs::write(self.user(), text).unwrap();
        }

        fn text(&self) -> String {
            fs::read_to_string(self.user()).unwrap()
        }

        fn loaded(&self) -> Loaded {
            let loaded = crate::load(&self.paths);
            assert!(loaded.errors.is_empty(), "{:?}", loaded.errors);
            loaded
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    const COMMENTED: &str = "\
# My settings.

[bar]
# Thicker than usual.
size = 40   # pixels
position = \"left\"

# What it looks like.
[appearance]
font = \"IBM Plex Sans\"
";

    fn named(name: &str) -> WindowRule {
        WindowRule {
            name: name.into(),
            matches: vec![crate::rules::Match {
                app_id: Some(crate::rules::TextMatch::new(
                    crate::rules::TextKind::Is,
                    name,
                )),
                ..Default::default()
            }],
            opacity: Some(0.9),
            ..WindowRule::default()
        }
    }

    fn rules(scratch: &Scratch) -> Vec<WindowRule> {
        scratch.loaded().config.niri.window_rules
    }

    fn names(scratch: &Scratch) -> Vec<String> {
        rules(scratch).into_iter().map(|rule| rule.name).collect()
    }

    fn change(scratch: &Scratch, change: RuleChange) {
        change_window_rules(&scratch.paths, &change).unwrap();
    }

    #[test]
    fn window_rules_are_added_moved_replaced_and_removed() {
        let scratch = Scratch::new("rules");
        scratch.write(COMMENTED);
        for name in ["a", "b", "c"] {
            change(&scratch, RuleChange::Add(named(name)));
        }
        assert!(scratch.text().starts_with(COMMENTED), "{}", scratch.text());
        assert_eq!(rules(&scratch), ["a", "b", "c"].map(named));
        let moved = RuleChange::Move {
            at: 2,
            old: named("c"),
            to: 0,
        };
        change(&scratch, moved);
        assert_eq!(names(&scratch), ["c", "a", "b"]);
        let mut new = named("a");
        new.opacity = None;
        new.open_floating = Some(true);
        let replaced = RuleChange::Replace {
            at: 1,
            old: named("a"),
            new: new.clone(),
        };
        change(&scratch, replaced);
        assert_eq!(rules(&scratch)[1], new);
        change(
            &scratch,
            RuleChange::Remove {
                at: 0,
                old: named("c"),
            },
        );
        change(
            &scratch,
            RuleChange::Insert {
                at: 0,
                rule: named("c"),
            },
        );
        assert_eq!(names(&scratch), ["c", "a", "b"]);
        for at in [2, 1, 0] {
            let old = rules(&scratch)[at].clone();
            change(&scratch, RuleChange::Remove { at, old });
        }
        assert_eq!(scratch.text(), COMMENTED);
    }

    #[test]
    fn hand_edits_and_comments_survive_a_rule_change() {
        let scratch = Scratch::new("rules-comments");
        scratch.write(concat!(
            "# top\n[[niri.window_rules]]\n# about a\nname = \"a\"  # mine\nopacity = 0.5\n\n",
            "[bar]\nsize = 40\n\n# about b\n[[niri.window_rules]]\nname = \"b\"\n",
            "[niri.window_rules.focus_ring]\nwidth = 2\n",
        ));
        let stale = rules(&scratch)[0].clone();
        // Edited by hand after the page read it.
        scratch.write(&scratch.text().replace("0.5", "0.6"));
        let removal = RuleChange::Remove { at: 0, old: stale };
        let refused = change_window_rules(&scratch.paths, &removal).unwrap_err();
        assert!(refused.to_string().contains("meanwhile"), "{refused}");
        change(&scratch, RuleChange::Add(named("c")));
        let text = scratch.text();
        for kept in ["# top", "# about a", "# mine", "# about b", "size = 40"] {
            assert!(text.contains(kept), "{kept}: {text}");
        }
        assert_eq!(names(&scratch), ["a", "b", "c"]);
        let all = rules(&scratch);
        assert_eq!(all[0].opacity, Some(0.6));
        assert_eq!(all[1].focus_ring.as_ref().unwrap().width, Some(2.0));
    }

    #[test]
    fn a_file_with_a_bad_value_is_not_rewritten() {
        let scratch = Scratch::new("rules-bad");
        let text = "[[niri.window_rules]]\nname = \"a\"\n[bar]\nsize = 2\n";
        scratch.write(text);
        assert!(change_window_rules(&scratch.paths, &RuleChange::Add(named("b"))).is_err());
        assert_eq!(scratch.text(), text);
    }

    #[test]
    fn the_system_files_rules_can_be_removed() {
        let scratch = Scratch::new("rules-system");
        fs::write(
            &scratch.paths.system,
            "[[niri.window_rules]]\nname = \"sys\"\n",
        )
        .unwrap();
        let old = rules(&scratch)[0].clone();
        change(&scratch, RuleChange::Remove { at: 0, old });
        assert!(rules(&scratch).is_empty(), "{}", scratch.text());
        change(&scratch, RuleChange::Add(named("a")));
        assert_eq!(names(&scratch), ["a"]);
    }

    #[test]
    fn hostile_rules_round_trip_through_the_file() {
        let scratch = Scratch::new("rules-hostile");
        let mut rule = named("a \"q\" \\ \n\r\t\u{1}\u{2028} é 🐟 '' \"\"\" [x]");
        rule.excludes = rule.matches.clone();
        rule.open_on_workspace = Some(rule.name.clone());
        change(&scratch, RuleChange::Add(rule.clone()));
        assert_eq!(rules(&scratch), [rule]);
    }

    #[test]
    fn a_new_key_leaves_everything_else_alone() {
        let scratch = Scratch::new("add");
        scratch.write(COMMENTED);
        assert_eq!(
            set(&scratch.paths, "appearance.color_scheme", "light").unwrap(),
            Change::Written
        );
        assert_eq!(
            scratch.text(),
            format!("{COMMENTED}color_scheme = \"light\"\n")
        );
        assert_eq!(
            scratch.loaded().config.appearance.color_scheme,
            ColorScheme::Light
        );
    }

    #[test]
    fn changing_a_value_keeps_its_comments_and_place() {
        let scratch = Scratch::new("change");
        scratch.write(COMMENTED);
        set(&scratch.paths, "bar.size", "48").unwrap();
        assert_eq!(scratch.text(), COMMENTED.replace("40", "48"));
        assert_eq!(
            set(&scratch.paths, "bar.size", "48").unwrap(),
            Change::Unchanged
        );
    }

    #[test]
    fn a_file_is_created_from_nothing() {
        let scratch = Scratch::new("create");
        set(&scratch.paths, "appearance.color_scheme", "light").unwrap();
        assert_eq!(scratch.text(), "[appearance]\ncolor_scheme = \"light\"\n");
        assert_eq!(
            unset(&scratch.paths, "bar.size").unwrap(),
            Change::Unchanged
        );
    }

    #[test]
    fn edits_at_the_same_moment_are_all_kept() {
        let scratch = Scratch::new("together");
        scratch.write(COMMENTED);
        std::thread::scope(|scope| {
            for n in 0..12 {
                let paths = &scratch.paths;
                scope.spawn(move || {
                    let rule = RuleChange::Add(named(&format!("rule {n}")));
                    change_window_rules(paths, &rule).unwrap();
                    set(paths, &format!("niri.binds.\"Mod+F{n}\".action"), "quit").unwrap();
                });
            }
        });
        assert_eq!(rules(&scratch).len(), 12);
        let binds = scratch.loaded().config.niri.binds;
        assert!((0..12).all(|n| binds.contains_key(&format!("Mod+F{n}"))));
    }

    #[test]
    fn values_are_read_as_toml_or_as_text() {
        let scratch = Scratch::new("values");
        for (key, value) in [
            ("osd.enabled", "false"),
            ("osd.timeout_ms", "3000"),
            ("bar.end", "[\"clock\"]"),
            ("bar.clock.format", "%H:%M"),
            ("appearance.font", "true"),
            ("launcher.terminal", "\"foot -e\""),
            ("niri.outputs.\"DP-1\".transform", "90"),
            ("niri.binds.\"Mod+Alt+Y\".action", "close-window"),
        ] {
            set(&scratch.paths, key, value).unwrap_or_else(|e| panic!("{key}: {e}"));
        }
        let config = scratch.loaded().config;
        assert!(!config.osd.enabled);
        assert_eq!(config.osd.timeout_ms, 3000);
        assert_eq!(config.bar.end, [Module::Clock]);
        assert_eq!(config.bar.clock.format, "%H:%M");
        assert_eq!(config.appearance.font, "true");
        assert_eq!(config.launcher.terminal, "foot -e");
        assert_eq!(config.niri.binds["Mod+Alt+Y"].action, "close-window");
    }

    #[test]
    fn tables_are_added_without_disturbing_the_others() {
        let scratch = Scratch::new("tables");
        scratch
            .write("[bar.clock]\nformat = \"%H\"\n\n# the popup\n[osd]\nenabled = true\n# end\n");
        set(&scratch.paths, "bar.size", "40").unwrap();
        set(&scratch.paths, "audio.step", "2").unwrap();
        let text = scratch.text();
        assert!(
            text.contains("# the popup\n[osd]\nenabled = true\n"),
            "{text}"
        );
        assert!(text.contains("# end\n"), "{text}");
        let config = scratch.loaded().config;
        assert_eq!((config.bar.size, config.audio.step), (40, 2));
        assert_eq!(config.bar.clock.format, "%H");
    }

    #[test]
    fn inline_tables_stay_inline() {
        let scratch = Scratch::new("inline");
        scratch.write("bar = { size = 40, clock = { format = \"%H\" } } # all of it\n");
        set(&scratch.paths, "bar.clock.format", "%M").unwrap();
        set(&scratch.paths, "bar.enabled", "false").unwrap();
        let text = scratch.text();
        assert!(text.starts_with("bar = {"), "{text}");
        assert!(text.ends_with("# all of it\n"), "{text}");
        assert_eq!(scratch.loaded().config.bar.clock.format, "%M");
        unset(&scratch.paths, "bar.clock.format").unwrap();
        assert_eq!(
            scratch.loaded().config.bar.clock,
            crate::Config::default().bar.clock
        );
    }

    #[test]
    fn invalid_values_and_keys_change_nothing() {
        let scratch = Scratch::new("refuse");
        scratch.write(COMMENTED);
        for (key, value) in [
            ("appearance.color_scheme", "mauve"),
            ("bar.size", "1000"),
            ("bar.size", "big"),
            ("launcher.terminal", "\"\""),
            // Not a key halfling knows.
            ("bar.siez", "40"),
            // Tables and values do not stand in for each other.
            ("bar", "1"),
            ("bar.size.deeper", "1"),
            ("niri.binds.Mod+Alt+Y.action", "quit"),
            ("", "1"),
        ] {
            assert!(set(&scratch.paths, key, value).is_err(), "{key} = {value}");
            assert_eq!(scratch.text(), COMMENTED, "{key} = {value}");
        }
        let error = set(&scratch.paths, "bar.size", "1000").unwrap_err();
        assert!(error.to_string().contains("out of range"), "{error}");
    }

    #[test]
    fn nothing_is_created_for_a_refused_value() {
        let scratch = Scratch::new("refuse-new");
        assert!(set(&scratch.paths, "bar.size", "1").is_err());
        assert!(!scratch.user().exists());
    }

    #[test]
    fn the_system_file_counts_toward_validity() {
        let scratch = Scratch::new("system");
        fs::write(&scratch.paths.system, "[bar]\nposition = { top = {} }\n").unwrap();
        assert!(set(&scratch.paths, "bar.position.left", "{}").is_err());
        set(&scratch.paths, "bar.position", "left").unwrap();
    }

    #[test]
    fn a_broken_file_is_left_for_its_owner() {
        let scratch = Scratch::new("broken");
        scratch.write("[bar\nsize = 3");
        let error = set(&scratch.paths, "bar.size", "40").unwrap_err();
        assert!(error.to_string().contains("syntax error"), "{error}");
        assert_eq!(scratch.text(), "[bar\nsize = 3");

        // A bad value elsewhere refuses the change, but can itself be fixed.
        scratch.write("[bar]\nsize = 4\n");
        assert!(set(&scratch.paths, "osd.enabled", "false").is_err());
        set(&scratch.paths, "bar.size", "40").unwrap();
        assert_eq!(scratch.text(), "[bar]\nsize = 40\n");
    }

    #[test]
    fn unsetting_takes_the_keys_own_comment_only() {
        let scratch = Scratch::new("unset");
        scratch.write(COMMENTED);
        unset(&scratch.paths, "bar.size").unwrap();
        assert_eq!(
            scratch.text(),
            COMMENTED.replace("# Thicker than usual.\nsize = 40   # pixels\n", "")
        );

        scratch.write("# Heading.\n\nosd = { enabled = false }\n# About audio.\n\n[audio]\n");
        unset(&scratch.paths, "osd").unwrap();
        assert!(
            scratch.text().contains("# Heading.\n"),
            "{}",
            scratch.text()
        );
        assert!(scratch.text().contains("# About audio.\n\n[audio]\n"));

        scratch.write("# Heading.\n\na = 1\n# Own.\nbar.size = 40\n");
        unset(&scratch.paths, "a").unwrap();
        assert_eq!(scratch.text(), "# Heading.\n\n# Own.\nbar.size = 40\n");
    }

    #[test]
    fn a_heading_goes_with_its_last_key_unless_something_is_written_there() {
        let scratch = Scratch::new("unset-heading");
        let start = "[appearance]\ncolor_scheme = \"dark\"\n";
        scratch.write(start);
        for (key, value) in [
            ("bar.size", "40"),
            ("bar.clock.format", "%H"),
            ("niri.layout.focus_ring.active_color", "#fff"),
        ] {
            set(&scratch.paths, key, value).unwrap();
            unset(&scratch.paths, key).unwrap();
            assert_eq!(scratch.text(), start, "{key}");
        }

        let commented = "[bar] # mine\nsize = 40\n\n# About audio.\n[audio]\nstep = 3\n";
        scratch.write(commented);
        unset(&scratch.paths, "bar.size").unwrap();
        unset(&scratch.paths, "audio.step").unwrap();
        assert_eq!(scratch.text(), "[bar] # mine\n\n# About audio.\n[audio]\n");
    }

    fn output(field: &str, value: Scalar) -> Edit {
        Edit::set(["niri", "outputs", "Virtual-1", field], value)
    }

    fn display_change() -> Vec<Edit> {
        vec![
            output("scale", Scalar::Float(1.5)),
            output("transform", Scalar::Text("90".into())),
            Edit::set(
                ["niri", "outputs", "Virtual-1", "position", "x"],
                Scalar::Int(10),
            ),
            Edit::set(
                ["niri", "outputs", "Virtual-1", "position", "y"],
                Scalar::Int(0),
            ),
        ]
    }

    #[test]
    fn several_keys_are_one_write() {
        let scratch = Scratch::new("many");
        scratch.write(COMMENTED);
        let prepared = prepare(&scratch.paths, &display_change()).unwrap();
        // Nothing is written until it is committed.
        assert_eq!(scratch.text(), COMMENTED);
        assert_eq!(prepared.commit().unwrap(), Change::Written);
        assert!(scratch.text().starts_with(COMMENTED), "{}", scratch.text());
        let config = scratch.loaded().config;
        let output = &config.niri.outputs["Virtual-1"];
        assert_eq!(output.scale, Some(1.5));
        assert_eq!(output.position.map(|at| (at.x, at.y)), Some((10, 0)));
        assert_eq!(config.bar.size, 40);
        let beside: Vec<_> = fs::read_dir(scratch.user().parent().unwrap())
            .unwrap()
            .collect();
        assert_eq!(beside.len(), 1, "no temporary file is left");
    }

    #[test]
    fn one_refused_key_refuses_the_whole_change() {
        let scratch = Scratch::new("many-refused");
        scratch.write(COMMENTED);
        for bad in [
            output("scale", Scalar::Float(0.0)),
            output("colour", Scalar::Int(1)),
            Edit::set(["bar"], Scalar::Int(1)),
        ] {
            let mut edits = display_change();
            edits.push(bad.clone());
            assert!(apply(&scratch.paths, &edits).is_err(), "{bad:?}");
            assert_eq!(scratch.text(), COMMENTED);
        }
        scratch.write("[bar\n");
        assert!(apply(&scratch.paths, &display_change()).is_err());
        assert_eq!(scratch.text(), "[bar\n");
    }

    #[test]
    fn restoring_gives_back_every_byte() {
        for (name, text) in [
            ("comments", COMMENTED.to_owned()),
            // Both of which a parse and print would lose.
            ("endings", "\u{feff}[bar]\r\nsize = 40\r\n".to_owned()),
            (
                "present",
                "[niri.outputs.Virtual-1]\nscale = 2 # mine\n".to_owned(),
            ),
            (
                "inline",
                "niri = { outputs = { Virtual-1 = { scale = 2 } } }\n".to_owned(),
            ),
            ("empty", String::new()),
        ] {
            let scratch = Scratch::new(&format!("restore-{name}"));
            scratch.write(&text);
            let prepared = prepare(&scratch.paths, &display_change())
                .unwrap_or_else(|error| panic!("{name}: {error}"));
            prepared.commit().unwrap();
            assert_ne!(scratch.text(), text, "{name}");
            assert_eq!(restore(prepared.saved()).unwrap(), Change::Written);
            assert_eq!(scratch.text(), text, "{name}");
            assert_eq!(restore(prepared.saved()).unwrap(), Change::Unchanged);
        }
    }

    #[test]
    fn restoring_removes_a_file_that_did_not_exist() {
        let scratch = Scratch::new("restore-none");
        let prepared = prepare(&scratch.paths, &display_change()).unwrap();
        prepared.commit().unwrap();
        assert!(scratch.user().exists());
        restore(prepared.saved()).unwrap();
        assert!(!scratch.user().exists());
    }

    #[test]
    fn restoring_leaves_the_system_value_in_charge() {
        let scratch = Scratch::new("restore-system");
        fs::write(
            &scratch.paths.system,
            "[niri.outputs.\"Virtual-1\"]\nscale = 2\n",
        )
        .unwrap();
        scratch.write("[bar]\nsize = 40\n");
        let prepared = prepare(&scratch.paths, &display_change()).unwrap();
        prepared.commit().unwrap();
        assert_eq!(
            scratch.loaded().config.niri.outputs["Virtual-1"].scale,
            Some(1.5)
        );
        restore(prepared.saved()).unwrap();
        assert_eq!(scratch.text(), "[bar]\nsize = 40\n");
        assert_eq!(
            scratch.loaded().config.niri.outputs["Virtual-1"].scale,
            Some(2.0)
        );
    }

    #[test]
    fn restoring_after_another_write_puts_back_only_the_keys() {
        let scratch = Scratch::new("restore-merge");
        scratch
            .write("[niri.outputs.DP-1]\noff = true\n[niri.outputs.Virtual-1]\nscale = 2 # mine\n");
        let mut edits = display_change();
        edits.push(Edit::set(
            ["niri", "outputs", "eDP-1", "scale"],
            Scalar::Float(1.25),
        ));
        let prepared = prepare(&scratch.paths, &edits).unwrap();
        prepared.commit().unwrap();
        set(&scratch.paths, "appearance.color_scheme", "light").unwrap();

        restore(prepared.saved()).unwrap();
        let text = scratch.text();
        assert!(text.contains("scale = 2 # mine\n"), "{text}");
        for gone in ["transform", "position", "eDP-1"] {
            assert!(!text.contains(gone), "{gone}: {text}");
        }
        let config = scratch.loaded().config;
        assert_eq!(config.appearance.color_scheme, ColorScheme::Light);
        assert!(config.niri.outputs["DP-1"].off);
    }

    #[test]
    fn restoring_leaves_a_key_that_was_edited_since() {
        let scratch = Scratch::new("restore-edited");
        scratch.write("[niri.outputs.Virtual-1]\nscale = 2\n");
        let prepared = prepare(&scratch.paths, &display_change()).unwrap();
        prepared.commit().unwrap();
        scratch.write(&scratch.text().replace("1.5", "1.75"));
        restore(prepared.saved()).unwrap();
        assert_eq!(scratch.text(), "[niri.outputs.Virtual-1]\nscale = 1.75\n");

        // Nor does a file that was deleted come back in part.
        fs::remove_file(scratch.user()).unwrap();
        restore(prepared.saved()).unwrap();
        assert!(!scratch.user().exists());
    }

    #[test]
    fn saved_state_survives_storing() {
        let scratch = Scratch::new("saved");
        scratch.write(COMMENTED);
        let prepared = prepare(&scratch.paths, &display_change()).unwrap();
        prepared.commit().unwrap();
        let stored = serde_json::to_string(prepared.saved()).unwrap();
        let saved: Saved = serde_json::from_str(&stored).unwrap();
        assert_eq!(&saved, prepared.saved());
        restore(&saved).unwrap();
        assert_eq!(scratch.text(), COMMENTED);
    }

    #[test]
    fn a_file_changed_after_preparing_is_not_overwritten() {
        let scratch = Scratch::new("raced");
        scratch.write(COMMENTED);
        let prepared = prepare(&scratch.paths, &display_change()).unwrap();
        scratch.write("[bar]\nsize = 41\n");
        assert!(prepared.commit().is_err());
        assert_eq!(scratch.text(), "[bar]\nsize = 41\n");
    }

    #[test]
    fn the_file_is_replaced_and_keeps_its_mode_and_link() {
        let scratch = Scratch::new("atomic");
        let real = scratch.dir.join("dotfiles/halfling.toml");
        fs::create_dir_all(real.parent().unwrap()).unwrap();
        fs::write(&real, "[bar]\nsize = 40\n").unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o600)).unwrap();
        fs::create_dir_all(scratch.user().parent().unwrap()).unwrap();
        symlink(&real, scratch.user()).unwrap();

        // A reader that opened the old file still sees all of it.
        let mut held = fs::File::open(&real).unwrap();
        set(&scratch.paths, "bar.size", "41").unwrap();
        let mut old = String::new();
        io::Read::read_to_string(&mut held, &mut old).unwrap();
        assert_eq!(old, "[bar]\nsize = 40\n");

        assert!(fs::symlink_metadata(scratch.user()).unwrap().is_symlink());
        assert_eq!(fs::read_to_string(&real).unwrap(), "[bar]\nsize = 41\n");
        assert_eq!(
            fs::metadata(&real).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let beside: Vec<_> = fs::read_dir(real.parent().unwrap()).unwrap().collect();
        assert_eq!(beside.len(), 1, "no temporary file is left");
    }

    #[test]
    fn a_wallpaper_folder_leaves_the_list_and_nothing_else() {
        let scratch = Scratch::new("folders");
        let paths = &scratch.paths;
        let folder = scratch.dir.join("walls");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("a.png"), "x").unwrap();
        let folder = folder.to_str().unwrap();
        let user = paths.user.as_deref().unwrap();
        fs::create_dir_all(user.parent().unwrap()).unwrap();
        fs::write(
            user,
            format!("# mine\n[wallpaper]\ndirectories = [\"default\", \"{folder}\"]\n"),
        )
        .unwrap();
        let listed = || crate::load(paths).config.wallpaper.directories;

        let gone = remove_wallpaper_folder(paths, "/not/listed").unwrap();
        assert!(matches!(gone, Change::Unchanged));
        remove_wallpaper_folder(paths, folder).unwrap();
        assert_eq!(listed(), ["default"]);
        // The standard folders can go too, and leave an empty list.
        remove_wallpaper_folder(paths, "default").unwrap();
        assert!(listed().is_empty());
        assert!(fs::read_to_string(user).unwrap().starts_with("# mine\n"));
        assert!(std::path::Path::new(folder).join("a.png").is_file());
    }
}

#[cfg(test)]
mod bind_tests {
    use super::*;
    use crate::shortcuts;

    fn scratch(name: &str) -> (PathBuf, Paths) {
        let dir = std::env::temp_dir().join(format!("halfling-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let paths = Paths {
            system: dir.join("system.toml"),
            user: Some(dir.join("config.toml")),
            style: None,
            niri: None,
            state: None,
        };
        (dir, paths)
    }

    fn commit(paths: &Paths, new: &Binds) {
        let old = crate::load(paths).config.niri.binds;
        prepare_binds(paths, &old, new).unwrap().commit().unwrap();
        let got = crate::load(paths);
        assert!(got.errors.is_empty(), "{:?}", got.errors);
        assert_eq!(working(&got.config.niri.binds), working(new));
    }

    #[test]
    fn shortcuts_are_written_as_what_differs() {
        let (dir, paths) = scratch("binds");
        let file = dir.join("config.toml");
        let mine = "# mine\n[niri.binds.\"Mod+Alt+Y\"]\n# why\naction = \"close-window\"\n\n\
                    [niri.binds]\n\"mod+e\" = { disabled = true }\n";
        fs::write(&file, mine).unwrap();
        fs::write(
            &paths.system,
            "[niri.binds]\n\"Mod+Alt+S\" = { action = \"quit\" }\n",
        )
        .unwrap();
        let base = without_user(&paths).config.niri.binds;
        let now = || crate::load(&paths).config.niri.binds;
        let named = |name: &str| {
            shortcuts::list(&now(), &base)
                .into_iter()
                .find(|s| s.name == name)
                .unwrap()
        };

        // A default moved: its old key is switched off, the new one written.
        commit(
            &paths,
            &shortcuts::with_key(&now(), &named("Terminal"), Some("Mod+T"), "Mod+Alt+T"),
        );
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.starts_with("# mine\n"), "{text}");
        assert!(text.contains("# why"), "{text}");
        assert!(text.contains("\"Mod+T\" = { disabled = true }"), "{text}");

        // And back: neither entry is left.
        commit(&paths, &shortcuts::reset(&now(), &base, &named("Terminal")));
        let text = fs::read_to_string(&file).unwrap();
        assert!(
            !text.contains("Mod+T\"") && !text.contains("Mod+Alt+T"),
            "{text}"
        );

        // A key spelled otherwise in the file is one entry, not two.
        commit(
            &paths,
            &shortcuts::with_key(&now(), &named("Files"), None, "Mod+E"),
        );
        let text = fs::read_to_string(&file).unwrap();
        assert!(!text.contains("mod+e"), "{text}");

        // Taking a key from the system file's bind.
        commit(
            &paths,
            &shortcuts::with_key(&now(), &named("Terminal"), None, "Mod+Alt+S"),
        );
        assert_eq!(now()["Mod+Alt+S"].args, now()["Mod+T"].args);

        // A command of one's own, off, on and away.
        let added = shortcuts::added(
            &now(),
            "Mod+Alt+M",
            shortcuts::command_bind("M \"q\"\n", "a b", false).unwrap(),
        );
        commit(&paths, &added);
        commit(&paths, &shortcuts::disabled(&now(), &named("M \"q\"\n")));
        assert!(now()["Mod+Alt+M"].disabled);
        commit(&paths, &shortcuts::enabled(&now(), &named("M \"q\"\n")));
        commit(&paths, &shortcuts::removed(&now(), &named("M \"q\"\n")));
        assert!(!now().contains_key("Mod+Alt+M"));

        // Made from a table that is no longer the file's.
        assert!(prepare_binds(&paths, &base, &Binds::new()).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn keys_that_are_not_halflings_are_refused_on_every_way_in() {
        let (dir, paths) = scratch("binds-refused");
        let file = dir.join("config.toml");
        for key in ["Ctrl+Shift+R", "shift+control+r", "F5", "Alt+Tab"] {
            let path = format!("niri.binds.\"{key}\"");
            let bind = "{ action = \"close-window\" }";
            for (path, value) in [
                (format!("{path}.action"), "close-window".to_owned()),
                (path.clone(), bind.to_owned()),
                ("niri.binds".into(), format!("{{ \"{key}\" = {bind} }}")),
                (
                    "niri".into(),
                    format!("{{ binds = {{ \"{key}\" = {bind} }} }}"),
                ),
            ] {
                let error = set(&paths, &path, &value).unwrap_err().to_string();
                assert!(error.contains("cannot be a shortcut"), "{path}: {error}");
            }
        }
        assert!(!file.exists());
        for key in ["Mod+Alt+Y", "Print", "XF86AudioPlay"] {
            set(&paths, &format!("niri.binds.\"{key}\".action"), "quit").unwrap();
        }
        // One written by hand is left alone, and in nobody's way.
        fs::write(&file, "[niri.binds]\nF5 = { action = \"quit\" }\n").unwrap();
        set(&paths, "bar.size", "40").unwrap();
        set(&paths, "niri.binds.F5.title", "Mine").unwrap();
        set(&paths, "niri.binds.F5.disabled", "true").unwrap();
        assert!(set(&paths, "niri.binds.F5.disabled", "false").is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_broken_file_is_not_written_over() {
        let (dir, paths) = scratch("binds-broken");
        let file = dir.join("config.toml");
        fs::write(&file, "nonsense [").unwrap();
        let binds = crate::load(&paths).config.niri.binds;
        assert!(prepare_binds(&paths, &binds, &Binds::new()).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "nonsense [");
        fs::remove_dir_all(&dir).unwrap();
    }
}
