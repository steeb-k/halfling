//! Watching files that may not exist yet, may be replaced by rename, and may be
//! reached through symlinks that are swapped (as NixOS does with `/etc/static`).

use std::collections::{BTreeSet, VecDeque};
use std::ffi::OsString;
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use notify::event::{AccessKind, AccessMode};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};

/// Editors write in several steps; wait for this much quiet.
const QUIET: Duration = Duration::from_millis(100);
/// But never longer than this.
const PATIENCE: Duration = Duration::from_secs(1);

type Events = Receiver<notify::Result<notify::Event>>;

/// Calls `on_change` from a new thread, once when watching has started and then
/// whenever the contents of any of `files` change (including appearing or
/// disappearing). Stops when `on_change` returns false.
pub fn spawn(
    files: Vec<PathBuf>,
    on_change: impl FnMut() -> bool + Send + 'static,
) -> notify::Result<()> {
    let (send, events) = mpsc::channel();
    let watcher = notify::recommended_watcher(send)?;
    thread::Builder::new()
        .name("files".into())
        .spawn(move || run(&files, watcher, &events, on_change))?;
    Ok(())
}

/// How deep below a root directories are watched.
const DEPTH: usize = 5;

/// Calls `on_change` from a new thread, once when watching has started and then
/// whenever something in or below the directories `roots` may have changed,
/// appeared or gone. Stops when `on_change` returns false. If nothing can be
/// watched, `on_change` is still called once.
pub fn spawn_tree(
    roots: Vec<PathBuf>,
    mut on_change: impl FnMut() -> bool + Send + 'static,
) -> io::Result<()> {
    let (send, events) = mpsc::channel();
    let watcher = notify::recommended_watcher(send);
    thread::Builder::new()
        .name("directories".into())
        .spawn(move || match watcher {
            Ok(watcher) => run_tree(&roots, watcher, &events, on_change),
            Err(error) => {
                log::error!("changes to {roots:?} will not be seen: {error}");
                on_change();
            }
        })?;
    Ok(())
}

/// `directory` and those below it, as far as they exist. Each once, whatever
/// links lead to it.
fn tree(
    directory: &Path,
    depth: usize,
    visited: &mut BTreeSet<(u64, u64)>,
    into: &mut BTreeSet<PathBuf>,
) {
    let (Ok(entries), Ok(metadata)) = (std::fs::read_dir(directory), std::fs::metadata(directory))
    else {
        return;
    };
    if visited.len() >= 1000 || !visited.insert((metadata.dev(), metadata.ino())) {
        return;
    }
    into.insert(directory.to_owned());
    if depth > 0 {
        for entry in entries.filter_map(Result::ok) {
            if entry.path().is_dir() {
                tree(&entry.path(), depth - 1, visited, into);
            }
        }
    }
}

fn run_tree(
    roots: &[PathBuf],
    mut watcher: RecommendedWatcher,
    events: &Events,
    mut on_change: impl FnMut() -> bool,
) {
    let mut watched: BTreeSet<PathBuf> = BTreeSet::new();
    loop {
        // The links and missing parts on the way to each root.
        let entries: BTreeSet<PathBuf> = roots.iter().flat_map(|root| chain(root)).collect();
        let mut inside = BTreeSet::new();
        for root in roots {
            tree(root, DEPTH, &mut BTreeSet::new(), &mut inside);
        }
        // Watch afresh: a directory may have been replaced under the same name.
        for dir in &watched {
            let _ = watcher.unwatch(dir);
        }
        watched = entries
            .iter()
            .filter_map(|entry| entry.parent().map(PathBuf::from))
            .chain(inside.iter().cloned())
            .collect();
        for dir in &watched {
            if let Err(error) = watcher.watch(dir, RecursiveMode::NonRecursive) {
                log::warn!("cannot watch {}: {error}", dir.display());
            }
        }
        // Read only after watching, so that no change slips between.
        if !on_change() {
            return;
        }
        let relevant = |path: &Path| {
            entries.contains(path)
                || inside.contains(path)
                || path.parent().is_some_and(|dir| inside.contains(dir))
        };
        if !wait(events, relevant) {
            return;
        }
    }
}

