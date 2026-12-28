//! Controls a running halfling, and inspects its config or writes niri's
//! without one.

mod niri;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand, ValueEnum};
use halfling_config::{Loaded, Paths};
use halfling_ipc::{BarAction, ClientError, Request, Response};

/// Exit code when there is no shell to talk to.
const NOT_RUNNING: u8 = 2;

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
    let failed = matches!(response, Response::Error { .. });
    if json {
        println!("{raw}");
    } else {
        match response {
            Response::Ok | Response::Bar { .. } => {}
            Response::Pong => println!("pong"),
            Response::Version { version } => println!("halfling {version}"),
            Response::Error { message } => eprintln!("{message}"),
        }
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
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
