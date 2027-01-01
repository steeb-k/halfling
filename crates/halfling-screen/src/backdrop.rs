//! The picture behind the lock screen and the login screen.
//!
//! Neither of them reads anybody's picture file. The shell, which has drawn
//! the wallpaper already, leaves a small blurred copy of it in a format with
//! nothing to get wrong: `HWB1`, the width and the height as two bytes each,
//! then three bytes a pixel. Reading it takes no decoder, which matters for the
//! login screen, where the file is another user's.

use std::cell::Cell;
use std::ffi::OsStr;
use std::fs::{self, OpenOptions, Permissions};
use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk::prelude::*;
use halfling_config::Accent;

use crate::picture::Canvas;

const MAGIC: &[u8; 4] = b"HWB1";
const HEADER: usize = 8;
/// The longest side written.
const SIDE: u32 = 320;
/// The longest side read.
const MOST_SIDE: u32 = 512;
/// The radius of the blur, in pixels of the small copy.
const RADIUS: usize = 5;
/// How long one wallpaper takes to become another, in milliseconds.
const FADE: u32 = 300;

/// Where the login screen looks, with a directory for each user.
pub const LOGIN_DIRECTORY: &str = "/var/cache/halfling-wallpaper";
/// Overrides [`LOGIN_DIRECTORY`].
pub const LOGIN_DIRECTORY_ENV: &str = "HALFLING_LOGIN_WALLPAPER_DIR";
/// And the file with that user's accent color.
pub const LOGIN_ACCENT: &str = "accent";
/// The lock screen's file for an output without one of its own.
pub const LOCK_FILE: &str = "default.halfwall";

/// Where the login screen's copy for `user` goes. `None` for a name that
/// could lead elsewhere as a path.
pub fn login_directory(user: &str) -> Option<PathBuf> {
    if user.is_empty() || user == "." || user == ".." || user.contains(['/', '\0']) {
        return None;
    }
    let base = std::env::var_os(LOGIN_DIRECTORY_ENV)
        .map_or_else(|| PathBuf::from(LOGIN_DIRECTORY), PathBuf::from);
    Some(base.join(user))
}

/// Where the shell leaves the lock screen's copies:
/// `$XDG_CACHE_HOME/halfling/backdrop`.
pub fn lock_directory(xdg_cache_home: Option<&OsStr>, home: Option<&OsStr>) -> Option<PathBuf> {
    let absolute = |value: Option<&OsStr>| value.map(PathBuf::from).filter(|p| p.is_absolute());
    let cache =
        absolute(xdg_cache_home).or_else(|| absolute(home).map(|home| home.join(".cache")))?;
    Some(cache.join("halfling/backdrop"))
}

/// The lock screen's file for an output, if the connector's name can be one.
pub fn lock_file(connector: &str) -> Option<String> {
    let plain = !connector.is_empty()
        && connector.len() <= 64
        && connector
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    plain.then(|| format!("output-{connector}.halfwall"))
}

/// By how much a screen of this size is made smaller before it is blurred.
pub(crate) fn shrink(width: u32, height: u32) -> u32 {
    width.max(height).max(1).div_ceil(SIDE).max(1)
}

/// One box blur along rows and columns for each radius. Three of them look much
/// like a Gaussian one.
pub(crate) fn blur(small: &mut Canvas, radii: &[usize]) {
    for &radius in radii {
        blur_across(small, radius);
        blur_down(small, radius);
    }
}

/// A small, blurred copy.
pub fn soften(canvas: &Canvas) -> Canvas {
    let factor = shrink(canvas.width, canvas.height);
    let (width, height) = (
        (canvas.width / factor).max(1),
        (canvas.height / factor).max(1),
    );
    // Each pixel the mean of a square of the screen's.
    let mut data = Vec::with_capacity((width * height * 3) as usize);
    for y in 0..height {
        for x in 0..width {
            let mut sum = [0u32; 3];
            let mut count = 0;
            for row in y * factor..((y + 1) * factor).min(canvas.height) {
                let from = (row * canvas.width + x * factor) as usize * 3;
                let across = factor.min(canvas.width - x * factor) as usize;
                for pixel in canvas.data[from..from + across * 3].as_chunks::<3>().0 {
                    for (sum, &part) in sum.iter_mut().zip(pixel) {
                        *sum += u32::from(part);
                    }
                    count += 1;
                }
            }
            data.extend(sum.map(|sum| (sum / count.max(1)) as u8));
        }
    }
    let mut small = Canvas {
        width,
        height,
        data,
    };
    blur(&mut small, &[RADIUS; 3]);
    small
}

