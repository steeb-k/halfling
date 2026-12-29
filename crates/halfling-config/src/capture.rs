//! Where screenshots and recordings go and what they are called, from the
//! `[capture]` section. halfling's own captures and niri's `screenshot-path` both come from
//! here, so that the two agree.

use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, TimeZone};

use crate::Capture;
use crate::strftime::format_time;

/// The default `filename`.
pub const DEFAULT_FILENAME: &str = "Screenshot from %Y-%m-%d %H-%M-%S";

/// Where screenshots go under the Pictures directory, by default.
const SUBDIRECTORY: &str = "Screenshots";

const EXTENSION: &str = ".png";

/// The default `video_filename`.
pub const DEFAULT_VIDEO_FILENAME: &str = "Screencast from %Y-%m-%d %H-%M-%S";

/// Where recordings go under the Videos directory, by default.
const VIDEO_SUBDIRECTORY: &str = "Screencasts";

/// Longest file name before the extension, in bytes; file systems allow 255.
const NAME_BYTES: usize = 200;

/// The directories of the person that a capture can depend on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Dirs {
    pub home: Option<PathBuf>,
    /// The XDG Pictures directory.
    pub pictures: Option<PathBuf>,
    /// The XDG Videos directory.
    pub videos: Option<PathBuf>,
}

impl Dirs {
    /// From `$HOME` and `user-dirs.dirs`.
    pub fn from_env() -> Self {
        let absolute = |name| {
            std::env::var_os(name)
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
        };
        let home: Option<PathBuf> = absolute("HOME");
        let config =
            absolute("XDG_CONFIG_HOME").or_else(|| home.as_ref().map(|home| home.join(".config")));
        let listed = config
            .and_then(|dir| fs::read_to_string(dir.join("user-dirs.dirs")).ok())
            .unwrap_or_default();
        Self::new(home, &listed)
    }

    /// `listed` is the text of `user-dirs.dirs`.
    pub fn new(home: Option<PathBuf>, listed: &str) -> Self {
        let directory = |key: &str, fallback: &str| {
            listed
                .lines()
                .filter_map(|line| line.trim().strip_prefix(key)?.strip_prefix('='))
                .filter_map(|value| {
                    let value = value.trim().strip_prefix('"')?.strip_suffix('"')?;
                    match value.strip_prefix("$HOME") {
                        Some(rest) => Some(home.as_ref()?.join(rest.trim_start_matches('/'))),
                        None => Some(PathBuf::from(value)).filter(|path| path.is_absolute()),
                    }
                })
                .next_back()
                .or_else(|| home.as_ref().map(|home| home.join(fallback)))
        };
        let pictures = directory("XDG_PICTURES_DIR", "Pictures");
        let videos = directory("XDG_VIDEOS_DIR", "Videos");
        Self {
            home,
            pictures,
            videos,
        }
    }

    /// `~` and what is under it, in the home directory.
    pub fn expand(&self, path: &str) -> Option<PathBuf> {
        let path = if path == "~" {
            self.home.clone()?
        } else if let Some(rest) = path.strip_prefix("~/") {
            self.home.as_ref()?.join(rest)
        } else {
            PathBuf::from(path)
        };
        path.is_absolute().then_some(path)
    }
}

impl Capture {
    /// Where pictures are saved. `None` without a home directory to start from.
    pub fn directory(&self, dirs: &Dirs) -> Option<PathBuf> {
        if self.directory.is_empty() {
            Some(dirs.pictures.as_ref()?.join(SUBDIRECTORY))
        } else {
            dirs.expand(&self.directory)
        }
    }

    /// Where recordings are saved. `None` without a home directory to start
    /// from.
    pub fn video_directory(&self, dirs: &Dirs) -> Option<PathBuf> {
        if self.video_directory.is_empty() {
            Some(dirs.videos.as_ref()?.join(VIDEO_SUBDIRECTORY))
        } else {
            dirs.expand(&self.video_directory)
        }
    }

    /// The file name for a picture taken at `time`: never with a path
    /// separator, and never hidden.
    pub fn file_name<Tz>(&self, time: &DateTime<Tz>) -> String
    where
        Tz: TimeZone,
        Tz::Offset: std::fmt::Display,
    {
        stem(
            &self.filename,
            DEFAULT_FILENAME,
            EXTENSION,
            "Screenshot",
            time,
        ) + EXTENSION
    }

