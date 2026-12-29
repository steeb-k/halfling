//! The files of a capture. Everything here may block.

use std::fs::{self, DirBuilder, File};
use std::io::{self, Read as _, Seek as _, SeekFrom};
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Local};
use halfling_config::Capture;
use halfling_config::capture::Dirs;
use halfling_config::strftime::format_time;

use super::machine::Target;

/// Larger than any screen's picture.
const MOST_BYTES: u64 = 100 * 1024 * 1024;
/// The longest side of the thumbnail in the notification.
const THUMBNAIL: i32 = 128;

/// What a capture depends on to choose its file.
pub struct Places<'a> {
    pub capture: &'a Capture,
    pub dirs: &'a Dirs,
    /// The user's own `screenshot-path`, if `user.kdl` sets one; `None` inside
    /// for `null`, which saves nothing.
    pub users: Option<Option<String>>,
    /// Where pictures that are not to be kept pass through.
    pub runtime: Option<PathBuf>,
    /// Files asked for and not written yet.
    pub taken: Vec<&'a str>,
}

impl Places<'_> {
    /// Where niri is to put the next picture. The directory is there and can
    /// be written, or the reason it cannot is returned.
    pub fn target(&self, save: bool, ticket: u64, now: &DateTime<Local>) -> Result<Target, String> {
        let path = match &self.users {
            Some(None) => return self.passing(ticket),
            _ if !save => return self.passing(ticket),
            Some(Some(pattern)) => self.users_path(pattern, now)?,
            None => self
                .capture
                .directory(self.dirs)
                .ok_or("there is no home directory to save to")?
                .join(self.capture.file_name(now)),
        };
        let dir = path.parent().unwrap_or(Path::new("/"));
        fs::create_dir_all(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
        writable(dir).map_err(|error| format!("cannot write to {}: {error}", dir.display()))?;
        let path = match self.users {
            // Written over if it is there, as niri does with it.
            Some(_) => path,
            None => unused(&path, &self.taken),
        };
        Ok(Target {
            path: text(path)?,
            temporary: false,
        })
    }

    /// What niri would make of the user's pattern. It is not left to niri, for
    /// then nothing would tell this picture from anyone else's.
    fn users_path(&self, pattern: &str, now: &DateTime<Local>) -> Result<PathBuf, String> {
        format_time(now, pattern)
            .and_then(|path| self.dirs.expand(&path))
            .ok_or_else(|| format!("the screenshot-path in user.kdl cannot be used: {pattern}"))
    }

    /// A file that is only read and removed.
    fn passing(&self, ticket: u64) -> Result<Target, String> {
        let dir = passing_dir(self.runtime.as_deref()).ok_or("XDG_RUNTIME_DIR is not set")?;
        match DirBuilder::new().mode(0o700).create(&dir) {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => {
                return Err(format!("{}: {error}", dir.display()));
            }
            _ => {}
        }
        writable(&dir).map_err(|error| format!("cannot write to {}: {error}", dir.display()))?;
        let path = dir.join(format!("{}-{ticket}.png", std::process::id()));
        let _ = fs::remove_file(&path);
        Ok(Target {
            path: text(path)?,
            temporary: true,
        })
    }
}

fn passing_dir(runtime: Option<&Path>) -> Option<PathBuf> {
    Some(runtime?.join("halfling-capture"))
}

/// Removes what a shell that ended in the middle of a capture left.
pub fn clear_passing(runtime: Option<&Path>) {
    if let Some(dir) = passing_dir(runtime) {
        let _ = fs::remove_dir_all(dir);
    }
}

/// Removes a picture that came after it was given up on, if it was not to be
/// kept.
pub fn remove_late(runtime: Option<&Path>, path: &Path) {
    if passing_dir(runtime).is_some_and(|dir| path.parent() == Some(&dir)) {
        let _ = fs::remove_file(path);
    }
}

fn text(path: PathBuf) -> Result<String, String> {
    path.into_os_string()
        .into_string()
        .map_err(|path| format!("{} is not UTF-8", Path::new(&path).display()))
}

