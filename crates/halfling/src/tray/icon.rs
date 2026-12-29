//! Turning what an item says about its icon into something to draw.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use gtk::gdk_pixbuf::{Colorspace, Pixbuf};
use gtk::gio;
use gtk::gio::prelude::*;
use gtk::glib;

/// One image as sent over D-Bus: ARGB, most significant byte first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Pixmap {
    pub width: i32,
    pub height: i32,
    pub bytes: Vec<u8>,
}

impl Pixmap {
    fn size(&self) -> Option<usize> {
        let (width, height) = (
            usize::try_from(self.width).ok()?,
            usize::try_from(self.height).ok()?,
        );
        let size = width.checked_mul(height)?.checked_mul(4)?;
        (size > 0 && size <= self.bytes.len()).then_some(size)
    }

    /// The bytes as RGBA.
    fn rgba(&self) -> Option<Vec<u8>> {
        let mut bytes = self.bytes[..self.size()?].to_vec();
        for pixel in bytes.as_chunks_mut::<4>().0 {
            pixel.rotate_left(1);
        }
        Some(bytes)
    }
}

/// The widest usable one.
fn best(pixmaps: &[Pixmap]) -> Option<&Pixmap> {
    pixmaps
        .iter()
        .filter(|pixmap| pixmap.size().is_some())
        .reduce(|best, next| if next.width > best.width { next } else { best })
}

fn pixbuf(pixmaps: &[Pixmap]) -> Option<Pixbuf> {
    let pixmap = best(pixmaps)?;
    let bytes = glib::Bytes::from_owned(pixmap.rgba()?);
    Some(Pixbuf::from_bytes(
        &bytes,
        Colorspace::Rgb,
        true,
        8,
        pixmap.width,
        pixmap.height,
        pixmap.width.checked_mul(4)?,
    ))
}

/// How many files and directories are looked at below an item's icon
/// directory. Applications bring a few icons; whole themes are GTK's to search,
/// and looking through one here would hold up the main loop.
const LOOKED_AT: usize = 5000;

/// The files under an item's own icon directory, which is not necessarily laid
/// out as a theme: any file there with the right name will do.
pub(super) struct Index {
    root: PathBuf,
    files: HashMap<String, PathBuf>,
    directories: Vec<(PathBuf, Option<SystemTime>)>,
}

fn modified(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).ok()?.modified().ok()
}

impl Index {
    pub fn new(root: &Path) -> Self {
        let mut index = Self {
            root: root.to_owned(),
            files: HashMap::new(),
            directories: Vec::new(),
        };
        index.scan();
        index
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn scan(&mut self) {
        self.files.clear();
        self.directories.clear();
        // By identity, so that a link back up is followed only once.
        let mut visited = HashSet::new();
        // The nearest first, so that a tree too large to search still gives
        // what is at the top of it.
        let mut waiting = VecDeque::from([self.root.clone()]);
        let mut left = LOOKED_AT;
        while let Some(directory) = waiting.pop_front() {
            let Ok(metadata) = fs::metadata(&directory) else {
                continue;
            };
            if !visited.insert((metadata.dev(), metadata.ino())) {
                continue;
            }
            self.directories
                .push((directory.clone(), metadata.modified().ok()));
            let Ok(entries) = fs::read_dir(&directory) else {
                continue;
            };
            for entry in entries.flatten() {
                if left == 0 {
                    log::debug!("{} holds too much to search", self.root.display());
                    return;
                }
                left -= 1;
                let path = entry.path();
                let is_directory = entry
                    .file_type()
                    .is_ok_and(|kind| kind.is_dir() || (kind.is_symlink() && path.is_dir()));
                if is_directory {
                    waiting.push_back(path);
                } else if let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) {
                    self.files.entry(stem.to_owned()).or_insert(path);
                }
            }
        }
    }

    /// Looks again if the directories have changed since.
    pub fn find(&mut self, name: &str) -> Option<PathBuf> {
        if let Some(path) = self.files.get(name).filter(|path| path.exists()) {
            return Some(path.clone());
        }
        let changed = if self.directories.is_empty() {
            self.root.exists()
        } else {
            self.directories
                .iter()
                .any(|(directory, then)| modified(directory) != *then)
        };
        if changed {
            self.scan();
        }
        self.files.get(name).cloned()
    }
}

/// The icon for a name, or else for the images; `None` if the item gives
/// neither.
pub(super) fn icon(
    name: Option<&str>,
    theme: Option<&mut Index>,
    pixmaps: &[Pixmap],
) -> Option<gio::Icon> {
    let Some(name) = name.filter(|name| !name.is_empty()) else {
        return pixbuf(pixmaps).map(Cast::upcast);
    };
    let file = |path: &Path| gio::FileIcon::new(&gio::File::for_path(path)).upcast();
    let path = Path::new(name);
    if path.is_absolute() && path.exists() {
        return Some(file(path));
    }
    Some(match theme.and_then(|theme| theme.find(name)) {
        Some(found) => file(&found),
        None => gio::ThemedIcon::new(name).upcast(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixmap(width: i32, bytes: usize) -> Pixmap {
        Pixmap {
            width,
            height: width,
            bytes: vec![0; bytes],
        }
    }

    #[test]
    fn the_widest_whole_image_is_used() {
        let images = [
            pixmap(16, 1024),
            pixmap(32, 4096),
            // Short of its own size, and nonsense.
            pixmap(64, 100),
            pixmap(-1, 4),
            pixmap(i32::MAX, 4),
            pixmap(0, 0),
        ];
        assert_eq!(best(&images).map(|p| p.width), Some(32));
        assert_eq!(best(&images[2..]), None);
    }

    #[test]
    fn alpha_moves_to_the_end() {
        let image = Pixmap {
            width: 1,
            height: 1,
            bytes: vec![1, 2, 3, 4, 9],
        };
        assert_eq!(image.rgba(), Some(vec![2, 3, 4, 1]));
    }

    #[test]
    fn files_are_found_anywhere_below_and_looked_for_again() {
        let root = std::env::temp_dir().join(format!("halfling-icons-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("a/b")).unwrap();
        fs::write(root.join("a/b/mail.png"), "").unwrap();
        std::os::unix::fs::symlink(&root, root.join("a/loop")).unwrap();
        let mut index = Index::new(&root);
        assert_eq!(index.find("mail"), Some(root.join("a/b/mail.png")));
        assert_eq!(index.find("chat"), None);
        fs::write(root.join("chat.svg"), "").unwrap();
        // In case the clock is too coarse to show the change.
        index.directories[0].1 = None;
        assert_eq!(index.find("chat"), Some(root.join("chat.svg")));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_large_tree_is_searched_only_so_far() {
        let root = std::env::temp_dir().join(format!("halfling-many-icons-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let deep = root.join("deep");
        fs::create_dir_all(&deep).unwrap();
        fs::write(root.join("near.png"), "").unwrap();
        for n in 0..LOOKED_AT + 10 {
            fs::write(deep.join(format!("{n}.png")), "").unwrap();
        }
        let mut index = Index::new(&root);
        assert_eq!(index.files.len(), LOOKED_AT - 1);
        assert_eq!(index.find("near"), Some(root.join("near.png")));
        fs::remove_dir_all(&root).unwrap();
    }
}
