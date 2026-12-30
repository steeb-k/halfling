//! Looking through the folders for pictures, within bounds.

use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use super::xml;

/// The most of each that a search goes through.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Folders below a given one.
    pub depth: usize,
    /// Directory entries looked at, over all folders.
    pub entries: usize,
    pub pictures: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            depth: 4,
            entries: 20_000,
            pictures: 5_000,
        }
    }
}

/// Larger XML lists are not read.
const LIST_BYTES: u64 = 1 << 20;
/// Where GNOME's packages say which backgrounds there are.
const LISTS: &str = "gnome-background-properties";

/// Where to look.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Places {
    pub folders: Vec<PathBuf>,
    /// Directories of XML lists.
    pub lists: Vec<PathBuf>,
}

impl Places {
    /// From `wallpaper.directories`. `standard` stands in it for the XDG
    /// Pictures directory's `Wallpapers` and the `backgrounds` of the data
    /// directories; `expand` turns a configured path into a real one.
    pub fn new(
        configured: &[String],
        standard: &str,
        pictures: Option<&Path>,
        data: &[PathBuf],
        expand: impl Fn(&str) -> Option<PathBuf>,
    ) -> Self {
        let mut places = Self::default();
        for folder in configured {
            if folder == standard {
                places
                    .folders
                    .extend(pictures.map(|dir| dir.join("Wallpapers")));
                for base in data.iter().filter(|base| base.is_absolute()) {
                    places.folders.push(base.join("backgrounds"));
                    places.lists.push(base.join(LISTS));
                }
            } else if let Some(folder) = expand(folder) {
                places.folders.push(folder);
            }
        }
        let mut seen = HashSet::new();
        places.folders.retain(|folder| seen.insert(folder.clone()));
        places.lists.retain(|folder| seen.insert(folder.clone()));
        places
    }
}

/// A picture the browser offers, or a light and dark pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub name: String,
    pub path: PathBuf,
    pub dark: Option<PathBuf>,
    /// The folder it is in, which the browser filters by.
    pub folder: PathBuf,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Scan {
    pub pictures: Vec<Found>,
    /// A limit ended the search early.
    pub cut_short: bool,
}

fn is_picture(path: &Path, extensions: &[&str]) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| extensions.iter().any(|known| known.eq_ignore_ascii_case(e)))
}

/// The pictures of the lists, then those of the folders, each file once.
pub fn scan(places: &Places, extensions: &[&str], limits: Limits) -> Scan {
    let mut search = Search {
        extensions,
        limits,
        entries: 0,
        folders: HashSet::new(),
        files: HashSet::new(),
        found: Scan::default(),
    };
    for dir in &places.lists {
        search.list(dir);
    }
    for folder in &places.folders {
        search.folder(folder, 0);
    }
    search.found
}

struct Search<'a> {
    extensions: &'a [&'a str],
    limits: Limits,
    entries: usize,
    /// Device and inode of the folders gone through, so that links that lead
    /// back go nowhere.
    folders: HashSet<(u64, u64)>,
    /// Device and inode of the pictures offered, so that one reached by two
    /// paths is offered once.
    files: HashSet<(u64, u64)>,
    found: Scan,
}

