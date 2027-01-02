//! The protocol between `halflingctl` and the shell: a Unix socket carrying one
//! JSON object per line each way. No GTK.

use std::env;
use std::fmt;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

pub mod apps;
pub mod capture;
pub mod clipboard;
pub mod display;
pub mod notification;
pub mod rules;
pub mod state;
pub mod terminal;
pub mod wallpaper;

use apps::{AppEntry, LauncherAction};
use capture::{CaptureAction, CaptureMode, RecordAction, RecordMode};
use clipboard::{ClipboardAction, ClipboardContent, ClipboardEntry};
use display::{ChangeEnd, OutputChange};
use notification::{DndAction, Entry, NotificationAction};
use rules::RulesAction;
use wallpaper::{WallpaperAction, WallpaperStatus};

/// Overrides the socket path, used by tests.
pub const SOCKET_ENV: &str = "HALFLING_SOCKET";

/// Longest request accepted, newline included.
const MAX_LINE: u64 = 64 * 1024;
/// Longest response accepted: the notification list can be long.
const MAX_RESPONSE: u64 = 8 * 1024 * 1024;

/// How long `request`'s sender waits for the answer. Longer than
/// [`server_patience`], so that the shell's own explanation arrives.
pub fn client_patience(request: &Request) -> Duration {
    server_patience(request) + Duration::from_secs(1)
}

/// How long a region capture may take once niri's picker is up.
pub const CAPTURE_PATIENCE: Duration = Duration::from_secs(600);

/// How long the shell's control socket waits for its main loop to answer. A
/// reload is answered once niri's files are written, and each generation may
/// wait out `niri validate`; one can already be running when it is asked for.
pub fn server_patience(request: &Request) -> Duration {
    match request {
        Request::Reload => Duration::from_secs(14),
        // A reload's worth, then watching niri take the change up.
        Request::DisplayApply { .. } | Request::DisplayReset => Duration::from_secs(20),
        // Somebody may take their time over niri's region picker.
        Request::Capture {
            action: CaptureAction::Take(take),
        } => match take.mode {
            CaptureMode::Region => {
                CAPTURE_PATIENCE + Duration::from_secs(10 + u64::from(take.delay))
            }
            _ => Duration::from_secs(20 + u64::from(take.delay)),
        },
        Request::Capture {
            action: CaptureAction::Record(action),
        } => match action {
            // Somebody may take their time over the selector.
            RecordAction::Start(record) if record.mode == RecordMode::Region => {
                CAPTURE_PATIENCE + Duration::from_secs(30 + u64::from(record.delay))
            }
            RecordAction::Start(record) => Duration::from_secs(30 + u64::from(record.delay)),
            // A long recording takes a while to finish.
            RecordAction::Stop | RecordAction::Toggle => Duration::from_secs(90),
            RecordAction::Status => Duration::from_secs(4),
        },
        // Somebody may take their time over choosing a window.
        Request::Rules {
            action: RulesAction::Pick { .. },
        } => Duration::from_secs(610),
        // A folder is read first.
        Request::Wallpaper {
            // Both read pictures before they answer.
            action: WallpaperAction::Step { .. } | WallpaperAction::Set { .. },
        } => Duration::from_secs(10),
        _ => Duration::from_secs(4),
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "request", rename_all = "kebab-case")]
pub enum Request {
    Ping,
    Version,
    /// Re-read the config files and the stylesheet now.
    Reload,
    Bar {
        action: BarAction,
    },
    /// Every service's state.
    Status,
    /// Where the automatic location stands, for the settings to say.
    Location,
    Volume {
        action: VolumeAction,
    },
    /// Toggle the default input's mute.
    MicMute,
    QuickSettings {
        action: QuickSettingsAction,
    },
    /// Lock the screen.
    Lock,
    /// Keep the machine awake, or stop doing so.
    Idle {
        action: IdleAction,
    },
    Brightness {
        action: BrightnessAction,
    },
    PowerProfile {
        action: ProfileAction,
    },
    /// The power button or the suspend key was pressed, where halfling is
    /// the one to act on it.
    PowerKey {
        key: PowerKey,
    },
    /// Open the settings application, or raise it.
    Settings {
        page: Option<SettingsPage>,
    },
    /// Change displays, to be kept or taken back. The change is taken back if
    /// the connection this came over closes while it is pending.
    DisplayApply {
        changes: Vec<OutputChange>,
    },
    /// Take the user's display settings away, as [`Self::DisplayApply`]: to be
    /// kept or taken back.
    DisplayReset,
    DisplayKeep,
    DisplayRevert,
    DisplayStatus,
    /// The notification list.
    Notifications {
        action: NotificationAction,
    },
    DoNotDisturb {
        action: DndAction,
    },
    Launcher {
        action: LauncherAction,
    },
    /// The applications the launcher lists: all of them, in the order it shows
    /// them in before anything is typed, or those a search finds.
    Apps {
        query: Option<String>,
    },
    /// The clipboard history.
    Clipboard {
        action: ClipboardAction,
    },
    /// Screenshots.
    Capture {
        action: CaptureAction,
    },
    /// The desktop background.
    Wallpaper {
        action: WallpaperAction,
    },
    /// Choosing windows for window rules.
    Rules {
        action: RulesAction,
    },
    Quit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IdleAction {
    /// Nothing happens when idle, until [`IdleAction::Allow`].
    Inhibit,
    Allow,
    Status,
}

/// A page of the settings application.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SettingsPage {
    Appearance,
    Wallpaper,
    Bar,
    Clock,
    Windows,
    Rules,
    Shortcuts,
    Launcher,
    #[serde(rename = "default-apps")]
    DefaultApps,
    Notifications,
    Clipboard,
    Capture,
    Keyboard,
    Gestures,
    Mouse,
    Terminal,
    #[default]
    Displays,
    Sound,
    /// Also what `login` on the wire asks for: the login screen is on this page.
    #[serde(alias = "login")]
    Lock,
    Network,
    Bluetooth,
    /// Also what `idle` on the wire asks for: the idle and sleep settings are
    /// on this page.
    #[serde(alias = "idle")]
    Power,
    About,
}