    /// The file name, without extension, for a recording begun at `time`, by
    /// the same rules.
    pub fn video_stem<Tz>(&self, time: &DateTime<Tz>) -> String
    where
        Tz: TimeZone,
        Tz::Offset: std::fmt::Display,
    {
        let extension = format!(".{}", self.video_format.extension());
        stem(
            &self.video_filename,
            DEFAULT_VIDEO_FILENAME,
            &extension,
            "Screencast",
            time,
        )
    }

    /// The value of niri's `screenshot-path`, which niri runs through
    /// strftime(3) as a whole and expands `~` in.
    pub fn niri_path(&self, dirs: &Dirs) -> Option<String> {
        let directory = self.directory(dirs)?;
        let directory = directory.to_str()?.replace('%', "%%");
        let pattern = safe_pattern(&self.filename);
        let pattern = pattern.trim_start_matches(|c: char| c == '.' || c.is_whitespace());
        let pattern = match without_extension(pattern, EXTENSION) {
            "" => DEFAULT_FILENAME,
            stem => stem,
        };
        let path = Path::new(&directory).join(format!("{pattern}{EXTENSION}"));
        path.to_str().map(str::to_owned)
    }
}

/// What the pattern names a file made at `time`, without `extension`.
fn stem<Tz>(
    pattern: &str,
    default: &str,
    extension: &str,
    empty: &str,
    time: &DateTime<Tz>,
) -> String
where
    Tz: TimeZone,
    Tz::Offset: std::fmt::Display,
{
    let name = format_time(time, &safe_pattern(pattern))
        .or_else(|| format_time(time, default))
        .unwrap_or_default();
    // What a specifier expands to is not the pattern's to say.
    let name: String = name
        .chars()
        .map(|c| if c == '/' || c.is_control() { '-' } else { c })
        .collect();
    let name = name.trim_start_matches(|c: char| c == '.' || c.is_whitespace());
    let mut stem = without_extension(name, extension).to_owned();
    while stem.len() > NAME_BYTES {
        stem.pop();
    }
    if stem.is_empty() {
        stem.push_str(empty);
    }
    stem
}

fn without_extension<'a>(name: &'a str, extension: &str) -> &'a str {
    let cut = name.len().saturating_sub(extension.len());
    match name.get(cut..) {
        Some(end) if end.eq_ignore_ascii_case(extension) => &name[..cut],
        _ => name,
    }
}

