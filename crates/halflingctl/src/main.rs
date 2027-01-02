//! Controls a running halfling, and inspects its config or writes niri's
//! without one.

/// As the standard one, but a reader that has gone (`halflingctl … | head`)
/// ends the program quietly.
macro_rules! println {
    ($($argument:tt)*) => {
        $crate::say(format_args!("{}\n", format_args!($($argument)*)))
    };
}

/// As [`println`], without the new line.
macro_rules! print {
    ($($argument:tt)*) => {
        $crate::say(format_args!($($argument)*))
    };
}

mod displays;
mod gestures;
mod niri;
mod rules;

use std::io::{self, IsTerminal as _, Write as _};
use std::path::PathBuf;
use std::process::{ExitCode, Stdio};

use clap::{Parser, Subcommand, ValueEnum};
use halfling_config::wallpaper::{Fit, parse_color};
use halfling_config::{Loaded, Paths, edit};
use halfling_ipc::state::{NetworkKind, Status};
use halfling_ipc::{
    BarAction, BrightnessAction, ClientError, IdleAction, Page, PowerKey, ProfileAction,
    QuickSettingsAction, Request, Response, SettingsPage, VolumeAction,
    apps::{AppEntry, LauncherAction},
    capture::{
        CaptureAction, CaptureMode, MOST_DELAY, Record, RecordAction, RecordMode, Sound, Take,
    },
    clipboard::{ClipboardAction, ClipboardContent, ClipboardEntry},
    notification::{DndAction, Entry, NotificationAction, Urgency},
    terminal::TerminalRequest,
    wallpaper::{WallpaperAction, WallpaperStatus, WallpaperStep},
};

/// Exit codes: 0 done, 1 failed, 2 usage (clap's own), then these.
/// What was asked for is missing on this machine.
const UNAVAILABLE: u8 = 3;
/// There is no shell to talk to.
const NOT_RUNNING: u8 = 4;

/// The settings application's program.
const SETTINGS: &str = "halfling-settings";

#[derive(Parser)]
#[command(version, about = "Control the halfling desktop shell")]
struct Cli {
    /// Print the shell's raw JSON response.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Check that the shell is answering.
    Ping,
    /// Show the shell's and this tool's versions.
    Version,
    /// Re-read the config now.
    Reload,
    /// Show or hide the bar.
    Bar { action: Action },
    /// Show what the shell knows about audio, network, power and so on.
    Status,
    /// Change the output volume.
    #[command(subcommand)]
    Volume(VolumeCommand),
    /// Control the microphone.
    #[command(subcommand)]
    Mic(MicCommand),
    /// Change the screen brightness.
    #[command(subcommand)]
    Brightness(BrightnessCommand),
    /// What the power button or the suspend key does, as `[power]` says;
    /// niri runs this.
    PowerKey { key: PowerKeyName },
    /// Read or change the power profile.
    #[command(subcommand)]
    PowerProfile(ProfileCommand),
    /// Open or close the quick settings panel.
    #[command(subcommand)]
    QuickSettings(PanelCommand),
    /// The notification list and what is in it.
    #[command(subcommand)]
    Notifications(NotificationCommand),
    /// Do Not Disturb: popups only for critical notifications.
    #[command(subcommand)]
    Dnd(DndCommand),
    /// Open or close the application launcher.
    #[command(subcommand)]
    Launcher(LauncherCommand),
    /// The clipboard history.
    #[command(subcommand)]
    Clipboard(ClipboardCommand),
    /// The applications the launcher lists.
    #[command(subcommand)]
    Apps(AppsCommand),
    /// The desktop background.
    #[command(subcommand)]
    Wallpaper(WallpaperCommand),
    /// The dropdown terminal, which is started if need be.
    #[command(subcommand)]
    Terminal(TerminalCommand),
    /// Take a screenshot or record the screen; without a mode, open the toolbar.
    Capture {
        #[command(subcommand)]
        mode: Option<CaptureCommand>,
    },
    /// Window rules: list and edit them, or choose a window for one.
    #[command(subcommand)]
    Rules(rules::RulesCommand),
    /// Touchpad swipes: what a sideways swipe does in each app.
    #[command(subcommand)]
    Gestures(gestures::GesturesCommand),
    /// Lock the screen.
    Lock,
    /// Keep the machine from locking, blanking or suspending when idle.
    #[command(subcommand)]
    Idle(IdleCommand),
    /// Open the settings application, or raise it; works without the shell.
    /// `settings open [PAGE]` is the same as `settings [PAGE]`.
    Settings { page: Option<SettingsName> },
    /// Show the displays as niri reports them; works without the shell.
    Displays,
    /// Inspect and change the config files; works without the shell.
    #[command(subcommand)]
    Config(ConfigCommand),
    /// Manage niri's config files; works without the shell.
    #[command(subcommand)]
    Niri(niri::NiriCommand),
    /// Stop the shell.
    Quit,
}

#[derive(Clone, Copy, Subcommand)]
enum TerminalCommand {
    /// Slide it down, or away.
    Toggle,
    Show,
    /// Away; what runs in it goes on.
    Hide,
    /// Open a tab running the configured command, and show it.
    NewTab,
    /// Play the slide once.
    Preview,
    /// End it and everything that runs in it.
    Quit,
}

impl From<TerminalCommand> for TerminalRequest {
    fn from(command: TerminalCommand) -> Self {
        match command {
            TerminalCommand::Toggle => Self::Toggle,
            TerminalCommand::Show => Self::Show,
            TerminalCommand::Hide => Self::Hide,
            TerminalCommand::NewTab => Self::NewTab,
            TerminalCommand::Preview => Self::Preview,
            TerminalCommand::Quit => Self::Quit,
        }
    }
}

