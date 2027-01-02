//! The config schema. `Default` on each struct is the compiled-in layer.
//!
//! Every struct defaults every field, so that any single file (which is usually
//! partial) can be deserialized and checked on its own. That is also why value
//! checks live in `deserialize_with` functions: their errors then carry the
//! line and key of the offending value.

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};

use crate::accent::Accent;
use crate::gestures::Gestures;
use crate::niri::Niri;
use crate::power::Power;
use crate::strftime;
use crate::terminal::Terminal;
use crate::wallpaper::Wallpaper;
use crate::weather::Weather;

/// Smallest and largest bar thickness accepted, in logical pixels.
const BAR_SIZES: std::ops::RangeInclusive<u32> = 16..=256;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub appearance: Appearance,
    pub bar: Bar,
    pub audio: Audio,
    pub brightness: Brightness,
    pub osd: Osd,
    pub lock: Lock,
    pub idle: Idle,
    pub power: Power,
    pub greeter: Greeter,
    pub notifications: Notifications,
    pub launcher: Launcher,
    pub clipboard: Clipboard,
    pub capture: Capture,
    pub wallpaper: Wallpaper,
    pub gestures: Gestures,
    pub terminal: Terminal,
    pub weather: Weather,
    pub niri: Niri,
}

impl Config {
    /// `niri` with what other sections ask of the compositor: the accent on
    /// the ring and border, and the power keys.
    pub fn effective_niri(&self) -> Niri {
        self.effective_niri_for(true)
    }

    /// [`Self::effective_niri`] when the desktop's own style, which
    /// `appearance.color_scheme = "system"` follows, is dark or not.
    pub fn effective_niri_for(&self, system_dark: bool) -> Niri {
        let mut niri = self.niri.clone();
        let dark = match self.appearance.color_scheme {
            ColorScheme::System => system_dark,
            ColorScheme::Light => false,
            ColorScheme::Dark => true,
        };
        let layout = &mut niri.layout;
        layout.focused_color = self.appearance.accent.hex();
        layout.unfocused_color = if dark {
            crate::niri::UNFOCUSED_DARK
        } else {
            crate::niri::UNFOCUSED_LIGHT
        }
        .into();
        self.power.apply(&mut niri);
        let terminal = &self.terminal;
        terminal.apply(&mut niri);
        niri.overview_search = self.launcher.overview_search;
        niri.terminal_blur =
            (terminal.enabled && terminal.wants_blur(false)).then_some(terminal.blur_strength);
        niri
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    pub color_scheme: ColorScheme,
    #[serde(deserialize_with = "font_family")]
    pub font: String,
    /// halfling's surfaces, and told to GTK programs.
    pub accent: Accent,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            color_scheme: ColorScheme::Dark,
            font: "IBM Plex Sans".into(),
            accent: Accent::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ColorScheme {
    /// Follow the desktop's preference.
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Bar {
    pub position: Position,
    /// Thickness in logical pixels.
    #[serde(deserialize_with = "bar_size")]
    pub size: u32,
    pub start: Vec<Module>,
    pub center: Vec<Module>,
    pub end: Vec<Module>,
    pub clock: Clock,
}

/// Which part of the bar something is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Start,
    Center,
    End,
}

impl Bar {
    /// Where the bar has this.
    pub fn part_of(&self, module: Module) -> Option<Part> {
        [
            (&self.start, Part::Start),
            (&self.center, Part::Center),
            (&self.end, Part::End),
        ]
        .into_iter()
        .find_map(|(modules, part)| modules.contains(&module).then_some(part))
    }
}

impl Default for Bar {
    fn default() -> Self {
        Self {
            position: Position::Top,
            size: 32,
            start: vec![Module::Workspaces, Module::WindowTitle],
            center: vec![Module::Clock],
            end: vec![Module::Tray, Module::Status],
            clock: Clock::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Position {
    Top,
    Bottom,
    Left,
    Right,
}

impl Position {
    /// Whether the bar runs down a side of the screen.
    pub fn is_vertical(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }
}

/// Something that can be placed on the bar. A new module is a variant here, a
/// file in the shell's `bar/` directory and a match arm there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Module {
    Workspaces,
    WindowTitle,
    /// With the notification bell; opens the calendar, media and notifications.
    Clock,
    /// Network, Bluetooth, volume and battery.
    Status,
    /// Icons of the applications that offer one (StatusNotifierItem).
    Tray,
    /// The bell, for a bar without a clock. Beside a clock it shows nothing, as
    /// the clock has it.
    Notifications,
    /// A button that opens the launcher.
    Launcher,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Clock {
    /// Whose time the panel behind the clock has in place of the system's: a
    /// zone's name, such as `UTC` or `Europe/Berlin`. The bar has the system's.
    #[serde(deserialize_with = "time_zone")]
    pub timezone: String,
    /// strftime format on a horizontal bar.
    #[serde(deserialize_with = "time_format")]
    pub format: String,
    /// strftime format when the bar is on a side.
    #[serde(deserialize_with = "time_format")]
    pub format_vertical: String,
}

impl Default for Clock {
    fn default() -> Self {
        Self {
            timezone: String::new(),
            format: "%b %-d  %H:%M".into(),
            format_vertical: "%H%n%M".into(),
        }
    }
}

/// What the volume keys do, in percent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Audio {
    #[serde(deserialize_with = "step")]
    pub step: u32,
    /// The keys do not go above this.
    #[serde(deserialize_with = "volume_max")]
    pub max: u32,
}

impl Default for Audio {
    fn default() -> Self {
        Self { step: 5, max: 100 }
    }
}

/// What the brightness keys do, in percent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Brightness {
    #[serde(deserialize_with = "step")]
    pub step: u32,
    /// halfling never goes dimmer than this.
    #[serde(deserialize_with = "brightness_min")]
    pub min: u32,
}

impl Default for Brightness {
    fn default() -> Self {
        Self { step: 5, min: 1 }
    }
}

/// The popup shown when `halflingctl` changes the volume or brightness.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Osd {
    pub enabled: bool,
}

impl Osd {
    /// How long the popup stays up.
    pub const TIMEOUT: std::time::Duration = std::time::Duration::from_millis(1500);
}

impl Default for Osd {
    fn default() -> Self {
        Self { enabled: true }
    }
}

/// How often the lock screen lets a biometric factor fail.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Lock {
    /// Fingerprints in a row that do not match before the reader is left
    /// alone.
    #[serde(deserialize_with = "attempts")]
    pub fingerprint_max_attempts: u32,
    /// Faces not recognized before the camera is left alone until the screen
    /// wakes again.
    #[serde(deserialize_with = "attempts")]
    pub face_max_attempts: u32,
}

impl Default for Lock {
    fn default() -> Self {
        Self {
            fingerprint_max_attempts: 5,
            face_max_attempts: 2,
        }
    }
}

/// What happens when nobody is at the machine, for each power source. Times
/// are in minutes since the last input; 0 means never.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Idle {
    /// While the computer runs on its battery.
    pub battery: IdleTimes,
    /// While it is plugged in. A computer without a battery is always here.
    pub plugged_in: IdleTimes,
}

