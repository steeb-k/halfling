//! Reading the application directories.

use std::collections::HashSet;
use std::fs;
use std::io::Read as _;
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use super::{App, Environment, entry, launch::find_program, search::fold};

/// Larger than any real desktop file, translations and all.
const LARGEST: u64 = 512 * 1024;
/// How deep below `applications` entries are looked for.
const DEPTH: usize = 5;
/// The most files looked at.
const MOST: usize = 10_000;
/// The most directories looked in below one of the `applications`.
const MOST_DIRECTORIES: usize = 1000;
/// `O_NONBLOCK`: opening a pipe does not wait for its other end.
const NO_WAITING: i32 = 0o4000;

/// Every application to show, by name. An entry in an earlier directory stands
/// for all those of the same id after it, also when it says not to show it.
pub fn scan(environment: &Environment) -> Vec<App> {
    let mut seen = HashSet::new();
    let mut apps = Vec::new();
    let installed = |program: &str| find_program(program, &environment.path, None).is_some();
    for directory in &environment.directories {
        let mut files = Vec::new();
        collect(directory, "", DEPTH, &mut HashSet::new(), &mut files);
        for (id, file) in files {
            if seen.len() >= MOST || !seen.insert(id.clone()) {
                continue;
            }
            let Some(text) = read(&file) else { continue };
            apps.extend(entry::parse(
                &id,
                &file,
                &text,
                environment.locale.as_deref(),
                &installed,
            ));
        }
    }
    apps.sort_by_cached_key(|app| (fold(&app.name), app.id.clone()));
    apps
}

/// The desktop files below `directory`, with their ids: the path below
/// `applications` with `-` for `/`. Each directory counts once, whatever links
/// lead to it, so that links back up do not list everything again and again.
fn collect(
    directory: &Path,
    prefix: &str,
    depth: usize,
    visited: &mut HashSet<(u64, u64)>,
    files: &mut Vec<(String, PathBuf)>,
) {
    let Ok(metadata) = fs::metadata(directory) else {
        return;
    };
    if visited.len() >= MOST_DIRECTORIES
        || files.len() >= MOST
        || !visited.insert((metadata.dev(), metadata.ino()))
    {
        return;
    }
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    let mut entries: Vec<_> = entries.filter_map(Result::ok).collect();
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let path = entry.path();
        if path.is_dir() {
            if depth > 0 {
                collect(
                    &path,
                    &format!("{prefix}{name}-"),
                    depth - 1,
                    visited,
                    files,
                );
            }
        } else if name.ends_with(".desktop") {
            files.push((format!("{prefix}{name}"), path));
        }
    }
}

/// Only a regular file of a sensible size: not a pipe or a device, which could
/// be read for ever. A translation in another encoding does not cost the entry.
fn read(file: &Path) -> Option<String> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(NO_WAITING)
        .open(file)
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    // Not what the metadata says, which need not be true of the contents.
    let mut bytes = Vec::new();
    file.take(LARGEST + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= LARGEST).then(|| String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;
    use crate::apps::fixtures::{program, scratch, write};

    fn entry(name: &str, more: &str) -> String {
        format!("[Desktop Entry]\nType=Application\nName={name}\nExec=x\n{more}")
    }

    #[test]
    fn earlier_directories_win_by_id() {
        let dir = scratch("override");
        let (user, system) = (dir.join("user"), dir.join("system"));
        write(&user.join("a.desktop"), &entry("Mine", ""));
        write(&system.join("a.desktop"), &entry("Theirs", ""));
        write(&user.join("b.desktop"), &entry("Gone", "Hidden=true"));
        write(&system.join("b.desktop"), &entry("B", ""));
        write(&user.join("c.desktop"), "nonsense");
        write(&system.join("c.desktop"), &entry("C", ""));
        write(&system.join("kde/d.desktop"), &entry("Deep", ""));
        write(&system.join("e.txt"), &entry("Not an entry", ""));
        let environment = Environment {
            directories: vec![user, dir.join("missing"), system],
            ..Environment::default()
        };
        let apps = scan(&environment);
        let found: Vec<_> = apps
            .iter()
            .map(|app| (app.id.as_str(), app.name.as_str()))
            .collect();
        assert_eq!(found, [("kde-d.desktop", "Deep"), ("a.desktop", "Mine")]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn try_exec_looks_in_the_path() {
        let dir = scratch("tryexec");
        program(&dir.join("bin/here"));
        write(&dir.join("apps/a.desktop"), &entry("A", "TryExec=here"));
        write(&dir.join("apps/b.desktop"), &entry("B", "TryExec=not-here"));
        let environment = Environment {
            directories: vec![dir.join("apps")],
            path: vec![dir.join("bin")],
            locale: None,
        };
        let apps = scan(&environment);
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].name, "A");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn links_are_followed_and_odd_files_skipped() {
        let dir = scratch("odd");
        let apps = dir.join("apps");
        write(&dir.join("store/a.desktop"), &entry("Linked", ""));
        fs::create_dir_all(&apps).unwrap();
        symlink(dir.join("store/a.desktop"), apps.join("a.desktop")).unwrap();
        symlink("/dev/zero", apps.join("zero.desktop")).unwrap();
        symlink("nowhere", apps.join("broken.desktop")).unwrap();
        symlink(".", apps.join("loop")).unwrap();
        // A few links back up are thousands of directories deeper down.
        for n in 0..30 {
            symlink("..", dir.join("store").join(format!("up{n}"))).unwrap();
        }
        symlink("../store", apps.join("store")).unwrap();
        write(&apps.join("nul.desktop"), "\0\0\u{1}garbage\0");
        write(
            &apps.join("huge.desktop"),
            &entry("Huge", &"#".repeat(LARGEST as usize)),
        );
        let environment = Environment {
            directories: vec![apps],
            ..Environment::default()
        };
        let found = scan(&environment);
        let ids: Vec<_> = found.iter().map(|app| app.id.as_str()).collect();
        // Once at each place it is, not at each way there.
        assert_eq!(ids, ["a.desktop", "store-a.desktop"]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn other_encodings_and_line_ends_are_read() {
        let dir = scratch("encodings");
        fs::create_dir_all(&dir).unwrap();
        let mut latin = entry("Editor", "Name[fr]=").into_bytes();
        latin.extend(b"\xc9diteur\n");
        fs::write(dir.join("latin.desktop"), latin).unwrap();
        write(
            &dir.join("dos.desktop"),
            &entry("Dos", "").replace('\n', "\r\n"),
        );
        let environment = Environment {
            directories: vec![dir.clone()],
            ..Environment::default()
        };
        let found = scan(&environment);
        let names: Vec<_> = found.iter().map(|app| app.name.as_str()).collect();
        assert_eq!(names, ["Dos", "Editor"]);
        assert_eq!(found[0].exec.as_deref(), Some("x"));
        fs::remove_dir_all(dir).unwrap();
    }
}