/// Waits for a change to a path that is `relevant`, and then for quiet. False
/// if there will be no more.
fn wait(events: &Events, relevant: impl Fn(&Path) -> bool) -> bool {
    let relevant = |event: notify::Result<notify::Event>| match event {
        // Reading a file is an event too.
        Ok(event) => {
            let read_only = matches!(event.kind, EventKind::Access(kind)
                if kind != AccessKind::Close(AccessMode::Write));
            event.need_rescan() || (!read_only && event.paths.iter().any(|path| relevant(path)))
        }
        Err(error) => {
            log::warn!("watching files: {error}");
            true
        }
    };
    loop {
        let Ok(event) = events.recv() else {
            return false;
        };
        if relevant(event) {
            break;
        }
    }
    let deadline = Instant::now() + PATIENCE;
    let mut quiet_at = Instant::now() + QUIET;
    loop {
        let wait = quiet_at
            .min(deadline)
            .saturating_duration_since(Instant::now());
        match events.recv_timeout(wait) {
            Ok(event) => {
                if relevant(event) {
                    quiet_at = Instant::now() + QUIET;
                }
                if Instant::now() >= deadline {
                    return true;
                }
            }
            Err(RecvTimeoutError::Timeout) => return true,
            Err(RecvTimeoutError::Disconnected) => return false,
        }
    }
}

fn run(
    files: &[PathBuf],
    mut watcher: RecommendedWatcher,
    events: &Events,
    mut on_change: impl FnMut() -> bool,
) {
    let mut dirs: BTreeSet<PathBuf> = BTreeSet::new();
    let mut last = None;
    loop {
        // What could change what the files say.
        let entries: BTreeSet<PathBuf> = files.iter().flat_map(|file| chain(file)).collect();
        // Watch afresh: a directory may have been replaced under the same name.
        for dir in &dirs {
            let _ = watcher.unwatch(dir);
        }
        dirs = entries
            .iter()
            .filter_map(|entry| entry.parent().map(PathBuf::from))
            .collect();
        for dir in &dirs {
            if let Err(error) = watcher.watch(dir, RecursiveMode::NonRecursive) {
                log::warn!("cannot watch {}: {error}", dir.display());
            }
        }

        // Read only after watching, so that no change slips between.
        let contents: Vec<_> = files.iter().map(|file| std::fs::read(file).ok()).collect();
        if last.as_ref() != Some(&contents) {
            last = Some(contents);
            if !on_change() {
                return;
            }
        }

        if !wait(events, |path| entries.contains(path) || dirs.contains(path)) {
            return;
        }
    }
}