impl Search<'_> {
    /// Counts one directory entry. False when no more are to be looked at.
    fn spend(&mut self) -> bool {
        self.entries += 1;
        let more =
            self.entries <= self.limits.entries && self.found.pictures.len() < self.limits.pictures;
        self.found.cut_short |= !more;
        more
    }

    fn first_time(&mut self, file: &Path) -> bool {
        fs::metadata(file).is_ok_and(|found| self.files.insert((found.dev(), found.ino())))
    }

    fn list(&mut self, dir: &Path) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        let mut files = Vec::new();
        for entry in entries.flatten() {
            if !self.spend() {
                break;
            }
            let path = entry.path();
            if path.extension().is_some_and(|e| e == "xml") {
                files.push(path);
            }
        }
        files.sort();
        for file in files {
            let small =
                fs::metadata(&file).is_ok_and(|found| found.is_file() && found.len() <= LIST_BYTES);
            let Some(text) = small.then(|| fs::read_to_string(&file).ok()).flatten() else {
                continue;
            };
            for listed in xml::parse(&text) {
                let there = |path: &Path| is_picture(path, self.extensions) && path.is_file();
                if !there(&listed.file) || self.found.pictures.len() >= self.limits.pictures {
                    continue;
                }
                let dark = listed.dark.filter(|dark| there(dark));
                if !self.first_time(&listed.file) {
                    continue;
                }
                if let Some(dark) = &dark {
                    self.first_time(dark);
                }
                let folder = listed.file.parent().unwrap_or(Path::new("/")).to_owned();
                let name = if listed.name.is_empty() {
                    file_name(&listed.file)
                } else {
                    listed.name
                };
                self.found.pictures.push(Found {
                    name,
                    path: listed.file,
                    dark,
                    folder,
                });
            }
        }
    }

    fn folder(&mut self, dir: &Path, depth: usize) {
        let Ok(found) = fs::metadata(dir) else {
            return;
        };
        if !found.is_dir() || !self.folders.insert((found.dev(), found.ino())) {
            return;
        }
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        let mut pictures = Vec::new();
        let mut folders = Vec::new();
        for entry in entries.flatten() {
            if !self.spend() {
                break;
            }
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let path = entry.path();
            // Links are followed; a FIFO or a socket is neither.
            let Ok(found) = fs::metadata(&path) else {
                continue;
            };
            if found.is_dir() {
                folders.push(path);
            } else if found.is_file() && is_picture(&path, self.extensions) {
                pictures.push(path);
            }
        }
        pictures.sort_by_cached_key(|path| file_name(path).to_lowercase());
        for path in pictures {
            if self.found.pictures.len() >= self.limits.pictures {
                self.found.cut_short = true;
                return;
            }
            if !self.first_time(&path) {
                continue;
            }
            self.found.pictures.push(Found {
                name: file_name(&path),
                folder: dir.to_owned(),
                path,
                dark: None,
            });
        }
        if depth < self.limits.depth {
            folders.sort();
            for folder in folders {
                self.folder(&folder, depth + 1);
            }
        }
    }
}