/// A running mean along the rows, the edges repeated.
fn blur_across(canvas: &mut Canvas, radius: usize) {
    let row = canvas.width as usize * 3;
    let span = 2 * radius as u32 + 1;
    let mut line = vec![0u8; row];
    for out in canvas.data.chunks_mut(row) {
        line.copy_from_slice(out);
        for channel in 0..3 {
            let last = row - 3 + channel;
            let value = |at: usize| u32::from(line[(at * 3 + channel).min(last)]);
            let mut sum = radius as u32 * value(0) + (0..=radius).map(value).sum::<u32>();
            for at in 0..canvas.width as usize {
                out[at * 3 + channel] = (sum / span) as u8;
                sum += value(at + radius + 1);
                sum -= value(at.saturating_sub(radius));
            }
        }
    }
}

/// The same down the columns, a row at a time, which memory likes better.
fn blur_down(canvas: &mut Canvas, radius: usize) {
    let row = canvas.width as usize * 3;
    let last = canvas.height as usize - 1;
    let span = 2 * radius as u32 + 1;
    let from = canvas.data.clone();
    let line = |y: usize| &from[y.min(last) * row..][..row];
    let mut sums: Vec<u32> = line(0)
        .iter()
        .map(|&v| radius as u32 * u32::from(v))
        .collect();
    for y in 0..=radius {
        for (sum, &v) in sums.iter_mut().zip(line(y)) {
            *sum += u32::from(v);
        }
    }
    for (y, out) in canvas.data.chunks_mut(row).enumerate() {
        let (next, gone) = (line(y + radius + 1), line(y.saturating_sub(radius)));
        for (at, sum) in sums.iter_mut().enumerate() {
            out[at] = (*sum / span) as u8;
            *sum += u32::from(next[at]);
            *sum -= u32::from(gone[at]);
        }
    }
}

fn encode(canvas: &Canvas) -> Option<Vec<u8>> {
    let side = |side: u32| (1..=MOST_SIDE).contains(&side).then_some(side as u16);
    let (width, height) = (side(canvas.width)?, side(canvas.height)?);
    let mut bytes = Vec::with_capacity(HEADER + canvas.data.len());
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&height.to_be_bytes());
    bytes.extend_from_slice(&canvas.data);
    Some(bytes)
}

fn parse(bytes: &[u8]) -> Option<Canvas> {
    let rest = bytes.strip_prefix(MAGIC)?;
    let width = u32::from(u16::from_be_bytes(rest.get(0..2)?.try_into().ok()?));
    let height = u32::from(u16::from_be_bytes(rest.get(2..4)?.try_into().ok()?));
    let data = rest.get(4..)?;
    let sides = 1..=MOST_SIDE;
    (sides.contains(&width)
        && sides.contains(&height)
        && data.len() == (width * height * 3) as usize)
        .then(|| Canvas {
            width,
            height,
            data: data.to_vec(),
        })
}

/// Puts `canvas` at `dir/name` with `mode`, in one step. The directory must be
/// there. Nothing at the target is opened or followed: a link there is
/// replaced, not written through.
pub fn write(dir: &Path, name: &str, canvas: &Canvas, mode: u32) -> io::Result<()> {
    put(
        dir,
        name,
        &encode(canvas).ok_or(io::ErrorKind::InvalidInput)?,
        mode,
    )
}

/// Leaves the accent for the login screen, as carefully as the copy.
pub fn write_accent(dir: &Path, accent: Accent) -> io::Result<()> {
    put(dir, LOGIN_ACCENT, accent.text().as_bytes(), 0o640)
}

fn put(dir: &Path, name: &str, bytes: &[u8], mode: u32) -> io::Result<()> {
    let temporary = dir.join(format!(".{name}.{}", std::process::id()));
    let _ = fs::remove_file(&temporary);
    // A new file, never one that is there or one a link leads to.
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(&temporary)?;
    let written = file
        // Whatever the umask took away.
        .set_permissions(Permissions::from_mode(mode))
        .and_then(|()| file.write_all(bytes))
        .and_then(|()| fs::rename(&temporary, dir.join(name)));
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written
}

/// The first bytes of an ordinary file of `owner`, not reached through a link.
fn read_word(path: &Path, owner: Option<u32>) -> Option<String> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    let found = file.metadata().ok()?;
    if !found.is_file() || owner.is_some_and(|uid| found.uid() != uid) {
        return None;
    }
    let mut text = String::new();
    file.take(32).read_to_string(&mut text).ok()?;
    Some(text)
}

/// The accent a user's shell left, read with the same care as the copy.
pub fn read_accent(path: &Path, owner: Option<u32>) -> Option<Accent> {
    Accent::parse(read_word(path, owner)?.trim()).ok()
}