/// The paths whose change can change what reading `path` returns: every symlink
/// on the way, and either the file reached or the first part that is missing.
fn chain(path: &Path) -> Vec<PathBuf> {
    let parts = |path: &Path| -> Vec<OsString> {
        path.components()
            .filter(|part| !matches!(part, Component::RootDir | Component::CurDir))
            .map(|part| part.as_os_str().to_owned())
            .collect()
    };
    let mut entries = Vec::new();
    let mut pending: VecDeque<OsString> = parts(path).into();
    let mut current = PathBuf::from("/");
    let mut links = 0;
    while let Some(part) = pending.pop_front() {
        if part == ".." {
            current.pop();
            continue;
        }
        let next = current.join(part);
        match std::fs::symlink_metadata(&next) {
            Ok(metadata) if metadata.is_symlink() => {
                entries.push(next.clone());
                links += 1;
                // As the kernel does, give up on long or circular chains.
                let Ok(target) = std::fs::read_link(&next) else {
                    return entries;
                };
                if links > 40 {
                    return entries;
                }
                if target.is_absolute() {
                    current = PathBuf::from("/");
                }
                for part in parts(&target).into_iter().rev() {
                    pending.push_front(part);
                }
            }
            Ok(_) => current = next,
            Err(_) => {
                entries.push(next);
                return entries;
            }
        }
    }
    entries.push(current);
    entries
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;

    use super::*;

    /// A fresh directory with no symlinks in its path.
    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("halfling-watch-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    #[test]
    fn chain_stops_at_the_first_missing_part() {
        let dir = scratch("missing");
        assert_eq!(chain(&dir.join("a/b.toml")), [dir.join("a")]);
    }

    #[test]
    fn chain_lists_every_symlink() {
        let dir = scratch("links");
        fs::create_dir_all(dir.join("store/etc")).unwrap();
        fs::write(dir.join("store/etc/c"), "x").unwrap();
        symlink("store", dir.join("static")).unwrap();
        symlink(dir.join("static/etc/c"), dir.join("c")).unwrap();
        assert_eq!(
            chain(&dir.join("c")),
            [dir.join("c"), dir.join("static"), dir.join("store/etc/c")]
        );
    }

    fn start(file: PathBuf) -> Receiver<Option<String>> {
        let (send, seen) = mpsc::channel();
        let read = file.clone();
        spawn(vec![file], move || {
            send.send(fs::read_to_string(&read).ok()).is_ok()
        })
        .unwrap();
        seen
    }

    fn next(seen: &Receiver<Option<String>>) -> Option<String> {
        seen.recv_timeout(Duration::from_secs(5)).expect("a change")
    }

    #[test]
    fn follows_a_file_through_creation_replacement_and_removal() {
        let dir = scratch("life");
        let file = dir.join("sub/config.toml");
        let seen = start(file.clone());
        assert_eq!(next(&seen), None);

        fs::create_dir(dir.join("sub")).unwrap();
        fs::write(&file, "one").unwrap();
        assert_eq!(next(&seen).as_deref(), Some("one"));

        fs::write(dir.join("sub/new"), "two").unwrap();
        fs::rename(dir.join("sub/new"), &file).unwrap();
        assert_eq!(next(&seen).as_deref(), Some("two"));

        fs::remove_dir_all(dir.join("sub")).unwrap();
        assert_eq!(next(&seen), None);

        fs::create_dir(dir.join("sub")).unwrap();
        fs::write(&file, "three").unwrap();
        assert_eq!(next(&seen).as_deref(), Some("three"));
    }

    #[test]
    fn follows_the_directories_below_roots() {
        let dir = scratch("tree");
        let root = dir.join("share/applications");
        let (send, seen) = mpsc::channel();
        spawn_tree(vec![root.clone()], move || send.send(()).is_ok()).unwrap();
        let next = || {
            seen.recv_timeout(Duration::from_secs(5)).expect("a change");
        };
        next();
        // Not there yet, then there, then something in a directory below it.
        fs::create_dir_all(&root).unwrap();
        next();
        fs::create_dir(root.join("sub")).unwrap();
        next();
        fs::write(root.join("sub/a.desktop"), "x").unwrap();
        next();
        fs::remove_file(root.join("sub/a.desktop")).unwrap();
        next();
        // A link back up is no new place.
        symlink(".", root.join("loop")).unwrap();
        next();
        let mut inside = BTreeSet::new();
        tree(&root, DEPTH, &mut BTreeSet::new(), &mut inside);
        assert_eq!(inside, BTreeSet::from([root.clone(), root.join("sub")]));
        // Something beside the way there is nothing to it.
        while seen.recv_timeout(Duration::from_millis(500)).is_ok() {}
        fs::write(dir.join("unrelated"), "x").unwrap();
        assert!(seen.recv_timeout(Duration::from_millis(500)).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn notices_a_swapped_directory_symlink() {
        let dir = scratch("swap");
        for (name, text) in [("v1", "one"), ("v2", "two")] {
            fs::create_dir(dir.join(name)).unwrap();
            fs::write(dir.join(name).join("c"), text).unwrap();
        }
        symlink("v1", dir.join("static")).unwrap();
        symlink("static/c", dir.join("c")).unwrap();
        let seen = start(dir.join("c"));
        assert_eq!(next(&seen).as_deref(), Some("one"));

        symlink("v2", dir.join("static.tmp")).unwrap();
        fs::rename(dir.join("static.tmp"), dir.join("static")).unwrap();
        assert_eq!(next(&seen).as_deref(), Some("two"));
    }
}