/// Removes what a write that failed left at `path`: a file that does not end
/// as a PNG does. A whole picture is left alone. Says whether there was one.
pub fn remove_partial(path: &Path) -> bool {
    // The last chunk of every PNG, with its length and checksum.
    const END: &[u8] = b"\0\0\0\0IEND\xae\x42\x60\x82";
    if !fs::symlink_metadata(path).is_ok_and(|m| m.is_file()) {
        return false;
    }
    let whole = File::open(path).and_then(|mut file| {
        file.seek(SeekFrom::End(-(END.len() as i64)))?;
        let mut end = [0; END.len()];
        file.read_exact(&mut end)?;
        Ok(end == END)
    });
    let partial = !whole.unwrap_or(false);
    if partial {
        let _ = fs::remove_file(path);
    }
    partial
}

/// Whether a file can be made in `dir`.
pub fn writable(dir: &Path) -> io::Result<()> {
    let probe = dir.join(format!(".halfling-probe-{}", std::process::id()));
    let _ = fs::remove_file(&probe);
    File::create_new(&probe)?;
    fs::remove_file(probe)
}

/// niri writes over what is there, so a name that is taken gets a number.
fn unused(wanted: &Path, taken: &[&str]) -> PathBuf {
    let stem = wanted.file_stem().unwrap_or_default().to_string_lossy();
    let mut path = wanted.to_owned();
    let mut n = 1;
    // Not `exists`, which follows links.
    while fs::symlink_metadata(&path).is_ok() || taken.iter().any(|t| Path::new(t) == path) {
        n += 1;
        path = wanted.with_file_name(format!("{stem} ({n}).png"));
    }
    path
}

/// A picture as read back.
#[derive(Clone)]
pub struct Picture {
    pub png: Vec<u8>,
    pub thumbnail: Option<Thumbnail>,
}

/// Width, height and RGBA.
pub type Thumbnail = (u32, u32, Vec<u8>);

// What is on the screen stays out of anything that might be logged.
impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Picture({} bytes)", self.png.len())
    }
}

/// Reads the file niri wrote, and removes it if it was only passing through.
pub fn read(path: &Path, temporary: bool) -> Result<Picture, String> {
    let result = read_png(path).map_err(|error| format!("{}: {error}", path.display()));
    if temporary {
        let _ = fs::remove_file(path);
    }
    let png = result?;
    let thumbnail = thumbnail(&png);
    Ok(Picture { png, thumbnail })
}

fn read_png(path: &Path) -> io::Result<Vec<u8>> {
    let file = File::open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() == 0 {
        return Err(io::Error::other("there is no picture in it"));
    }
    if metadata.len() > MOST_BYTES {
        return Err(io::Error::other("it is too large"));
    }
    let mut png = Vec::new();
    file.take(MOST_BYTES).read_to_end(&mut png)?;
    Ok(png)
}