/// The copy at `path`, if it is one: an ordinary file, not reached through a
/// link, of `owner` if one is named.
pub fn read(path: &Path, owner: Option<u32>) -> Option<Canvas> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    let found = file.metadata().ok()?;
    let most = HEADER as u64 + u64::from(MOST_SIDE * MOST_SIDE * 3);
    if !found.is_file() || found.len() > most || owner.is_some_and(|uid| found.uid() != uid) {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(most).read_to_end(&mut bytes).ok()?;
    parse(&bytes)
}

const NAMES: [&str; 2] = ["one", "other"];

/// What goes behind a screen's content: the copy of a picture, covering it and
/// dimmed toward the style's background so that the text stays readable, or
/// halfling's own wallpaper, which comes softened and is not dimmed.
#[derive(Clone)]
pub struct Backdrop {
    pub root: gtk::Overlay,
    /// Two, to go from one drawing to the next.
    pictures: [gtk::Picture; 2],
    stack: gtk::Stack,
    front: Rc<Cell<usize>>,
    dim: gtk::Box,
}

impl Backdrop {
    pub fn new() -> Self {
        let stack = gtk::Stack::new();
        stack.set_transition_duration(FADE);
        let pictures = NAMES.map(|name| {
            let picture = gtk::Picture::new();
            picture.set_content_fit(gtk::ContentFit::Cover);
            picture.set_can_shrink(true);
            stack.add_named(&picture, Some(name));
            picture
        });
        let dim = gtk::Box::new(gtk::Orientation::Vertical, 0);
        dim.add_css_class("halfling-dim");
        let follow = |dim: &gtk::Box, dark: bool| {
            if dark {
                dim.add_css_class("dark-style");
            } else {
                dim.remove_css_class("dark-style");
            }
        };
        let style = adw::StyleManager::default();
        follow(&dim, style.is_dark());
        let weak = dim.downgrade();
        style.connect_dark_notify(move |style| {
            if let Some(dim) = weak.upgrade() {
                follow(&dim, style.is_dark());
            }
        });
        let root = gtk::Overlay::new();
        root.set_child(Some(&stack));
        root.add_overlay(&dim);
        root.set_accessible_role(gtk::AccessibleRole::Presentation);
        root.set_visible(false);
        Self {
            root,
            pictures,
            stack,
            front: Rc::default(),
            dim,
        }
    }

    /// Shows `canvas`, or nothing.
    pub fn show(&self, canvas: Option<&Canvas>) {
        self.dim.set_visible(true);
        self.pictures[self.front.get()].set_paintable(canvas.map(Canvas::texture).as_ref());
        self.root.set_visible(canvas.is_some());
    }

    /// Shows halfling's own wallpaper, fading over from the one before.
    pub fn show_generated(&self, texture: &gtk::gdk::Texture) {
        self.dim.set_visible(false);
        let shown = self.pictures[self.front.get()].paintable();
        if shown.as_ref() == Some(texture.upcast_ref()) {
            return;
        }
        let fade = shown.is_some() && self.root.is_visible();
        let next = 1 - self.front.get();
        self.pictures[next].set_paintable(Some(texture));
        self.stack.set_visible_child_full(
            NAMES[next],
            if fade {
                gtk::StackTransitionType::Crossfade
            } else {
                gtk::StackTransitionType::None
            },
        );
        self.front.set(next);
        self.root.set_visible(true);
    }

    /// Puts `content` over a backdrop, and both in a widget to be the window's
    /// child.
    pub fn behind(&self, content: &impl IsA<gtk::Widget>) -> gtk::Overlay {
        let under = gtk::Box::new(gtk::Orientation::Vertical, 0);
        under.append(&self.root);
        self.root.set_vexpand(true);
        self.root.set_hexpand(true);
        let both = gtk::Overlay::new();
        both.set_child(Some(&under));
        both.add_overlay(content);
        both
    }
}

impl Default for Backdrop {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;
    use crate::picture::tests::Temp;

    #[test]
    fn the_copy_is_small_and_blurred() {
        let mut screen = Canvas::plain(1281, 801, [200, 100, 50]);
        let small = soften(&screen);
        assert!(small.width <= SIDE && small.height <= SIDE);
        assert_eq!(small.data.len() as u32, small.width * small.height * 3);
        assert!(small.data.chunks(3).all(|pixel| pixel == [200, 100, 50]));
        // One hard edge becomes a slope.
        screen = Canvas::plain(64, 8, [0; 3]);
        for row in screen.data.chunks_mut(64 * 3) {
            row[32 * 3..].fill(255);
        }
        let small = soften(&screen);
        let row = &small.data[..small.width as usize * 3];
        let middle = row[31 * 3];
        assert!((60..200).contains(&middle), "{middle}");
        for tiny in [(1, 1), (1, 700), (700, 1)] {
            let small = soften(&Canvas::plain(tiny.0, tiny.1, [9; 3]));
            assert!(encode(&small).is_some(), "{tiny:?}");
        }
    }