impl SettingsPage {
    /// In the order they are listed.
    pub const ALL: [Self; 23] = [
        Self::Appearance,
        Self::Wallpaper,
        Self::Bar,
        Self::Clock,
        Self::Windows,
        Self::Rules,
        Self::Shortcuts,
        Self::Launcher,
        Self::DefaultApps,
        Self::Notifications,
        Self::Clipboard,
        Self::Capture,
        Self::Terminal,
        Self::Keyboard,
        Self::Gestures,
        Self::Mouse,
        Self::Network,
        Self::Bluetooth,
        Self::Displays,
        Self::Sound,
        Self::Power,
        Self::Lock,
        Self::About,
    ];

    /// The name on a command line and on the wire.
    pub fn name(self) -> &'static str {
        match self {
            Self::Displays => "displays",
            Self::Appearance => "appearance",
            Self::Wallpaper => "wallpaper",
            Self::Bar => "bar",
            Self::Clock => "clock",
            Self::Notifications => "notifications",
            Self::Launcher => "launcher",
            Self::DefaultApps => "default-apps",
            Self::Clipboard => "clipboard",
            Self::Capture => "capture",
            Self::Rules => "rules",
            Self::Gestures => "gestures",
            Self::Windows => "windows",
            Self::Shortcuts => "shortcuts",
            Self::Keyboard => "keyboard",
            Self::Mouse => "mouse",
            Self::Sound => "sound",
            Self::Lock => "lock",
            Self::About => "about",
            Self::Network => "network",
            Self::Bluetooth => "bluetooth",
            Self::Power => "power",
            Self::Terminal => "terminal",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        // The old name of what is on the Power page now.
        let name = match name {
            "idle" => "power",
            // What the page is called now.
            "info-panel" => "clock",
            // Now on the page of the lock screen.
            "login" => "lock",
            name => name,
        };
        Self::ALL.into_iter().find(|page| page.name() == name)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PowerKey {
    Power,
    Suspend,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VolumeAction {
    Up,
    Down,
    /// Toggle.
    Mute,
    /// Percent.
    Set(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BrightnessAction {
    Up,
    Down,
    /// Percent.
    Set(u32),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProfileAction {
    Get,
    Set(String),
    /// Activate the profile after the active one.
    Cycle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QuickSettingsAction {
    Toggle,
    Show {
        /// What to open with; `None` for just the panel.
        page: Option<Page>,
    },
    Hide,
}

/// A part of the quick settings panel that can be opened directly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Page {
    /// The power menu.
    Power,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BarAction {
    Toggle,
    Show,
    Hide,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "response", rename_all = "kebab-case")]
pub enum Response {
    Ok,
    Pong,
    Version {
        version: String,
    },
    Bar {
        visible: bool,
    },
    /// Whether halfling is kept from acting on idleness.
    Idle {
        inhibited: bool,
    },
    Error {
        message: String,
    },
    /// What the request needs is missing on this machine.
    Unavailable {
        message: String,
    },
    Status(Box<state::Status>),
    /// What the automatic location is doing: never where it is.
    Location(state::AutoLocation),
    PowerProfile {
        active: String,
    },
    /// A display change is on screen and waits to be kept.
    DisplayPending {
        seconds_left: u32,
        /// Part of the change did not take effect.
        warning: Option<String>,
    },
    DisplayStatus {
        /// Seconds left of the countdown.
        pending: Option<u32>,
        last: Option<ChangeEnd>,
        /// A change could not be taken back yet, and why. It is tried again
        /// when the file changes; keeping it calls that off.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revert_waiting: Option<String>,
    },
    Notifications {
        /// `false` while another notification server holds the bus name.
        available: bool,
        do_not_disturb: bool,
        notifications: Vec<Entry>,
    },
    DoNotDisturb {
        on: bool,
    },
    Apps {
        apps: Vec<AppEntry>,
    },
    /// The clipboard history, pinned entries first, the latest first.
    Clipboard {
        /// Whether what is copied is being recorded.
        enabled: bool,
        entries: Vec<ClipboardEntry>,
    },
    ClipboardEntry(ClipboardContent),
    /// The screen recorder's state.
    Recording(capture::Recording),
    /// What the desktop background is.
    Wallpaper(WallpaperStatus),
    /// The window that was chosen; `None` if the choosing was canceled.
    Picked {
        window: Option<u64>,
    },
    /// The picture that was just chosen.
    WallpaperSet {
        path: String,
    },
    /// A capture was taken; the file, unless it was not kept.
    Captured {
        path: Option<String>,
    },
}

/// `$HALFLING_SOCKET`, or else `$XDG_RUNTIME_DIR/halfling.sock`.
pub fn socket_path() -> Option<PathBuf> {
    resolve_socket(env::var_os(SOCKET_ENV), env::var_os("XDG_RUNTIME_DIR"))
}

fn resolve_socket(
    explicit: Option<std::ffi::OsString>,
    runtime_dir: Option<std::ffi::OsString>,
) -> Option<PathBuf> {
    let set =
        |value: Option<std::ffi::OsString>| value.filter(|v| !v.is_empty()).map(PathBuf::from);
    set(explicit).or_else(|| set(runtime_dir).map(|dir| dir.join("halfling.sock")))
}

/// Writes one message as a line.
pub fn write_message(mut to: impl Write, message: &impl Serialize) -> io::Result<()> {
    let mut line = serde_json::to_string(message)?;
    line.push('\n');
    to.write_all(line.as_bytes())?;
    to.flush()
}

/// Reads one line, without its newline. `None` at end of stream.
pub fn read_line(from: impl BufRead) -> io::Result<Option<String>> {
    read_up_to(from, MAX_LINE)
}

fn read_up_to(from: impl BufRead, most: u64) -> io::Result<Option<String>> {
    let mut line = String::new();
    if from.take(most).read_line(&mut line)? == 0 {
        return Ok(None);
    }
    if line.ends_with('\n') {
        line.pop();
    } else if line.len() as u64 >= most {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "message too long",
        ));
    }
    Ok(Some(line))
}

#[derive(Debug)]
pub enum ClientError {
    /// Nothing is listening on the socket.
    NotRunning,
    Io(io::Error),
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotRunning => f.write_str("halfling is not running"),
            Self::Io(error) => write!(f, "talking to halfling: {error}"),
        }
    }
}

impl std::error::Error for ClientError {}

impl From<io::Error> for ClientError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Sends one request and waits for the answer. Returns the response both
/// parsed and as the raw line.
pub fn send(socket: &Path, request: &Request) -> Result<(Response, String), ClientError> {
    let (response, line, _) = send_holding(socket, request)?;
    Ok((response, line))
}

/// [`send`], handing back the connection. A [`Request::DisplayApply`] lasts
/// only as long as its connection is held open.
pub fn send_holding(
    socket: &Path,
    request: &Request,
) -> Result<(Response, String, UnixStream), ClientError> {
    let stream = UnixStream::connect(socket).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => ClientError::NotRunning,
        _ => ClientError::Io(error),
    })?;
    let patience = client_patience(request);
    stream.set_read_timeout(Some(patience))?;
    stream.set_write_timeout(Some(patience))?;
    write_message(&stream, request)?;