impl Default for Idle {
    fn default() -> Self {
        Self {
            battery: IdleTimes {
                dim_after: 2,
                display_off_after: 5,
                lock_after: 5,
                sleep_after: 15,
            },
            plugged_in: IdleTimes {
                dim_after: 5,
                display_off_after: 10,
                lock_after: 10,
                sleep_after: 0,
            },
        }
    }
}

/// The waits of one power source, in minutes; 0 for never.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct IdleTimes {
    #[serde(deserialize_with = "idle_minutes")]
    pub dim_after: u32,
    #[serde(deserialize_with = "idle_minutes")]
    pub display_off_after: u32,
    #[serde(deserialize_with = "idle_minutes")]
    pub lock_after: u32,
    #[serde(deserialize_with = "idle_minutes")]
    pub sleep_after: u32,
}

impl Default for IdleTimes {
    fn default() -> Self {
        Idle::default().plugged_in
    }
}

/// The login screen. Only the system file is read there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Greeter {
    /// Whether the accounts are listed, or the name has to be typed.
    pub show_user_list: bool,
    /// The session offered to a user who has not chosen one, by the name of
    /// its `.desktop` file without the ending. Empty is halfling.
    #[serde(deserialize_with = "session_id")]
    pub default_session: String,
    /// Whether the logo stands low on the screen, where there is room for it
    /// and the wallpaper does not have one of its own.
    pub show_logo: bool,
}

impl Default for Greeter {
    fn default() -> Self {
        Self {
            show_user_list: true,
            default_session: String::new(),
            show_logo: true,
        }
    }
}

fn session_id<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let id = String::deserialize(deserializer)?;
    if id.contains(['/', '\0']) {
        return Err(D::Error::custom(format!("invalid session name {id:?}")));
    }
    Ok(id)
}

