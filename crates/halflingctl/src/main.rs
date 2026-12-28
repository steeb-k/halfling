//! Controls a running halfling, and inspects its config or writes niri's
//! without one.

mod niri;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand, ValueEnum};
use halfling_config::{Loaded, Paths};
use halfling_ipc::state::{NetworkKind, Status};
use halfling_ipc::{
    BarAction, BrightnessAction, ClientError, ProfileAction, Request, Response, VolumeAction,
};

/// Exit code when there is no shell to talk to.
const NOT_RUNNING: u8 = 2;
/// Exit code when what was asked for is missing on this machine.
const UNAVAILABLE: u8 = 3;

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
    /// Read or change the power profile.
    #[command(subcommand)]
    PowerProfile(ProfileCommand),
    /// Inspect the config files; works without the shell.
    #[command(subcommand)]
    Config(ConfigCommand),
    /// Manage niri's config files; works without the shell.
    #[command(subcommand)]
    Niri(niri::NiriCommand),
    /// Stop the shell.
    Quit,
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
enum ConfigCommand {
    /// Print the effective merged config.
    Show,
    /// Validate the files.
    Check,
    /// Print where the layers come from.
    Path,
}

#[derive(Clone, Copy, ValueEnum)]
enum Action {
    Toggle,
    Show,
    Hide,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let request = match cli.command {
        Command::Config(command) => return config(command),
        Command::Niri(command) => return niri::run(command),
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
    let code = match response {
        Response::Error { .. } => ExitCode::FAILURE,
        Response::Unavailable { .. } => ExitCode::from(UNAVAILABLE),
        _ => ExitCode::SUCCESS,
    };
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
        }
    }
    code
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