/// The pattern without anything that is or could expand to a path separator or
/// a control character.
pub fn safe_pattern(pattern: &str) -> String {
    let mut out = String::with_capacity(pattern.len());
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(if c == '/' || c.is_control() { '-' } else { c });
            continue;
        }
        let mut specifier = String::from("%");
        for c in chars.by_ref() {
            specifier.push(if c == '/' || c.is_control() { '-' } else { c });
            // Flags and widths come before the letter.
            if !matches!(c, '-' | '_' | '0'..='9' | '^' | '#' | ':' | '.' | 'E' | 'O') {
                break;
            }
        }
        match specifier.chars().next_back() {
            // Dates written with slashes.
            Some('D' | 'x') => out.push_str("%m-%d-%y"),
            // A newline and a tab.
            Some('n' | 't') => out.push('-'),
            _ => out.push_str(&specifier),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use chrono::DateTime;

    use super::*;

    fn capture(directory: &str, filename: &str) -> Capture {
        Capture {
            directory: directory.into(),
            filename: filename.into(),
            ..Capture::default()
        }
    }

    fn name(filename: &str) -> String {
        let time = DateTime::parse_from_rfc3339("2026-03-05T07:08:09-07:00").unwrap();
        capture("", filename).file_name(&time)
    }

    #[test]
    fn names_follow_the_pattern() {
        assert_eq!(
            name(DEFAULT_FILENAME),
            "Screenshot from 2026-03-05 07-08-09.png"
        );
        assert_eq!(name("shot %H%M.png"), "shot 0708.png");
        assert_eq!(name("shot.PNG"), "shot.png");
        assert_eq!(name("100%% sure"), "100% sure.png");
    }

    #[test]
    fn no_name_leaves_its_directory() {
        for pattern in [
            "../../etc/x",
            "/etc/passwd",
            "a/b",
            "..",
            ".",
            "",
            "  ",
            ".hidden",
            "%D",
            "%x",
            "%-D",
            "a%nb%tc",
            "a\nb",
            "%/",
            "é%é",
        ] {
            let name = name(pattern);
            assert!(
                !name.contains('/') && !name.starts_with('.'),
                "{pattern:?}: {name:?}"
            );
            assert!(!name.chars().any(char::is_control), "{pattern:?}: {name:?}");
            assert!(
                name.ends_with(".png") && name.len() > 4,
                "{pattern:?}: {name:?}"
            );
        }
        assert_eq!(name("../x"), "-x.png");
        assert_eq!(name("%D"), "03-05-26.png");
        assert_eq!(name(".."), "Screenshot.png");
        assert!(name(&"é".repeat(500)).len() <= 204);
    }

    #[test]
    fn pictures_are_found_where_the_desktop_says() {
        let home = || Some(PathBuf::from("/home/u"));
        let dirs = Dirs::new(home(), "# x\nXDG_PICTURES_DIR=\"$HOME/Bilder\"\n");
        assert_eq!(dirs.pictures, Some("/home/u/Bilder".into()));
        let dirs = Dirs::new(home(), "XDG_PICTURES_DIR=\"/data/p\"");
        assert_eq!(dirs.pictures, Some("/data/p".into()));
        let dirs = Dirs::new(home(), "XDG_PICTURES_DIR=\"rel\"");
        assert_eq!(dirs.pictures, Some("/home/u/Pictures".into()));
        assert_eq!(Dirs::new(None, "").pictures, None);
    }

    #[test]
    fn the_directory_is_configured_or_under_pictures() {
        let dirs = Dirs::new(Some("/home/u".into()), "");
        let directory = |text| capture(text, "x").directory(&dirs);
        assert_eq!(directory(""), Some("/home/u/Pictures/Screenshots".into()));
        assert_eq!(directory("~/shots"), Some("/home/u/shots".into()));
        assert_eq!(directory("/srv/s"), Some("/srv/s".into()));
        assert_eq!(directory("rel"), None);
    }

    #[test]
    fn recordings_go_under_videos_and_are_named_by_the_same_rules() {
        let dirs = Dirs::new(Some("/home/u".into()), "XDG_VIDEOS_DIR=\"$HOME/Filme\"\n");
        assert_eq!(dirs.videos, Some("/home/u/Filme".into()));
        let mut capture = Capture::default();
        assert_eq!(
            capture.video_directory(&dirs),
            Some("/home/u/Filme/Screencasts".into())
        );
        capture.video_directory = "~/v".into();
        assert_eq!(capture.video_directory(&dirs), Some("/home/u/v".into()));
        assert_eq!(
            Dirs::new(Some("/home/u".into()), "").videos,
            Some("/home/u/Videos".into())
        );
        let time = DateTime::parse_from_rfc3339("2026-03-05T07:08:09-07:00").unwrap();
        for (pattern, stem) in [
            (
                DEFAULT_VIDEO_FILENAME,
                "Screencast from 2026-03-05 07-08-09",
            ),
            ("../%D.mp4", "-03-05-26"),
            ("..", "Screencast"),
            ("clip.MP4", "clip"),
        ] {
            capture.video_filename = pattern.into();
            assert_eq!(capture.video_stem(&time), stem, "{pattern}");
        }
    }

    #[test]
    fn niris_path_is_a_strftime_pattern_as_a_whole() {
        let dirs = Dirs::new(Some("/home/u".into()), "");
        assert_eq!(
            capture("/a/100%", "../%D").niri_path(&dirs).unwrap(),
            "/a/100%%/-%m-%d-%y.png"
        );
        assert_eq!(
            capture("", "..").niri_path(&dirs).unwrap(),
            format!("/home/u/Pictures/Screenshots/{DEFAULT_FILENAME}.png")
        );
    }
}