pub fn thumbnail(png: &[u8]) -> Option<Thumbnail> {
    use gtk::gdk::gdk_pixbuf::Pixbuf;
    use gtk::{gio, glib};

    let stream = gio::MemoryInputStream::from_bytes(&glib::Bytes::from(png));
    let pixbuf =
        Pixbuf::from_stream_at_scale(&stream, THUMBNAIL, THUMBNAIL, true, gio::Cancellable::NONE)
            .ok()?;
    let pixbuf = pixbuf.add_alpha(false, 0, 0, 0).ok()?;
    let (width, height) = (pixbuf.width() as usize, pixbuf.height() as usize);
    let stride = pixbuf.rowstride() as usize;
    let bytes = pixbuf.read_pixel_bytes();
    let mut rgba = Vec::with_capacity(width * height * 4);
    for row in 0..height {
        rgba.extend_from_slice(bytes.get(row * stride..row * stride + width * 4)?);
    }
    Some((width as u32, height as u32, rgba))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("halfling-files-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn places<'a>(capture: &'a Capture, dirs: &'a Dirs, root: &Path) -> Places<'a> {
        Places {
            capture,
            dirs,
            users: None,
            runtime: Some(root.to_owned()),
            taken: Vec::new(),
        }
    }

    #[test]
    fn a_missing_directory_is_made_and_no_file_is_written_over() {
        let root = scratch("target");
        let capture = Capture {
            directory: text(root.join("a/b")).unwrap(),
            filename: "shot".into(),
            ..Capture::default()
        };
        let dirs = Dirs::default();
        let places = places(&capture, &dirs, &root);
        let now = Local::now();
        let first = places.target(true, 1, &now).unwrap().path;
        assert_eq!(first, text(root.join("a/b/shot.png")).unwrap());
        assert_eq!(fs::read_dir(root.join("a/b")).unwrap().count(), 0);
        fs::write(&first, "x").unwrap();
        let second = places.target(true, 2, &now).unwrap().path;
        assert!(second.ends_with("shot (2).png"), "{second}");
        // Nor one that niri has yet to write.
        let asked = Places {
            taken: vec![&second],
            ..self::places(&capture, &dirs, &root)
        };
        let third = asked.target(true, 2, &now).unwrap().path;
        assert!(third.ends_with("shot (3).png"), "{third}");

        let passing = places.target(false, 3, &now).unwrap();
        assert!(passing.temporary);
        assert!(passing.path.starts_with(root.to_str().unwrap()));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn what_cannot_be_written_is_said_and_a_users_path_is_followed() {
        let root = scratch("locked");
        fs::write(root.join("file"), "").unwrap();
        let mut capture = Capture {
            directory: text(root.join("file/x")).unwrap(),
            ..Capture::default()
        };
        let dirs = Dirs::default();
        let now = Local::now();
        assert!(
            places(&capture, &dirs, &root)
                .target(true, 1, &now)
                .is_err()
        );

        let shut = root.join("shut");
        fs::create_dir(&shut).unwrap();
        fs::set_permissions(&shut, fs::Permissions::from_mode(0o500)).unwrap();
        capture.directory = text(shut.clone()).unwrap();
        // Root, as in some builds, writes anywhere.
        if File::create(shut.join("t")).is_err() {
            let refused = places(&capture, &dirs, &root).target(true, 1, &now);
            assert!(refused.unwrap_err().contains("cannot write"));
        }
        fs::set_permissions(&shut, fs::Permissions::from_mode(0o700)).unwrap();

        let users = |pattern: Option<&str>| Places {
            users: Some(pattern.map(str::to_owned)),
            ..places(&capture, &dirs, &root)
        };
        let mine = text(root.join("mine")).unwrap();
        let target = users(Some(&format!("{mine}/a%%.png")))
            .target(true, 1, &now)
            .unwrap();
        assert_eq!(target.path, format!("{mine}/a%.png"));
        assert!(!target.temporary && Path::new(&mine).is_dir());
        // Written over, as by niri.
        fs::write(&target.path, "x").unwrap();
        let again = users(Some(&format!("{mine}/a%%.png"))).target(true, 2, &now);
        assert_eq!(again.unwrap(), target);
        assert!(users(Some("relative.png")).target(true, 1, &now).is_err());
        assert!(users(Some("/a/%Q.png")).target(true, 1, &now).is_err());
        // `null` keeps nothing, whatever was asked for.
        assert!(users(None).target(true, 1, &now).unwrap().temporary);
        assert!(
            users(Some("/a.png"))
                .target(false, 1, &now)
                .unwrap()
                .temporary
        );
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn only_a_part_of_a_picture_is_removed() {
        let root = scratch("partial");
        let path = root.join("a.png");
        for part in [&b""[..], b"half a pict"] {
            fs::write(&path, part).unwrap();
            assert!(remove_partial(&path) && !path.exists());
        }
        fs::write(&path, b"....\0\0\0\0IEND\xae\x42\x60\x82").unwrap();
        assert!(!remove_partial(&path) && path.exists());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn only_a_picture_that_is_there_is_read() {
        let root = scratch("read");
        let path = root.join("a.png");
        assert!(read(&path, false).is_err());
        fs::write(&path, "").unwrap();
        assert!(read(&path, false).is_err());
        fs::write(&path, "not really").unwrap();
        let picture = read(&path, true).unwrap();
        assert_eq!(picture.png, b"not really");
        assert!(picture.thumbnail.is_none() && !path.exists());
        fs::remove_dir_all(&root).unwrap();
    }
}