    #[test]
    fn a_blur_is_the_mean_of_the_neighbors_edges_repeated() {
        let data: Vec<u8> = (0..7 * 5 * 3).map(|i| (i * 37 % 251) as u8).collect();
        let canvas = Canvas {
            width: 7,
            height: 5,
            data,
        };
        for radius in [1, 3, 9] {
            let (mut across, mut down) = (canvas.clone(), canvas.clone());
            blur_across(&mut across, radius);
            blur_down(&mut down, radius);
            let r = radius as isize;
            for (x, y, c) in
                (0..7).flat_map(|x| (0..5).flat_map(move |y| (0..3).map(move |c| (x, y, c))))
            {
                let at = |x: isize, y: isize| {
                    let (x, y) = (x.clamp(0, 6) as usize, y.clamp(0, 4) as usize);
                    u32::from(canvas.data[(y * 7 + x) * 3 + c])
                };
                let (x, y) = (x as isize, y as isize);
                let here = (y as usize * 7 + x as usize) * 3 + c;
                let mean = |sum: u32| (sum / (2 * radius as u32 + 1)) as u8;
                assert_eq!(
                    across.data[here],
                    mean((-r..=r).map(|d| at(x + d, y)).sum())
                );
                assert_eq!(down.data[here], mean((-r..=r).map(|d| at(x, y + d)).sum()));
            }
        }
    }

    #[test]
    fn only_a_whole_copy_of_the_right_owner_is_read() {
        let dir = Temp::new("backdrop");
        let canvas = Canvas::plain(3, 2, [1, 2, 3]);
        write(&dir.0, LOCK_FILE, &canvas, 0o640).unwrap();
        let path = dir.0.join(LOCK_FILE);
        let found = fs::metadata(&path).unwrap();
        assert_eq!(found.permissions().mode() & 0o7777, 0o640);
        assert_eq!(read(&path, None), Some(canvas.clone()));
        assert_eq!(read(&path, Some(found.uid())), Some(canvas.clone()));
        assert_eq!(read(&path, Some(found.uid() + 1)), None);

        let link = dir.0.join("link");
        symlink(&path, &link).unwrap();
        assert_eq!(read(&link, None), None);

        let good = encode(&canvas).unwrap();
        for bad in [
            &[][..],
            &good[..7],
            &good[..good.len() - 1],
            b"PNG1\0\x01\0\x01abc",
            b"HWB1\0\0\0\x01",
            b"HWB1\xff\xff\xff\xffabc",
        ] {
            assert_eq!(parse(bad), None);
        }
        fs::write(&path, [good.as_slice(), b"x"].concat()).unwrap();
        assert_eq!(read(&path, None), None);
        assert_eq!(read(&dir.0, None), None);
    }

    #[test]
    fn writing_replaces_a_link_and_leaves_its_target() {
        let dir = Temp::new("links");
        let secret = dir.0.join("secret");
        fs::write(&secret, "keep me").unwrap();
        let target = dir.0.join(LOCK_FILE);
        symlink(&secret, &target).unwrap();
        // Also where the temporary file is to go.
        let temporary = dir.0.join(format!(".{LOCK_FILE}.{}", std::process::id()));
        symlink(&secret, temporary).unwrap();
        write(&dir.0, LOCK_FILE, &Canvas::plain(2, 2, [0; 3]), 0o640).unwrap();
        assert_eq!(fs::read_to_string(&secret).unwrap(), "keep me");
        assert!(
            !fs::symlink_metadata(&target)
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    #[test]
    fn the_login_screens_accent_is_read_with_care() {
        let dir = Temp::new("accent");
        let path = dir.0.join(LOGIN_ACCENT);
        write_accent(&dir.0, Accent::default()).unwrap();
        let uid = fs::metadata(&path).unwrap().uid();
        assert_eq!(read_accent(&path, Some(uid)), Some(Accent::default()));
        assert_eq!(read_accent(&path, Some(uid + 1)), None);
        let link = dir.0.join("link");
        symlink(&path, &link).unwrap();
        assert_eq!(read_accent(&link, None), None);
    }

    #[test]
    fn names_that_are_paths_are_refused() {
        for name in ["", ".", "..", "a/b", "a\0"] {
            assert_eq!(login_directory(name), None, "{name:?}");
        }
        assert_eq!(lock_file("DP-1"), Some("output-DP-1.halfwall".into()));
        assert_eq!(lock_file("../x"), None);
        let cache =
            |xdg: &str, home: &str| lock_directory(Some(OsStr::new(xdg)), Some(OsStr::new(home)));
        assert_eq!(cache("/c", "/h"), Some("/c/halfling/backdrop".into()));
        assert_eq!(
            cache("rel", "/h"),
            Some("/h/.cache/halfling/backdrop".into())
        );
    }
}