#[derive(Subcommand)]
enum VolumeCommand {
    /// Raise by `audio.step`, up to `audio.max`, and unmute.
    Up,
    /// Lower by `audio.step`.
    Down,
    /// Toggle mute.
    Mute,
    /// Set to a percentage, up to `audio.max`.
    Set {
        #[arg(value_parser = clap::value_parser!(u32).range(0..=150))]
        percent: u32,
    },
}

#[derive(Subcommand)]
enum MicCommand {
    /// Toggle mute.
    Mute,
}

#[derive(Subcommand)]
enum BrightnessCommand {
    /// Raise by `brightness.step`.
    Up,
    /// Lower by `brightness.step`, not below `brightness.min`.
    Down,
    /// Set to a percentage.
    Set {
        #[arg(value_parser = clap::value_parser!(u32).range(0..=100))]
        percent: u32,
    },
}

#[derive(Subcommand)]
enum ProfileCommand {
    /// Print the active profile.
    Get,
    /// Activate a profile.
    Set { name: String },
    /// Activate the next profile, and print it.
    Cycle,
}

#[derive(Subcommand)]
enum CaptureCommand {
    /// A region, chosen in niri's picker.
    Region(CaptureOptions),
    /// The window in front.
    Window(CaptureOptions),
    /// The focused output.
    Screen(CaptureOptions),
    /// Record the screen to a video file.
    #[command(subcommand)]
    Record(RecordCommand),
}