fn file_name(path: &Path) -> String {
    path.file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

/// The pictures of one folder, by name.
pub fn folder_pictures(dir: &Path, extensions: &[&str]) -> Vec<PathBuf> {
    let limits = Limits {
        depth: 0,
        ..Limits::default()
    };
    let places = Places {
        folders: vec![dir.to_owned()],
        lists: Vec::new(),
    };
    scan(&places, extensions, limits)
        .pictures
        .into_iter()
        .map(|found| found.path)
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Next,
    Previous,
    /// Any other one; the number picks which.
    Random(u32),
}

/// The picture to go to from `current`, around the ends. From one that is not
/// among them, the first or the last.
pub fn step<'a>(
    pictures: &'a [PathBuf],
    current: Option<&Path>,
    step: Step,
) -> Option<&'a PathBuf> {
    let count = pictures.len();
    if count == 0 {
        return None;
    }
    let at = current.and_then(|current| pictures.iter().position(|p| p == current));
    let to = match (step, at) {
        (Step::Next, Some(at)) => (at + 1) % count,
        (Step::Next, None) => 0,
        (Step::Previous, Some(at)) => (at + count - 1) % count,
        (Step::Previous, None) => count - 1,
        (Step::Random(number), Some(at)) if count > 1 => {
            (at + 1 + number as usize % (count - 1)) % count
        }
        (Step::Random(number), _) => number as usize % count,
    };
    pictures.get(to)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    const EXTENSIONS: [&str; 2] = ["png", "jpg"];

    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("halfling-scan-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn file(&self, name: &str) -> PathBuf {
            let path = self.0.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, name).unwrap();
            path
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn places(folder: &Path) -> Places {
        Places {
            folders: vec![folder.to_owned()],
            lists: Vec::new(),
        }
    }

    fn names(scan: &Scan) -> Vec<&str> {
        scan.pictures.iter().map(|p| p.name.as_str()).collect()
    }

    /// Not with `mkfifo`: a child process holds on to the pipes of tests beside
    /// this one until it has started, and those wait for their end.
    fn fifo(path: &Path) {
        let kind = rustix::fs::FileType::Fifo;
        rustix::fs::mknodat(rustix::fs::CWD, path, kind, 0o600.into(), 0).unwrap();
    }

    #[test]
    fn folders_are_searched_to_a_depth_and_links_do_not_loop() {
        let dir = Temp::new("loop");
        dir.file("b.PNG");
        dir.file("A.jpg");
        dir.file("notes.txt");
        dir.file(".hidden.png");
        dir.file("1/2/deep.png");
        dir.file("1/2/3/4/5/too-deep.png");
        symlink(&dir.0, dir.0.join("1/back")).unwrap();
        symlink(dir.0.join("self"), dir.0.join("self")).unwrap();
        symlink("/nonexistent", dir.0.join("broken.png")).unwrap();
        // The same picture by another name.
        symlink(dir.0.join("A.jpg"), dir.0.join("z.png")).unwrap();
        fifo(&dir.0.join("fifo.png"));
        let found = scan(&places(&dir.0), &EXTENSIONS, Limits::default());
        assert_eq!(names(&found), ["A", "b", "deep"]);
        assert_eq!(found.pictures[2].folder, dir.0.join("1/2"));
        assert!(!found.cut_short);
    }

    #[test]
    fn a_huge_tree_is_cut_short() {
        let dir = Temp::new("huge");
        for n in 0..50 {
            dir.file(&format!("{n:02}.png"));
        }
        let limits = Limits {
            pictures: 10,
            ..Limits::default()
        };
        let found = scan(&places(&dir.0), &EXTENSIONS, limits);
        assert_eq!((found.pictures.len(), found.cut_short), (10, true));
        let limits = Limits {
            entries: 5,
            ..Limits::default()
        };
        let found = scan(&places(&dir.0), &EXTENSIONS, limits);
        assert_eq!((found.pictures.len(), found.cut_short), (5, true));
        assert_eq!(folder_pictures(&dir.0, &EXTENSIONS).len(), 50);
    }

    #[test]
    fn a_listed_pair_is_one_entry() {
        let dir = Temp::new("lists");
        let day = dir.file("data/backgrounds/x/day.png");
        let night = dir.file("data/backgrounds/x/night.png");
        dir.file("data/backgrounds/x/other.png");
        dir.file("pictures/Wallpapers/mine.png");
        let list = format!(
            "<wallpapers><wallpaper><name>Day</name><filename>{}</filename>\
             <filename-dark>{}</filename-dark></wallpaper>\
             <wallpaper><name>Not there</name><filename>/nonexistent.png</filename></wallpaper>\
             </wallpapers>",
            day.display(),
            night.display()
        );
        let xml = dir.file("data/gnome-background-properties/a.xml");
        fs::write(xml, list).unwrap();
        fifo(&dir.0.join("data/gnome-background-properties/fifo.xml"));
        let places = Places::new(
            &["default".into(), "~/nowhere".into()],
            "default",
            Some(&dir.0.join("pictures")),
            &[dir.0.join("data"), dir.0.join("data"), "relative".into()],
            |path| Some(dir.0.join(path.trim_start_matches("~/"))),
        );
        assert_eq!(places.folders.len(), 3);
        assert_eq!(places.lists.len(), 1);
        let found = scan(&places, &EXTENSIONS, Limits::default());
        assert_eq!(names(&found), ["Day", "mine", "other"]);
        assert_eq!(found.pictures[0].dark, Some(night));
    }

    #[test]
    fn stepping_goes_around() {
        let list: Vec<PathBuf> = ["a", "b", "c"].map(PathBuf::from).into();
        let go = |from: Option<&str>, how| {
            step(&list, from.map(Path::new), how).map(|p| p.to_str().unwrap().to_owned())
        };
        assert_eq!(go(Some("c"), Step::Next).as_deref(), Some("a"));
        assert_eq!(go(Some("a"), Step::Previous).as_deref(), Some("c"));
        assert_eq!(go(None, Step::Next).as_deref(), Some("a"));
        assert_eq!(go(Some("x"), Step::Previous).as_deref(), Some("c"));
        for number in 0..20 {
            assert_ne!(go(Some("b"), Step::Random(number)).as_deref(), Some("b"));
        }
        assert_eq!(step(&[], None, Step::Next), None);
        let one: Vec<PathBuf> = vec!["a".into()];
        assert_eq!(
            step(&one, Some(Path::new("a")), Step::Random(7)),
            Some(&one[0])
        );
    }
}
