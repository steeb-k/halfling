//! Reading the application directories.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use super::{App, Environment, entry, launch::find_program, search::fold};

/// Larger than any real desktop file, translations and all.
const LARGEST: u64 = 512 * 1024;
/// How deep below `applications` entries are looked for.
const DEPTH: usize = 5;
/// The most files looked at.
const MOST: usize = 10_000;

/// Every application to show, by name. An entry in an earlier directory stands
/// for all those of the same id after it, also when it says not to show it.
pub fn scan(environment: &Environment) -> Vec<App> {
    let mut seen = HashSet::new();
    let mut apps = Vec::new();
    let installed = |program: &str| find_program(program, &environment.path, None).is_some();
    for directory in &environment.directories {
        let mut files = Vec::new();
        collect(directory, "", DEPTH, &mut files);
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
/// `applications` with `-` for `/`.
fn collect(directory: &Path, prefix: &str, depth: usize, files: &mut Vec<(String, PathBuf)>) {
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
            if depth > 0 && files.len() < MOST {
                collect(&path, &format!("{prefix}{name}-"), depth - 1, files);
            }
        } else if name.ends_with(".desktop") {
            files.push((format!("{prefix}{name}"), path));
        }
    }
}

/// Only a regular file of a sensible size: not a pipe or a device, which could
/// be read for ever.
fn read(file: &Path) -> Option<String> {
    let metadata = fs::metadata(file).ok()?;
    if !metadata.is_file() || metadata.len() > LARGEST {
        return None;
    }
    fs::read_to_string(file).ok()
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
        write(
            &apps.join("huge.desktop"),
            &entry("Huge", &"#".repeat(LARGEST as usize)),
        );
        let environment = Environment {
            directories: vec![apps],
            ..Environment::default()
        };
        let found = scan(&environment);
        assert!(found.iter().all(|app| app.name == "Linked"));
        assert!(found.iter().any(|app| app.id == "a.desktop"));
        fs::remove_dir_all(dir).unwrap();
    }
}