#[derive(Subcommand)]
enum RecordCommand {
    /// Start recording.
    Start {
        /// The focused output, or a region chosen in the selector.
        target: RecordTarget,
        /// Sound to record with it.
        #[arg(long, default_value = "none")]
        audio: SoundName,
        /// Seconds to wait first.
        #[arg(long, default_value_t = 0, value_parser = clap::value_parser!(u32).range(0..=i64::from(MOST_DELAY)))]
        delay: u32,
        /// Include the pointer.
        #[arg(long)]
        pointer: bool,
        /// Frames per second, 30 or 60; `capture.frame_rate` if not given.
        #[arg(long, value_parser = frame_rate)]
        fps: Option<u32>,
    },
    /// Stop and finish the file, printing its path.
    Stop,
    /// Start a screen recording, or stop the running one.
    Toggle,
    /// Say whether something is being recorded.
    Status,
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum RecordTarget {
    Screen,
    Region,
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum SoundName {
    None,
    Output,
    Mic,
    Both,
}

fn frame_rate(text: &str) -> Result<u32, String> {
    match text.parse() {
        Ok(rate @ (30 | 60)) => Ok(rate),
        _ => Err("30 or 60".into()),
    }
}

impl RecordCommand {
    fn action(self) -> RecordAction {
        match self {
            Self::Start {
                target,
                audio,
                delay,
                pointer,
                fps,
            } => RecordAction::Start(Record {
                mode: match target {
                    RecordTarget::Screen => RecordMode::Screen,
                    RecordTarget::Region => RecordMode::Region,
                },
                audio: match audio {
                    SoundName::None => Sound::None,
                    SoundName::Output => Sound::Output,
                    SoundName::Mic => Sound::Mic,
                    SoundName::Both => Sound::Both,
                },
                delay,
                pointer,
                fps,
            }),
            Self::Stop => RecordAction::Stop,
            Self::Toggle => RecordAction::Toggle,
            Self::Status => RecordAction::Status,
        }
    }
}

#[derive(clap::Args)]
struct CaptureOptions {
    /// Seconds to wait first.
    #[arg(long, default_value_t = 0, value_parser = clap::value_parser!(u32).range(0..=i64::from(MOST_DELAY)))]
    delay: u32,
    /// Include the pointer.
    #[arg(long)]
    pointer: bool,
    /// Do not keep a file, only copy.
    #[arg(long)]
    no_save: bool,
    /// Do not put it on the clipboard (needs niri with halfling's patches).
    #[arg(long)]
    no_copy: bool,
}

impl CaptureCommand {
    fn action(self) -> CaptureAction {
        match self {
            Self::Record(command) => CaptureAction::Record(command.action()),
            screenshot => CaptureAction::Take(screenshot.take()),
        }
    }

    /// Not for [`Self::Record`].
    fn take(self) -> Take {
        let (mode, options) = match self {
            Self::Region(options) => (CaptureMode::Region, options),
            Self::Window(options) => (CaptureMode::Window, options),
            Self::Screen(options) => (CaptureMode::Screen, options),
            Self::Record(_) => unreachable!("handled by `action`"),
        };
        Take {
            mode,
            delay: options.delay,
            pointer: options.pointer,
            save: !options.no_save,
            copy: options.no_copy.then_some(false),
        }
    }
}

#[derive(Subcommand)]
enum NotificationCommand {
    /// Open the list, or close it if it is open.
    Toggle,
    /// Open the list.
    Show,
    /// Close it.
    Hide,
    /// Print what is in it, the latest first.
    List,
    /// Dismiss everything in it.
    Clear,
    /// Dismiss one, by the number `list` shows.
    Dismiss { id: u32 },
}

#[derive(Subcommand)]
enum IdleCommand {
    /// Keep Awake: nothing happens when idle.
    Inhibit,
    /// Act on idleness again.
    Allow,
    /// Print which it is.
    Status,
}

#[derive(Subcommand)]
enum DndCommand {
    On,
    Off,
    Toggle,
    /// Print whether it is on.
    Status,
}

#[derive(Subcommand)]
enum LauncherCommand {
    /// Open it, or close it if it is open.
    Toggle,
    /// Open it.
    Show,
    /// Close it.
    Hide,
}

#[derive(Subcommand)]
enum ClipboardCommand {
    /// Open the picker, or close it if it is open.
    Toggle,
    /// Print what is in the history, one line each: pinned first, then the
    /// latest.
    List,
    /// Print one entry's text, or what kind of thing it is.
    Show { id: u64 },
    /// Put an entry on the clipboard.
    Copy { id: u64 },
    /// Remove an entry.
    Delete { id: u64 },
    /// Keep an entry through trimming and `clear`.
    Pin { id: u64 },
    /// Undo `pin`.
    Unpin { id: u64 },
    /// Remove all that is not pinned.
    Clear,
}

#[derive(Subcommand)]
enum WallpaperCommand {
    /// Show a picture, everywhere or on one output.
    Set {
        path: PathBuf,
        /// A connector name, as `get` prints it.
        #[arg(long)]
        output: Option<String>,
        /// fill, fit, stretch, center or tile.
        #[arg(long, value_parser = fit_name)]
        fit: Option<String>,
        /// Only for the dark style.
        #[arg(long)]
        dark: bool,
    },
    /// No picture, only a color.
    Color {
        /// `#rgb` or `#rrggbb`.
        #[arg(value_parser = color_name)]
        color: String,
    },
    /// Print what each output shows.
    Get,
    /// The next picture in the folder of the one shown.
    Next {
        #[arg(long)]
        output: Option<String>,
    },
    /// The one before it.
    Previous {
        #[arg(long)]
        output: Option<String>,
    },
    /// Any other one in that folder.
    Random {
        #[arg(long)]
        output: Option<String>,
    },
    /// Open the wallpaper browser, or close it.
    Browse,
}

fn fit_name(text: &str) -> Result<String, String> {
    Fit::from_name(text)
        .map(|fit| fit.name().to_owned())
        .ok_or_else(|| Fit::ALL.map(Fit::name).join(", "))
}

fn color_name(text: &str) -> Result<String, String> {
    parse_color(text)
        .map(|_| text.to_owned())
        .ok_or_else(|| "a color is #rgb or #rrggbb".into())
}

impl WallpaperCommand {
    fn action(self) -> std::io::Result<WallpaperAction> {
        let step = |step, output| WallpaperAction::Step { step, output };
        Ok(match self {
            Self::Set {
                path,
                output,
                fit,
                dark,
            } => WallpaperAction::Set {
                // The shell's working directory is not ours.
                path: std::path::absolute(path)?
                    .into_os_string()
                    .into_string()
                    .map_err(|_| std::io::Error::other("the path is not UTF-8"))?,
                output,
                fit,
                dark,
            },
            Self::Color { color } => WallpaperAction::Color(color),
            Self::Get => WallpaperAction::Get,
            Self::Next { output } => step(WallpaperStep::Next, output),
            Self::Previous { output } => step(WallpaperStep::Previous, output),
            Self::Random { output } => step(WallpaperStep::Random, output),
            Self::Browse => WallpaperAction::Browse,
        })
    }
}

/// `wallpaper get` for people: a line per output.
fn wallpaper_lines(status: &WallpaperStatus) -> String {
    if !status.enabled {
        return "the wallpaper is off\n".into();
    }
    let mut text = String::new();
    for shown in &status.outputs {
        let picture = shown.path.as_deref().unwrap_or("no picture");
        let problem = shown
            .problem
            .as_deref()
            .map(|problem| format!(" (not shown: {problem})"))
            .unwrap_or_default();
        text += &format!(
            "{}: {picture}, {}, {}{problem}\n",
            shown.output, shown.fit, shown.color
        );
    }
    text
}

#[derive(Subcommand)]
enum AppsCommand {
    /// Print all of them, in the launcher's order.
    List,
    /// Print what a search finds, the best first.
    Search { query: String },
}

#[derive(Subcommand)]
enum PanelCommand {
    /// Open it, or close it if it is open.
    Toggle,
    /// Open it.
    Show {
        /// Open with this part of it showing.
        #[arg(long)]
        page: Option<PageName>,
    },
    /// Close it.
    Hide,
}

#[derive(Clone, Copy, ValueEnum)]
enum PageName {
    /// The power menu.
    Power,
}

#[derive(Clone, Copy, ValueEnum)]
enum PowerKeyName {
    Power,
    Suspend,
}

#[derive(Clone, Copy, ValueEnum)]
enum SettingsName {
    Displays,
    Appearance,
    Wallpaper,
    Bar,
    Clock,
    Notifications,
    Launcher,
    Clipboard,
    Capture,
    Rules,
    Gestures,
    Terminal,
    /// The old name of Power.
    #[value(hide = true)]
    Idle,
    Windows,
    Shortcuts,
    Keyboard,
    Mouse,
    Sound,
    Lock,
    Login,
    About,
    Network,
    Bluetooth,
    Power,
}

impl From<SettingsName> for SettingsPage {
    fn from(name: SettingsName) -> Self {
        match name {
            SettingsName::Displays => Self::Displays,
            SettingsName::Appearance => Self::Appearance,
            SettingsName::Wallpaper => Self::Wallpaper,
            SettingsName::Bar => Self::Bar,
            SettingsName::Clock => Self::Clock,
            SettingsName::Notifications => Self::Notifications,
            SettingsName::Launcher => Self::Launcher,
            SettingsName::Clipboard => Self::Clipboard,
            SettingsName::Capture => Self::Capture,
            SettingsName::Rules => Self::Rules,
            SettingsName::Gestures => Self::Gestures,
            SettingsName::Terminal => Self::Terminal,
            SettingsName::Idle => Self::Power,
            SettingsName::Windows => Self::Windows,
            SettingsName::Shortcuts => Self::Shortcuts,
            SettingsName::Keyboard => Self::Keyboard,
            SettingsName::Mouse => Self::Mouse,
            SettingsName::Sound => Self::Sound,
            SettingsName::Lock => Self::Lock,
            SettingsName::Login => Self::Login,
            SettingsName::About => Self::About,
            SettingsName::Network => Self::Network,
            SettingsName::Bluetooth => Self::Bluetooth,
            SettingsName::Power => Self::Power,
        }
    }
}

#[derive(Subcommand)]
enum ConfigCommand {
    /// Print the effective merged config.
    Show,
    /// Validate the files.
    Check,
    /// Print where the layers come from.
    Path,
    /// Set one key in the user file, keeping its comments and layout.
    Set {
        /// A dotted TOML key, such as appearance.color_scheme.
        key: String,
        /// A TOML value, or plain text.
        #[arg(allow_hyphen_values = true)]
        value: String,
    },
    /// Remove one key from the user file.
    Unset { key: String },
}

#[derive(Clone, Copy, ValueEnum)]
enum Action {
    Toggle,
    Show,
    Hide,
}

/// `settings open [PAGE]` reads as `settings [PAGE]`.
fn without_open(mut arguments: Vec<std::ffi::OsString>) -> Vec<std::ffi::OsString> {
    if let Some(at) = arguments.iter().position(|word| word == "settings")
        && arguments.get(at + 1).is_some_and(|word| word == "open")
    {
        arguments.remove(at + 1);
    }
    arguments
}

/// What a shell reports for a program ended by a closed pipe.
const CLOSED_PIPE: i32 = 141;

fn say(text: std::fmt::Arguments<'_>) {
    match io::stdout().write_fmt(text) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => {
            std::process::exit(CLOSED_PIPE);
        }
        Err(error) => {
            eprintln!("halflingctl: cannot write: {error}");
            std::process::exit(1);
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse_from(without_open(std::env::args_os().collect()));
    let request = match cli.command {
        Command::Config(command) => return config(command),
        Command::Niri(command) => return niri::run(command),
        Command::Settings { page } => return settings(page.map(Into::into)),
        Command::Displays => return displays::run(cli.json),
        Command::Rules(command) => return rules::run(command, cli.json),
        Command::Gestures(command) => return gestures::run(command, cli.json),
        Command::Terminal(command) => return terminal(command.into(), cli.json),
        Command::Ping => Request::Ping,
        Command::Version => Request::Version,
        Command::Reload => Request::Reload,
        Command::Bar { action } => Request::Bar {
            action: match action {
                Action::Toggle => BarAction::Toggle,
                Action::Show => BarAction::Show,
                Action::Hide => BarAction::Hide,
            },
        },
        Command::Quit => Request::Quit,
        Command::Lock => Request::Lock,
        Command::Idle(command) => Request::Idle {
            action: match command {
                IdleCommand::Inhibit => IdleAction::Inhibit,
                IdleCommand::Allow => IdleAction::Allow,
                IdleCommand::Status => IdleAction::Status,
            },
        },
        Command::Launcher(command) => Request::Launcher {
            action: match command {
                LauncherCommand::Toggle => LauncherAction::Toggle,
                LauncherCommand::Show => LauncherAction::Show,
                LauncherCommand::Hide => LauncherAction::Hide,
            },
        },
        Command::Clipboard(command) => Request::Clipboard {
            action: match command {
                ClipboardCommand::Toggle => ClipboardAction::Toggle,
                ClipboardCommand::List => ClipboardAction::List,
                ClipboardCommand::Show { id } => ClipboardAction::Show(id),
                ClipboardCommand::Copy { id } => ClipboardAction::Copy(id),
                ClipboardCommand::Delete { id } => ClipboardAction::Delete(id),
                ClipboardCommand::Pin { id } => ClipboardAction::Pin(id),
                ClipboardCommand::Unpin { id } => ClipboardAction::Unpin(id),
                ClipboardCommand::Clear => ClipboardAction::Clear,
            },
        },
        Command::Capture { mode } => Request::Capture {
            action: match mode {
                Some(mode) => mode.action(),
                None => CaptureAction::Toolbar,
            },
        },
        Command::Wallpaper(command) => match command.action() {
            Ok(action) => Request::Wallpaper { action },
            Err(error) => {
                eprintln!("halflingctl: {error}");
                return ExitCode::FAILURE;
            }
        },
        Command::Apps(command) => Request::Apps {
            query: match command {
                AppsCommand::List => None,
                AppsCommand::Search { query } => Some(query),
            },
        },
        Command::Notifications(command) => Request::Notifications {
            action: match command {
                NotificationCommand::Toggle => NotificationAction::Toggle,
                NotificationCommand::Show => NotificationAction::Show,
                NotificationCommand::Hide => NotificationAction::Hide,
                NotificationCommand::List => NotificationAction::List,
                NotificationCommand::Clear => NotificationAction::Clear,
                NotificationCommand::Dismiss { id } => NotificationAction::Dismiss(id),
            },
        },
        Command::Dnd(command) => Request::DoNotDisturb {
            action: match command {
                DndCommand::On => DndAction::On,
                DndCommand::Off => DndAction::Off,
                DndCommand::Toggle => DndAction::Toggle,
                DndCommand::Status => DndAction::Status,
            },
        },
        Command::QuickSettings(command) => Request::QuickSettings {
            action: match command {
                PanelCommand::Toggle => QuickSettingsAction::Toggle,
                PanelCommand::Show { page } => QuickSettingsAction::Show {
                    page: page.map(|PageName::Power| Page::Power),
                },
                PanelCommand::Hide => QuickSettingsAction::Hide,
            },
        },
        Command::Status => Request::Status,
        Command::Volume(command) => Request::Volume {
            action: match command {
                VolumeCommand::Up => VolumeAction::Up,
                VolumeCommand::Down => VolumeAction::Down,
                VolumeCommand::Mute => VolumeAction::Mute,
                VolumeCommand::Set { percent } => VolumeAction::Set(percent),
            },
        },
        Command::Mic(MicCommand::Mute) => Request::MicMute,
        Command::Brightness(command) => Request::Brightness {
            action: match command {
                BrightnessCommand::Up => BrightnessAction::Up,
                BrightnessCommand::Down => BrightnessAction::Down,
                BrightnessCommand::Set { percent } => BrightnessAction::Set(percent),
            },
        },
        Command::PowerKey { key } => Request::PowerKey {
            key: match key {
                PowerKeyName::Power => PowerKey::Power,
                PowerKeyName::Suspend => PowerKey::Suspend,
            },
        },
        Command::PowerProfile(command) => Request::PowerProfile {
            action: match command {
                ProfileCommand::Get => ProfileAction::Get,
                ProfileCommand::Set { name } => ProfileAction::Set(name),
                ProfileCommand::Cycle => ProfileAction::Cycle,
            },
        },
    };
    if request == Request::Version && !cli.json {
        println!("halflingctl {}", env!("CARGO_PKG_VERSION"));
    }
    send(&request, cli.json)
}

/// The shell is asked first, as it has niri start the application with the
/// session's environment. Without one, it is started from here.
fn settings(page: Option<SettingsPage>) -> ExitCode {
    if let Some(socket) = halfling_ipc::socket_path() {
        match halfling_ipc::send(&socket, &Request::Settings { page }) {
            Ok((Response::Ok, _)) => return ExitCode::SUCCESS,
            // As while the session is locked: not to be gone around.
            Ok((Response::Error { message }, _)) => {
                eprintln!("{message}");
                return ExitCode::FAILURE;
            }
            _ => {}
        }
    }
    if std::env::var_os("WAYLAND_DISPLAY").is_none() {
        eprintln!("halflingctl: WAYLAND_DISPLAY is not set and there is no shell to ask");
        return ExitCode::from(UNAVAILABLE);
    }
    // Installed beside this program; else whatever `PATH` has.
    let program = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.join(SETTINGS)))
        .filter(|path| path.is_file())
        .unwrap_or_else(|| SETTINGS.into());
    let spawned = std::process::Command::new(program)
        .args(page.map(SettingsPage::name))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    match spawned {
        Ok(_) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("halflingctl: cannot start {SETTINGS}: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Talks to `halfling-terminal` itself; the shell has no part.
fn terminal(request: TerminalRequest, json: bool) -> ExitCode {
    let Some(socket) = halfling_ipc::terminal::socket_path() else {
        eprintln!("halflingctl: XDG_RUNTIME_DIR is not set");
        return ExitCode::FAILURE;
    };
    let start = || {
        // Turned off, it is not started only to be told so.
        if !halfling_config::load(&Paths::from_env())
            .config
            .terminal
            .enabled
        {
            return Err("the dropdown terminal is turned off in Settings".to_owned());
        }
        halfling_ipc::terminal::start_unit()
    };
    match halfling_ipc::terminal::send(&socket, request, start) {
        Ok(response) => {
            if json {
                println!("{}", serde_json::to_string(&response).unwrap_or_default());
            } else if let Response::Error { message } | Response::Unavailable { message } =
                &response
            {
                eprintln!("{message}");
            }
            ExitCode::from(exit_code(&response))
        }
        Err(error) => {
            eprintln!("halflingctl: {error}");
            ExitCode::from(NOT_RUNNING)
        }
    }
}

fn send(request: &Request, json: bool) -> ExitCode {
    let Some(socket) = halfling_ipc::socket_path() else {
        eprintln!("halflingctl: XDG_RUNTIME_DIR is not set");
        return ExitCode::FAILURE;
    };
    let (response, raw) = match halfling_ipc::send(&socket, request) {
        Ok(answer) => answer,
        Err(error @ ClientError::NotRunning) => {
            eprintln!("{error}");
            return ExitCode::from(NOT_RUNNING);
        }
        Err(error) => {
            eprintln!("halflingctl: {error}");
            return ExitCode::FAILURE;
        }
    };
    let code = ExitCode::from(exit_code(&response));
    // Setting a profile by name has nothing new to say.
    let quiet = matches!(
        request,
        Request::PowerProfile {
            action: ProfileAction::Set(_)
        }
    );
    if json {
        println!("{raw}");
    } else {
        match response {
            Response::Ok | Response::Bar { .. } => {}
            Response::Pong => println!("pong"),
            Response::Version { version } => println!("halfling {version}"),
            Response::Error { message } | Response::Unavailable { message } => {
                eprintln!("{message}");
            }
            Response::Status(status) => print!("{}", describe(&status)),
            Response::PowerProfile { active } if !quiet => println!("{active}"),
            Response::PowerProfile { .. } => {}
            // No command asks for these yet.
            Response::DisplayPending { .. } | Response::DisplayStatus { .. } => println!("{raw}"),
            Response::Notifications {
                available,
                notifications,
                ..
            } => {
                if !available {
                    eprintln!("another notification server is running");
                }
                print!("{}", list(&notifications));
            }
            Response::DoNotDisturb { on } => println!("{}", if on { "on" } else { "off" }),
            Response::Idle { inhibited } => {
                println!("{}", if inhibited { "inhibited" } else { "allowed" });
            }
            Response::Apps { apps } => print!("{}", applications(&apps)),
            Response::Recording(recording) => println!("{}", recording_line(&recording)),
            Response::Wallpaper(status) => print!("{}", wallpaper_lines(&status)),
            Response::WallpaperSet { path } => println!("{path}"),
            Response::Picked { window } => match window {
                Some(window) => println!("window {window}"),
                None => {
                    eprintln!("no window was chosen");
                    return ExitCode::FAILURE;
                }
            },
            // Nothing to say when no file was kept.
            Response::Captured { path } => {
                if let Some(path) = path {
                    println!("{path}");
                }
            }
            Response::Clipboard { enabled, entries } => {
                if !enabled {
                    eprintln!("the clipboard history is off");
                }
                print!("{}", history(&entries));
            }
            Response::ClipboardEntry(entry) => {
                print!("{}", shown(&entry, std::io::stdout().is_terminal()));
                if entry.truncated {
                    eprintln!("the text was cut short");
                }
            }
        }
    }
    code
}

fn exit_code(response: &Response) -> u8 {
    match response {
        Response::Error { .. } => 1,
        Response::Unavailable { .. } => UNAVAILABLE,
        _ => 0,
    }
}

/// `capture record status` for people; the file, once there is one.
fn recording_line(recording: &halfling_ipc::capture::Recording) -> String {
    if let ("saved", Some(path)) = (recording.state.as_str(), &recording.path) {
        return path.clone();
    }
    let Some(what) = &recording.what else {
        return "not recording".into();
    };
    let (minutes, seconds) = (recording.seconds / 60, recording.seconds % 60);
    format!("{} {what} {minutes}:{seconds:02}", recording.state)
}

/// `notifications list` for people.
fn list(entries: &[Entry]) -> String {
    let mut text = String::new();
    for entry in entries {
        let critical = if entry.urgency == Urgency::Critical {
            " (critical)"
        } else {
            ""
        };
        let app = if entry.app_name.is_empty() {
            "unnamed"
        } else {
            &entry.app_name
        };
        text += &format!("{}  {app}: {}{critical}\n", entry.id, entry.summary);
        if !entry.body.is_empty() {
            text += &format!("    {}\n", entry.body.replace('\n', " "));
        }
    }
    text
}

fn size_of(bytes: u64, dimensions: Option<(u32, u32)>) -> String {
    match dimensions {
        Some((width, height)) => format!("{width}x{height}, {bytes} bytes"),
        None => format!("{bytes} bytes"),
    }
}

/// `clipboard list` for people: a line each, id, a `*` if pinned, and the start
/// of it. What was copied cannot add lines or control the terminal.
fn history(entries: &[ClipboardEntry]) -> String {
    let mut text = String::new();
    for entry in entries {
        let pinned = if entry.pinned { "*" } else { "" };
        let preview = if entry.kind == "image" {
            format!("[image {}]", size_of(entry.bytes, entry.dimensions))
        } else {
            entry.preview.replace(char::is_control, " ")
        };
        text += &format!("{}{pinned}\t{preview}\n", entry.id);
    }
    text
}

/// `clipboard show`. To a pipe the text goes as it is; a terminal is not given
/// what could steer it.
fn shown(entry: &ClipboardContent, terminal: bool) -> String {
    match &entry.text {
        Some(text) if terminal => {
            let mut clean = text.replace(
                |c: char| c.is_control() && c != '\n' && c != '\t',
                "\u{fffd}",
            );
            if !clean.ends_with('\n') {
                clean.push('\n');
            }
            clean
        }
        Some(text) => text.clone(),
        None => format!(
            "[{} {}, {}]\n",
            entry.kind,
            entry.types.join(" "),
            size_of(entry.bytes, entry.dimensions)
        ),
    }
}

/// `apps list` and `apps search` for people: a line each, id and name. What a
/// desktop file says cannot add lines or control the terminal.
fn applications(apps: &[AppEntry]) -> String {
    let clean = |text: &str| text.replace(char::is_control, " ");
    let mut out = String::new();
    for app in apps {
        out += &format!("{}\t{}\n", clean(&app.id), clean(&app.name));
    }
    out
}

/// `status` for people; `--json` has every field.
fn describe(status: &Status) -> String {
    let percent = |level: f64| format!("{}%", (level * 100.0).round());
    let muted = |muted: bool| if muted { ", muted" } else { "" };
    let on = |on: bool| if on { "on" } else { "off" };
    let unavailable = || "unavailable".to_owned();

    let audio = &status.audio;
    let output = if audio.available {
        let name = audio.output_name.as_deref().unwrap_or("unnamed");
        format!("{}{} ({name})", percent(audio.volume), muted(audio.muted))
    } else {
        unavailable()
    };
    let input = match (audio.input_present, audio.input_muted) {
        (false, _) => unavailable(),
        (true, true) => "muted".into(),
        (true, false) => "on".into(),
    };

    let network = &status.network;
    let link = if network.available {
        let kind = match network.primary {
            NetworkKind::Wired => "wired",
            NetworkKind::Wifi => "wifi",
            NetworkKind::None => "no connection",
        };
        let state = match (network.connected, network.connecting) {
            (true, _) => "connected",
            (false, true) => "connecting",
            (false, false) => "disconnected",
        };
        let mut text = format!("{state}, {kind}");
        if let Some(name) = &network.wifi_name {
            text += &format!(" ({name}, {}%)", network.wifi_strength.unwrap_or(0));
        }
        if network.wifi_present {
            text += &format!(", Wi-Fi {}", on(network.wifi_enabled));
        }
        text
    } else {
        unavailable()
    };

    let bluetooth = &status.bluetooth;
    let bluetooth = if bluetooth.available {
        format!(
            "{}, {} connected",
            on(bluetooth.powered),
            bluetooth.connected_devices
        )
    } else {
        unavailable()
    };

    let battery = &status.battery;
    let battery = if battery.available {
        let charging = if battery.charging { ", charging" } else { "" };
        format!("{}{charging}", percent(battery.level))
    } else {
        unavailable()
    };

    let profile = &status.power_profile;
    let profile = match &profile.active {
        Some(active) if profile.available => {
            format!("{active} (of {})", profile.profiles.join(", "))
        }
        _ => unavailable(),
    };

    let backlight = &status.brightness;
    let backlight = if backlight.available {
        let device = backlight.device.as_deref().unwrap_or("unnamed");
        format!("{} ({device})", percent(backlight.level))
    } else {
        unavailable()
    };

    format!(
        "volume:        {output}\n\
         microphone:    {input}\n\
         network:       {link}\n\
         bluetooth:     {bluetooth}\n\
         battery:       {battery}\n\
         power profile: {profile}\n\
         brightness:    {backlight}\n"
    )
}

fn config(command: ConfigCommand) -> ExitCode {
    let paths = Paths::from_env();
    match command {
        ConfigCommand::Set { key, value } => edited(edit::set(&paths, &key, &value)),
        ConfigCommand::Unset { key } => edited(edit::unset(&paths, &key)),
        ConfigCommand::Path => {
            let describe = |path: Option<PathBuf>| match path {
                Some(path) if path.exists() => path.display().to_string(),
                Some(path) => format!("{} (missing)", path.display()),
                None => "none (HOME is not set)".into(),
            };
            println!("default: built in");
            println!("system:  {}", describe(Some(paths.system)));
            println!("user:    {}", describe(paths.user));
            ExitCode::SUCCESS
        }
        ConfigCommand::Show => {
            let loaded = halfling_config::load(&paths);
            let status = report(&loaded);
            print!("{}", loaded.config.to_toml());
            status
        }
        ConfigCommand::Check => {
            let loaded = halfling_config::load(&paths);
            let status = report(&loaded);
            if loaded.errors.is_empty() {
                println!("config ok");
            }
            status
        }
    }
}

/// A refused or failed change leaves the file as it was.
fn edited(result: Result<edit::Change, edit::EditError>) -> ExitCode {
    match result {
        Ok(_) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("halflingctl: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Prints problems to stderr. Fails if any file was rejected.
pub(crate) fn report(loaded: &Loaded) -> ExitCode {
    for warning in &loaded.warnings {
        eprintln!("warning: {warning}");
    }
    for error in &loaded.errors {
        eprintln!("error: {error}");
    }
    if loaded.errors.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_settings_page_can_be_asked_for_both_ways() {
        for page in SettingsPage::ALL {
            for words in [
                vec!["halflingctl", "settings", page.name()],
                vec!["halflingctl", "settings", "open", page.name()],
            ] {
                let cli = Cli::parse_from(without_open(words.iter().map(Into::into).collect()));
                let Command::Settings { page: asked } = cli.command else {
                    panic!("not settings");
                };
                assert_eq!(asked.map(SettingsPage::from), Some(page));
            }
        }
    }

    #[test]
    fn copied_text_cannot_steer_a_terminal_or_forge_lines() {
        let entry = ClipboardEntry {
            id: 4,
            pinned: true,
            kind: "text".into(),
            preview: "a\x1b]0;x\x07\tb".into(),
            bytes: 9,
            dimensions: None,
        };
        let image = ClipboardEntry {
            id: 5,
            pinned: false,
            kind: "image".into(),
            preview: String::new(),
            dimensions: Some((640, 480)),
            ..entry.clone()
        };
        assert_eq!(
            history(&[entry, image]),
            "4*\ta ]0;x  b\n5\t[image 640x480, 9 bytes]\n"
        );
        let mut content = ClipboardContent {
            id: 4,
            kind: "text".into(),
            types: vec!["text/plain;charset=utf-8".into()],
            text: Some("one\n\x1b[2Jtwo".into()),
            truncated: false,
            bytes: 9,
            dimensions: None,
        };
        // To a pipe, as it is.
        assert_eq!(shown(&content, false), "one\n\x1b[2Jtwo");
        assert_eq!(shown(&content, true), "one\n\u{fffd}[2Jtwo\n");
        content.text = None;
        assert!(shown(&content, true).starts_with("[text text/plain"));
    }

    #[test]
    fn each_outcome_has_its_exit_code() {
        let message = String::new;
        assert_eq!(exit_code(&Response::Ok), 0);
        assert_eq!(exit_code(&Response::Error { message: message() }), 1);
        assert_eq!(exit_code(&Response::Unavailable { message: message() }), 3);
        assert_eq!(NOT_RUNNING, 4);
        // Usage errors are clap's.
        let usage = Cli::try_parse_from(["halflingctl", "nonsense"])
            .err()
            .unwrap();
        assert_eq!(usage.exit_code(), 2);
    }

    #[test]
    fn wallpaper_commands_parse() {
        let action = |line: &[&str]| {
            let words = ["halflingctl", "wallpaper"].iter().chain(line);
            match Cli::try_parse_from(words).map(|cli| cli.command) {
                Ok(Command::Wallpaper(command)) => Some(command.action().unwrap()),
                _ => None,
            }
        };
        assert_eq!(
            action(&[
                "set", "/a.png", "--output", "DP-1", "--fit", "tile", "--dark"
            ]),
            Some(WallpaperAction::Set {
                path: "/a.png".into(),
                output: Some("DP-1".into()),
                fit: Some("tile".into()),
                dark: true,
            })
        );
        // A relative path is made absolute before it is sent.
        let Some(WallpaperAction::Set { path, .. }) = action(&["set", "a.png"]) else {
            panic!("set was not parsed");
        };
        assert!(path.starts_with('/') && path.ends_with("/a.png"), "{path}");
        assert_eq!(
            action(&["color", "#123"]),
            Some(WallpaperAction::Color("#123".into()))
        );
        assert_eq!(action(&["get"]), Some(WallpaperAction::Get));
        assert_eq!(action(&["browse"]), Some(WallpaperAction::Browse));
        for (name, step) in [
            ("next", WallpaperStep::Next),
            ("previous", WallpaperStep::Previous),
            ("random", WallpaperStep::Random),
        ] {
            assert_eq!(
                action(&[name]),
                Some(WallpaperAction::Step { step, output: None })
            );
        }
        for bad in [
            &["set"][..],
            &["set", "/a", "--fit", "cover"],
            &["color", "red"],
            &["color"],
        ] {
            assert_eq!(action(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn the_commands_parse() {
        for line in [
            "halflingctl lock",
            "halflingctl idle inhibit",
            "halflingctl idle allow",
            "halflingctl idle status",
            "halflingctl settings idle",
            "halflingctl quick-settings toggle",
            "halflingctl quick-settings show --page power",
            "halflingctl quick-settings hide",
            "halflingctl settings",
            "halflingctl settings bar",
            "halflingctl displays --json",
            "halflingctl config set appearance.color_scheme dark",
            "halflingctl config set niri.layout.gaps -1",
            "halflingctl config unset appearance.color_scheme",
            "halflingctl settings notifications",
            "halflingctl notifications toggle",
            "halflingctl notifications list --json",
            "halflingctl notifications clear",
            "halflingctl notifications dismiss 3",
            "halflingctl dnd status",
            "halflingctl launcher toggle",
            "halflingctl launcher show",
            "halflingctl launcher hide",
            "halflingctl apps list --json",
            "halflingctl apps search fil",
            "halflingctl settings launcher",
        ] {
            Cli::try_parse_from(line.split(' ')).unwrap_or_else(|error| panic!("{line}: {error}"));
        }
    }

    #[test]
    fn terminal_commands() {
        for (word, request) in [
            ("toggle", TerminalRequest::Toggle),
            ("show", TerminalRequest::Show),
            ("hide", TerminalRequest::Hide),
            ("new-tab", TerminalRequest::NewTab),
            ("preview", TerminalRequest::Preview),
            ("quit", TerminalRequest::Quit),
        ] {
            let cli = Cli::try_parse_from(["x", "terminal", word]).unwrap();
            let Command::Terminal(command) = cli.command else {
                panic!("{word}");
            };
            assert_eq!(TerminalRequest::from(command), request);
        }
        // There is no way to hand it anything to run or to type.
        for refused in [
            &["x", "terminal"][..],
            &["x", "terminal", "run", "sh"],
            &["x", "terminal", "new-tab", "sh"],
            &["x", "terminal", "new-tab", "--command", "sh"],
            &["x", "terminal", "toggle", "text"],
        ] {
            assert!(Cli::try_parse_from(refused).is_err(), "{refused:?}");
        }
        assert!(Cli::try_parse_from(["x", "settings", "terminal"]).is_ok());
    }

    #[test]
    fn capture_options_become_a_take() {
        let take = |words: &[&str]| {
            let cli = Cli::try_parse_from(words).ok()?;
            match cli.command {
                Command::Capture { mode: Some(mode) } => Some(mode.take()),
                _ => None,
            }
        };
        let screen = take(&["x", "capture", "screen"]).unwrap();
        assert_eq!(
            (screen.mode, screen.delay, screen.pointer, screen.save),
            (CaptureMode::Screen, 0, false, true)
        );
        let region = take(&[
            "x",
            "capture",
            "region",
            "--delay",
            "5",
            "--pointer",
            "--no-save",
        ]);
        let region = region.unwrap();
        assert_eq!(
            (region.delay, region.pointer, region.save),
            (5, true, false)
        );
        assert_eq!(region.copy, None);
        let uncopied = take(&["x", "capture", "screen", "--no-copy"]).unwrap();
        assert_eq!((uncopied.save, uncopied.copy), (true, Some(false)));
        assert!(Cli::try_parse_from(["x", "capture"]).is_ok());
        assert!(take(&["x", "capture", "window", "--delay", "61"]).is_none());

        let action = |args: &[&str]| match Cli::try_parse_from(args).ok()?.command {
            Command::Capture { mode: Some(mode) } => Some(mode.action()),
            _ => None,
        };
        assert_eq!(
            action(&[
                "x",
                "capture",
                "record",
                "start",
                "region",
                "--audio",
                "both",
                "--fps",
                "60",
                "--delay",
                "3",
                "--pointer"
            ]),
            Some(CaptureAction::Record(RecordAction::Start(Record {
                mode: RecordMode::Region,
                audio: Sound::Both,
                delay: 3,
                pointer: true,
                fps: Some(60),
            })))
        );
        assert_eq!(
            action(&["x", "capture", "record", "start", "screen"]),
            Some(CaptureAction::Record(
                RecordAction::Start(Record::default())
            ))
        );
        assert_eq!(
            action(&["x", "capture", "record", "stop"]),
            Some(CaptureAction::Record(RecordAction::Stop))
        );
        for bad in [
            &["x", "capture", "record", "start", "window"][..],
            &["x", "capture", "record", "start", "screen", "--fps", "45"],
            &["x", "capture", "record", "start"],
        ] {
            assert!(action(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn notifications_are_listed() {
        let entry = Entry {
            id: 4,
            app_name: "mail".into(),
            summary: "Hello".into(),
            body: "one\ntwo".into(),
            urgency: Urgency::Critical,
            time: 0,
            actions: Vec::new(),
            unread: true,
        };
        assert_eq!(list(&[entry]), "4  mail: Hello (critical)\n    one two\n");
        assert_eq!(list(&[]), "");
    }

    #[test]
    fn applications_are_listed_a_line_each() {
        let app = AppEntry {
            id: "a.desktop".into(),
            name: "A\n\u{1b}[31mB".into(),
            description: None,
            terminal: false,
            actions: Vec::new(),
        };
        assert_eq!(applications(&[app]), "a.desktop\tA  [31mB\n");
    }

    #[test]
    fn status_says_what_is_missing() {
        let mut status = Status::default();
        status.audio.available = true;
        status.audio.volume = 0.4;
        status.audio.muted = true;
        status.network.available = true;
        status.network.connected = true;
        status.network.primary = NetworkKind::Wired;
        let text = describe(&status);
        assert!(
            text.contains("volume:        40%, muted (unnamed)\n"),
            "{text}"
        );
        assert!(text.contains("network:       connected, wired\n"), "{text}");
        for topic in ["microphone:", "bluetooth:", "battery:", "brightness:"] {
            let line = text.lines().find(|line| line.starts_with(topic)).unwrap();
            assert!(line.ends_with("unavailable"), "{line}");
        }
    }
}