/// The notification popups and list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Notifications {
    /// Where the popups appear.
    pub position: PopupPosition,
    /// How long a popup stays when its sender does not say.
    #[serde(deserialize_with = "notification_timeout")]
    pub timeout_ms: u32,
    /// Popups on screen at once; the rest wait.
    #[serde(deserialize_with = "max_visible")]
    pub max_visible: u32,
    /// Notifications kept in the list.
    #[serde(deserialize_with = "history_max")]
    pub history_max: u32,
    /// Notifications say only that there is a message, and from which
    /// application: neither who wrote nor what.
    pub hide_content: bool,
    /// The same for these applications alone, by the names of their desktop
    /// files without `.desktop`, or by the names they give themselves.
    pub hide_content_apps: Vec<String>,
}

impl Default for Notifications {
    fn default() -> Self {
        Self {
            position: PopupPosition::TopRight,
            timeout_ms: 5000,
            max_visible: 3,
            history_max: 50,
            hide_content: false,
            hide_content_apps: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PopupPosition {
    TopRight,
    TopLeft,
    TopCenter,
    BottomRight,
    BottomLeft,
    BottomCenter,
}

/// The application launcher.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Launcher {
    /// Runs programs that need a terminal; the program and its arguments are
    /// appended. Split as an `Exec` line is, and not by a shell.
    #[serde(deserialize_with = "command_line")]
    pub terminal: String,
    /// The most results listed for a search.
    #[serde(deserialize_with = "max_results")]
    pub max_results: u32,
    /// Whether the further actions of an application are offered.
    pub show_actions: bool,
    /// Typing while niri's overview is open opens the launcher with what was
    /// typed.
    pub overview_search: bool,
}

impl Default for Launcher {
    fn default() -> Self {
        Self {
            terminal: "kitty".into(),
            max_results: 50,
            show_actions: true,
            overview_search: true,
        }
    }
}

/// The clipboard history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Clipboard {
    /// Whether what is copied is remembered.
    pub enabled: bool,
    /// Whether the history is kept on disk across restarts.
    pub persist: bool,
    /// The most entries kept, pinned ones not counted.
    #[serde(deserialize_with = "max_entries")]
    pub max_entries: u32,
    /// Larger images are not remembered. One of [`IMAGE_SIZES`] in bytes; any
    /// other number is taken as the nearest of them.
    #[serde(deserialize_with = "max_image_bytes")]
    pub max_image_bytes: u32,
    /// Whether images are remembered.
    pub images: bool,
}

/// The sizes of image the history can be told to remember, in megabytes.
pub const IMAGE_SIZES: [u32; 6] = [1, 2, 5, 10, 20, 50];
/// How many entries the history can be told to keep.
pub const HISTORY_SIZES: [u32; 5] = [25, 50, 100, 200, 500];
/// The longest text the history remembers.
pub const MAX_TEXT_BYTES: u32 = 1 << 20;

impl Default for Clipboard {
    fn default() -> Self {
        Self {
            enabled: true,
            persist: true,
            max_entries: 200,
            max_image_bytes: 20 << 20,
            images: true,
        }
    }
}

/// The file a recording ends up in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VideoFormat {
    #[default]
    Mp4,
    Webm,
}

impl VideoFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Webm => "webm",
        }
    }
}

/// Screenshots and screen recordings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Capture {
    /// Where pictures are saved: an absolute path, or one under `~`. Empty is
    /// `Screenshots` under the Pictures directory.
    #[serde(deserialize_with = "capture_directory")]
    pub directory: String,
    /// A strftime pattern for the file name; `.png` is added.
    #[serde(deserialize_with = "file_pattern")]
    pub filename: String,
    /// Where recordings are saved; as `directory`. Empty is `Screencasts`
    /// under the Videos directory.
    #[serde(deserialize_with = "capture_directory")]
    pub video_directory: String,
    /// Whether a screenshot also goes to the clipboard. Only a niri with
    /// halfling's patches can leave it off.
    pub copy_to_clipboard: bool,
    /// As `filename`; the format's extension is added.
    #[serde(deserialize_with = "file_pattern")]
    pub video_filename: String,
    pub video_format: VideoFormat,
    /// Frames per second, 30 or 60.
    #[serde(deserialize_with = "frame_rate")]
    pub frame_rate: u32,
    /// A recording is stopped after this many minutes; 0 is never.
    #[serde(deserialize_with = "max_minutes")]
    pub max_minutes: u32,
    /// Popups are held back while recording.
    pub hide_notifications: bool,
}

impl Default for Capture {
    fn default() -> Self {
        Self {
            directory: String::new(),
            filename: crate::capture::DEFAULT_FILENAME.into(),
            video_directory: String::new(),
            copy_to_clipboard: true,
            video_filename: crate::capture::DEFAULT_VIDEO_FILENAME.into(),
            video_format: VideoFormat::Mp4,
            frame_rate: 30,
            max_minutes: 0,
            hide_notifications: true,
        }
    }
}

