//! Small pictures kept on disk, so that a folder is decoded once. A file's name
//! says what it was made from, so that a changed picture gets another.

use std::fs::{self, File};
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::time::{Duration, SystemTime};

/// The most the cache takes.
pub const MOST_BYTES: u64 = 128 << 20;
pub const MOST_FILES: usize = 6000;
/// A small picture's age is renewed when it is used and older than this.
const FRESH: Duration = Duration::from_secs(24 * 60 * 60);

const EXTENSION: &str = ".jpg";

/// The file name for the picture at `path` with this size and time of change.
pub fn name(path: &Path, size: u64, modified: (i64, i64)) -> String {
    // FNV-1a, which unlike the standard hasher stays the same between builds.
    let mut hash: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    let parts = [
        path.as_os_str().as_bytes(),
        &[0],
        &size.to_le_bytes(),
        &modified.0.to_le_bytes(),
        &modified.1.to_le_bytes(),
    ];
    for &byte in parts.iter().flat_map(|part| part.iter()) {
        hash ^= u128::from(byte);
        hash = hash.wrapping_mul(0x0000_0000_0100_0000_0000_0000_0000_013b);
    }
    format!("{hash:032x}{EXTENSION}")
}

fn ours(name: &str) -> bool {
    let stem = name.strip_suffix(EXTENSION).or_else(|| {
        // Left by a write that was interrupted.
        name.strip_suffix(".part")
    });
    stem.is_some_and(|stem| stem.len() == 32 && stem.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Writes `data` as `name` in `dir`, in one step.
pub fn store(dir: &Path, name: &str, data: &[u8]) -> io::Result<()> {
    let part = dir.join(name.replace(EXTENSION, ".part"));
    fs::write(&part, data)?;
    fs::rename(part, dir.join(name))
}

/// Notes that a small picture was used, which keeps it longer.
pub fn used(file: &Path) {
    let now = SystemTime::now();
    let old = fs::metadata(file)
        .and_then(|found| found.modified())
        .is_ok_and(|then| now.duration_since(then).is_ok_and(|age| age > FRESH));
    if old && let Ok(file) = File::options().write(true).open(file) {
        let _ = file.set_modified(now);
    }
}

/// Removes the longest unused until the cache is inside both limits. Files that
/// are not the cache's are left alone and not counted.
pub fn clean(dir: &Path, most_bytes: u64, most_files: usize) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<_> = entries
        .flatten()
        .filter(|entry| entry.file_name().to_str().is_some_and(ours))
        .filter_map(|entry| {
            // Not what a link leads to.
            let found = entry.metadata().ok()?;
            let changed = found.modified().ok()?;
            Some((changed, found.len(), entry.path()))
        })
        .collect();
    files.sort();
    let mut bytes: u64 = files.iter().map(|file| file.1).sum();
    let mut count = files.len();
    for (_, size, path) in files {
        if bytes <= most_bytes && count <= most_files {
            break;
        }
        if fs::remove_file(&path).is_ok() {
            bytes -= size;
            count -= 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn the_name_says_what_it_was_made_from() {
        let a = name(Path::new("/a.png"), 10, (1, 2));
        assert_eq!(a, name(Path::new("/a.png"), 10, (1, 2)));
        for other in [
            name(Path::new("/b.png"), 10, (1, 2)),
            name(Path::new("/a.png"), 11, (1, 2)),
            name(Path::new("/a.png"), 10, (2, 2)),
            name(Path::new("/a.png"), 10, (1, 3)),
        ] {
            assert_ne!(a, other);
        }
        assert!(ours(&a) && !ours("notes.jpg") && !ours(".."));
    }

    #[test]
    fn the_oldest_go_when_it_is_full() {
        let dir: PathBuf =
            std::env::temp_dir().join(format!("halfling-cache-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let names: Vec<_> = (0..5).map(|at| name(Path::new("/p"), at, (0, 0))).collect();
        for (at, name) in names.iter().enumerate() {
            store(&dir, name, &[0; 100]).unwrap();
            let file = File::options().write(true).open(dir.join(name)).unwrap();
            let then = SystemTime::UNIX_EPOCH + Duration::from_secs(1000 + at as u64);
            file.set_modified(then).unwrap();
        }
        fs::write(dir.join("foreign"), [0; 1000]).unwrap();
        // Used, so no longer the oldest.
        used(&dir.join(&names[0]));
        clean(&dir, 300, 10);
        let there: Vec<_> = names.iter().map(|name| dir.join(name).exists()).collect();
        assert_eq!(there, [true, false, false, true, true]);
        clean(&dir, 1000, 1);
        assert!(dir.join(&names[0]).exists() && !dir.join(&names[4]).exists());
        assert!(dir.join("foreign").exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