    let line = read_up_to(BufReader::new(&stream), MAX_RESPONSE)?.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "connection closed without an answer",
        )
    })?;
    let response = serde_json::from_str(&line).map_err(io::Error::from)?;
    Ok((response, line, stream))
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixListener;

    use super::*;

    fn round_trip<T>(value: T, wire: &str)
    where
        T: Serialize + for<'de> Deserialize<'de> + PartialEq + fmt::Debug,
    {
        assert_eq!(serde_json::to_string(&value).unwrap(), wire);
        assert_eq!(serde_json::from_str::<T>(wire).unwrap(), value);
    }

    #[test]
    fn requests_on_the_wire() {
        round_trip(Request::Ping, r#"{"request":"ping"}"#);
        round_trip(Request::Version, r#"{"request":"version"}"#);
        round_trip(Request::Location, r#"{"request":"location"}"#);
        assert_eq!(
            SettingsPage::from_name("info-panel"),
            Some(SettingsPage::Clock)
        );
        round_trip(Request::Reload, r#"{"request":"reload"}"#);
        round_trip(Request::Quit, r#"{"request":"quit"}"#);
        round_trip(
            Request::Bar {
                action: BarAction::Toggle,
            },
            r#"{"request":"bar","action":"toggle"}"#,
        );
    }

    #[test]
    fn service_requests_on_the_wire() {
        round_trip(Request::Status, r#"{"request":"status"}"#);
        round_trip(Request::MicMute, r#"{"request":"mic-mute"}"#);
        for (action, wire) in [
            (VolumeAction::Up, r#""up""#),
            (VolumeAction::Down, r#""down""#),
            (VolumeAction::Mute, r#""mute""#),
            (VolumeAction::Set(40), r#"{"set":40}"#),
        ] {
            round_trip(
                Request::Volume { action },
                &format!(r#"{{"request":"volume","action":{wire}}}"#),
            );
        }
        for (action, wire) in [
            (BrightnessAction::Up, r#""up""#),
            (BrightnessAction::Down, r#""down""#),
            (BrightnessAction::Set(5), r#"{"set":5}"#),
        ] {
            round_trip(
                Request::Brightness { action },
                &format!(r#"{{"request":"brightness","action":{wire}}}"#),
            );
        }
        for (action, wire) in [
            (ProfileAction::Get, r#""get""#),
            (ProfileAction::Cycle, r#""cycle""#),
            (
                ProfileAction::Set("power-saver".into()),
                r#"{"set":"power-saver"}"#,
            ),
        ] {
            round_trip(
                Request::PowerProfile { action },
                &format!(r#"{{"request":"power-profile","action":{wire}}}"#),
            );
        }
    }

    #[test]
    fn launcher_requests_on_the_wire() {
        for (action, wire) in [
            (LauncherAction::Toggle, "toggle"),
            (LauncherAction::Show, "show"),
            (LauncherAction::Hide, "hide"),
        ] {
            round_trip(
                Request::Launcher { action },
                &format!(r#"{{"request":"launcher","action":"{wire}"}}"#),
            );
        }
        round_trip(
            Request::Apps { query: None },
            r#"{"request":"apps","query":null}"#,
        );
        round_trip(
            Request::Apps {
                query: Some("fil".into()),
            },
            r#"{"request":"apps","query":"fil"}"#,
        );
        round_trip(
            Response::Apps {
                apps: vec![AppEntry {
                    id: "a.desktop".into(),
                    name: "A".into(),
                    description: None,
                    terminal: false,
                    actions: vec![apps::ActionEntry {
                        id: "new".into(),
                        name: "New".into(),
                    }],
                }],
            },
            r#"{"response":"apps","apps":[{"id":"a.desktop","name":"A","description":null,"terminal":false,"actions":[{"id":"new","name":"New"}]}]}"#,
        );
    }

    #[test]
    fn panel_and_lock_requests_on_the_wire() {
        round_trip(Request::Lock, r#"{"request":"lock"}"#);
        round_trip(
            Request::Capture {
                action: CaptureAction::Toolbar,
            },
            r#"{"request":"capture","action":"toolbar"}"#,
        );
        round_trip(
            Request::Capture {
                action: CaptureAction::Take(capture::Take {
                    mode: CaptureMode::Screen,
                    delay: 3,
                    pointer: false,
                    save: true,
                    copy: None,
                }),
            },
            concat!(
                r#"{"request":"capture","action":{"take":"#,
                r#"{"mode":"screen","delay":3,"pointer":false,"save":true}}}"#,
            ),
        );
        for (action, wire) in [
            (QuickSettingsAction::Toggle, r#""toggle""#),
            (QuickSettingsAction::Hide, r#""hide""#),
            (
                QuickSettingsAction::Show { page: None },
                r#"{"show":{"page":null}}"#,
            ),
            (
                QuickSettingsAction::Show {
                    page: Some(Page::Power),
                },
                r#"{"show":{"page":"power"}}"#,
            ),
        ] {
            round_trip(
                Request::QuickSettings { action },
                &format!(r#"{{"request":"quick-settings","action":{wire}}}"#),
            );
        }
    }

    #[test]
    fn rule_requests_on_the_wire() {
        round_trip(
            Request::Rules {
                action: RulesAction::Pick {
                    list: false,
                    open: true,
                },
            },
            r#"{"request":"rules","action":{"pick":{"list":false,"open":true}}}"#,
        );
        round_trip(
            Request::Rules {
                action: RulesAction::New,
            },
            r#"{"request":"rules","action":"new"}"#,
        );
        round_trip(
            Response::Picked { window: Some(7) },
            r#"{"response":"picked","window":7}"#,
        );
    }

    #[test]
    fn display_requests_on_the_wire() {
        round_trip(Request::DisplayReset, r#"{"request":"display-reset"}"#);
        round_trip(Request::DisplayKeep, r#"{"request":"display-keep"}"#);
        round_trip(Request::DisplayRevert, r#"{"request":"display-revert"}"#);
        round_trip(Request::DisplayStatus, r#"{"request":"display-status"}"#);
        let mut change = OutputChange::new("Virtual-1");
        change.scale = Some(1.5);
        change.mode = Some(display::DisplayMode {
            width: 1920,
            height: 1200,
            refresh: 59950,
            preferred: false,
        });
        change.position = Some((0, -10));
        round_trip(
            Request::DisplayApply {
                changes: vec![change],
            },
            concat!(
                r#"{"request":"display-apply","changes":[{"output":"Virtual-1","#,
                r#""mode":{"width":1920,"height":1200,"refresh":59950,"preferred":false},"#,
                r#""scale":1.5,"position":[0,-10]}]}"#,
            ),
        );
        round_trip(
            Request::Settings {
                page: Some(SettingsPage::Bar),
            },
            r#"{"request":"settings","page":"bar"}"#,
        );
        round_trip(
            Response::DisplayPending {
                seconds_left: 15,
                warning: None,
            },
            r#"{"response":"display-pending","seconds_left":15,"warning":null}"#,
        );
        round_trip(
            Response::DisplayStatus {
                pending: None,
                last: Some(ChangeEnd::TimedOut),
                revert_waiting: None,
            },
            r#"{"response":"display-status","pending":null,"last":"timed-out"}"#,
        );
        round_trip(
            Response::DisplayStatus {
                pending: Some(3),
                last: Some(ChangeEnd::RevertFailed("why".into())),
                revert_waiting: Some("why".into()),
            },
            concat!(
                r#"{"response":"display-status","pending":3,"last":{"revert-failed":"why"},"#,
                r#""revert_waiting":"why"}"#,
            ),
        );
    }

    #[test]
    fn notification_requests_on_the_wire() {
        for (action, wire) in [
            (NotificationAction::Toggle, r#""toggle""#),
            (NotificationAction::Show, r#""show""#),
            (NotificationAction::Hide, r#""hide""#),
            (NotificationAction::List, r#""list""#),
            (NotificationAction::Clear, r#""clear""#),
            (NotificationAction::Dismiss(7), r#"{"dismiss":7}"#),
        ] {
            round_trip(
                Request::Notifications { action },
                &format!(r#"{{"request":"notifications","action":{wire}}}"#),
            );
        }
        for (action, wire) in [
            (DndAction::On, r#""on""#),
            (DndAction::Off, r#""off""#),
            (DndAction::Toggle, r#""toggle""#),
            (DndAction::Status, r#""status""#),
        ] {
            round_trip(
                Request::DoNotDisturb { action },
                &format!(r#"{{"request":"do-not-disturb","action":{wire}}}"#),
            );
        }
        round_trip(
            Response::DoNotDisturb { on: true },
            r#"{"response":"do-not-disturb","on":true}"#,
        );
        round_trip(
            Response::Notifications {
                available: true,
                do_not_disturb: false,
                notifications: vec![Entry {
                    id: 3,
                    app_name: "a".into(),
                    summary: "s".into(),
                    body: "b".into(),
                    urgency: notification::Urgency::Critical,
                    time: 5,
                    actions: vec![notification::Action {
                        key: "default".into(),
                        label: "Open".into(),
                    }],
                    unread: true,
                }],
            },
            concat!(
                r#"{"response":"notifications","available":true,"do_not_disturb":false,"#,
                r#""notifications":[{"id":3,"app_name":"a","summary":"s","body":"b","#,
                r#""urgency":"critical","time":5,"#,
                r#""actions":[{"key":"default","label":"Open"}],"unread":true}]}"#,
            ),
        );
    }

    #[test]
    fn a_long_list_still_arrives() {
        let long = format!("{}\n", "x".repeat(MAX_LINE as usize * 2));
        let read = read_up_to(long.as_bytes(), MAX_RESPONSE).unwrap().unwrap();
        assert_eq!(read.len(), MAX_LINE as usize * 2);
    }

    #[test]
    fn settings_pages_have_names() {
        for page in SettingsPage::ALL {
            assert_eq!(SettingsPage::from_name(page.name()), Some(page));
            assert_eq!(
                serde_json::to_string(&page).unwrap(),
                format!("\"{}\"", page.name())
            );
        }
        assert_eq!(SettingsPage::from_name("nope"), None);
        // What was the Idle and sleep page is on Power.
        assert_eq!(SettingsPage::from_name("idle"), Some(SettingsPage::Power));
        assert_eq!(SettingsPage::from_name("login"), Some(SettingsPage::Lock));
        assert_eq!(
            serde_json::from_str::<SettingsPage>("\"login\"").unwrap(),
            SettingsPage::Lock
        );
        assert_eq!(
            serde_json::from_str::<SettingsPage>("\"idle\"").unwrap(),
            SettingsPage::Power
        );
    }

    #[test]
    fn modes_are_written_as_niri_reads_them() {
        let mode = display::DisplayMode {
            width: 1280,
            height: 800,
            refresh: 74004,
            preferred: true,
        };
        assert_eq!(mode.to_config(), "1280x800@74.004");
    }

    #[test]
    fn the_client_outwaits_the_shell() {
        for request in [Request::Ping, Request::Reload] {
            assert!(client_patience(&request) > server_patience(&request));
        }
    }

    #[test]
    fn service_responses_on_the_wire() {
        round_trip(
            Response::Unavailable {
                message: "no backlight".into(),
            },
            r#"{"response":"unavailable","message":"no backlight"}"#,
        );
        round_trip(
            Response::PowerProfile {
                active: "balanced".into(),
            },
            r#"{"response":"power-profile","active":"balanced"}"#,
        );
        // The topics sit beside the tag, so that `status --json` is flat.
        round_trip(
            Response::Status(Box::default()),
            concat!(
                r#"{"response":"status","#,
                r#""audio":{"available":false,"volume":0.0,"muted":false,"output_name":null,"#,
                r#""input_present":false,"input_muted":false,"input_volume":0.0,"#,
                r#""input_name":null},"#,
                r#""network":{"available":false,"primary":"none","connected":false,"#,
                r#""connecting":false,"wifi_present":false,"wifi_enabled":false,"#,
                r#""wifi_name":null,"wifi_strength":null},"#,
                r#""bluetooth":{"available":false,"powered":false,"connected_devices":0},"#,
                r#""battery":{"available":false,"level":0.0,"charging":false,"#,
                r#""seconds_to_empty":null,"seconds_to_full":null},"#,
                r#""power_profile":{"available":false,"active":null,"profiles":[]},"#,
                r#""brightness":{"available":false,"level":0.0,"device":null}}"#,
            ),
        );
    }

    #[test]
    fn responses_on_the_wire() {
        round_trip(Response::Ok, r#"{"response":"ok"}"#);
        round_trip(Response::Pong, r#"{"response":"pong"}"#);
        round_trip(
            Response::Version {
                version: "1.2.3".into(),
            },
            r#"{"response":"version","version":"1.2.3"}"#,
        );
        round_trip(
            Response::Bar { visible: false },
            r#"{"response":"bar","visible":false}"#,
        );
        round_trip(
            Response::Error {
                message: "a\nb".into(),
            },
            r#"{"response":"error","message":"a\nb"}"#,
        );
    }

    #[test]
    fn lines_are_split_and_bounded() {
        let mut input: &[u8] = b"one\ntwo\n";
        assert_eq!(read_line(&mut input).unwrap().unwrap(), "one");
        assert_eq!(read_line(&mut input).unwrap().unwrap(), "two");
        assert_eq!(read_line(&mut input).unwrap(), None);

        let long = vec![b'x'; MAX_LINE as usize + 1];
        assert!(read_line(long.as_slice()).is_err());
    }

    #[test]
    fn socket_path_resolution() {
        let os = |s: &str| Some(std::ffi::OsString::from(s));
        assert_eq!(resolve_socket(os("/a"), os("/run")), Some("/a".into()));
        assert_eq!(
            resolve_socket(None, os("/run")),
            Some("/run/halfling.sock".into())
        );
        assert_eq!(resolve_socket(os(""), None), None);
    }

    #[test]
    fn client_talks_to_a_listener() {
        let dir = env::temp_dir().join(format!("halfling-ipc-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("s");
        assert!(matches!(
            send(&socket, &Request::Ping),
            Err(ClientError::NotRunning)
        ));

        let listener = UnixListener::bind(&socket).unwrap();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let line = read_line(BufReader::new(&stream)).unwrap().unwrap();
            assert_eq!(line, r#"{"request":"ping"}"#);
            write_message(&stream, &Response::Pong).unwrap();
        });
        let (response, raw) = send(&socket, &Request::Ping).unwrap();
        server.join().unwrap();
        assert_eq!(response, Response::Pong);
        assert_eq!(raw, r#"{"response":"pong"}"#);

        // The listener is gone but its socket file remains.
        assert!(matches!(
            send(&socket, &Request::Ping),
            Err(ClientError::NotRunning)
        ));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