fn capture_directory<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let directory = String::deserialize(deserializer)?;
    let usable = directory.is_empty()
        || directory == "~"
        || directory.starts_with("~/")
        || directory.starts_with('/');
    if !usable || directory.chars().any(char::is_control) {
        return Err(D::Error::custom(format!(
            "the directory {directory:?} is not an absolute path or one under ~"
        )));
    }
    Ok(directory)
}

fn file_pattern<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let pattern = String::deserialize(deserializer)?;
    if pattern.trim().is_empty() || !strftime::is_valid(&pattern) {
        return Err(D::Error::custom(format!(
            "invalid strftime file name {pattern:?}"
        )));
    }
    Ok(pattern)
}

fn frame_rate<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    let rate = u32::deserialize(deserializer)?;
    if !matches!(rate, 30 | 60) {
        return Err(D::Error::custom(format!(
            "frame rate {rate} is not 30 or 60"
        )));
    }
    Ok(rate)
}

/// How long a recording can be stopped after, in minutes; 0 is never.
pub const RECORDING_LIMITS: [u32; 8] = [0, 5, 10, 15, 30, 60, 120, 240];

fn max_minutes<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    let minutes = number_in(deserializer, "number of minutes", 0..=1440)?;
    Ok(nearest(&RECORDING_LIMITS, minutes))
}

/// The step of `steps` nearest to `value`; the smaller one if halfway.
pub fn nearest(steps: &[u32], value: u32) -> u32 {
    steps
        .iter()
        .copied()
        .min_by_key(|step| step.abs_diff(value))
        .unwrap_or(value)
}

fn max_entries<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    let number = number_in(deserializer, "number of entries", 1..=1000)?;
    Ok(nearest(&HISTORY_SIZES, number))
}

fn max_image_bytes<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    let bytes = number_in(deserializer, "image size", 1024..=100 << 20)?;
    Ok(nearest(&IMAGE_SIZES.map(|mb| mb << 20), bytes))
}

fn max_results<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    number_in(deserializer, "number of results", 1..=500)
}

fn notification_timeout<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    number_in(deserializer, "timeout", 500..=600_000)
}

fn max_visible<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    number_in(deserializer, "number of popups", 1..=10)
}

fn history_max<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    number_in(deserializer, "history size", 0..=500)
}

fn attempts<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    number_in(deserializer, "number of attempts", 1..=10)
}

fn idle_minutes<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    number_in(deserializer, "minutes", 0..=1440)
}

fn command_line<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let command = String::deserialize(deserializer)?;
    if command.trim().is_empty() || command.contains('\0') {
        return Err(D::Error::custom("the command is empty"));
    }
    Ok(command)
}

fn number_in<'de, D: Deserializer<'de>>(
    deserializer: D,
    what: &str,
    range: std::ops::RangeInclusive<u32>,
) -> Result<u32, D::Error> {
    let number = u32::deserialize(deserializer)?;
    if !range.contains(&number) {
        return Err(D::Error::custom(format!(
            "{what} {number} is out of range ({} to {})",
            range.start(),
            range.end()
        )));
    }
    Ok(number)
}

fn step<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    number_in(deserializer, "step", 1..=100)
}

/// PipeWire is not taken past 150%.
fn volume_max<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    number_in(deserializer, "maximum volume", 1..=150)
}

fn brightness_min<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    number_in(deserializer, "minimum brightness", 0..=100)
}

fn bar_size<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    let size = u32::deserialize(deserializer)?;
    if !BAR_SIZES.contains(&size) {
        return Err(D::Error::custom(format!(
            "bar size {size} is out of range ({} to {})",
            BAR_SIZES.start(),
            BAR_SIZES.end()
        )));
    }
    Ok(size)
}

fn time_format<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let format = String::deserialize(deserializer)?;
    if !strftime::is_valid(&format) {
        return Err(D::Error::custom(format!(
            "invalid strftime format {format:?}"
        )));
    }
    Ok(format)
}

/// Only whether it can be a name: which zones there are is the system's to say.
fn time_zone<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let zone = String::deserialize(deserializer)?;
    let fits = |c: char| c.is_ascii_alphanumeric() || "/_+-".contains(c);
    if zone.len() > 64 || zone.starts_with('/') || !zone.chars().all(fits) {
        return Err(D::Error::custom(format!("invalid time zone {zone:?}")));
    }
    Ok(zone)
}

/// The font name ends up inside a quoted CSS string.
fn font_family<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let font = String::deserialize(deserializer)?;
    if font.trim().is_empty()
        || font
            .chars()
            .any(|c| c == '"' || c == '\\' || c.is_control())
    {
        return Err(D::Error::custom(format!("invalid font family {font:?}")));
    }
    Ok(font)
}
