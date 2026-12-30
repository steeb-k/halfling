//! `halfling-greeter`: halfling's login screen. greetd starts it, through
//! `halfling-greeter-session`, inside a niri of its own.

mod app;
mod ui;

use std::process::ExitCode;

use halfling_auth::process;

fn main() -> ExitCode {
    env_logger::Builder::from_env(env_logger::Env::new().filter_or("HALFLING_LOG", "info")).init();
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match arguments.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["--niri-config", to] => app::write_niri_config(to.as_ref()),
        ["--cancel-session"] => app::cancel_session(),
        ["--version"] => {
            println!("{} {}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        [] => {
            process::keep_memory_private();
            // A login screen that half works is worse than none: a dead one is
            // started again.
            let report = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |panic| {
                report(panic);
                std::process::abort();
            }));
            app::run()
        }
        _ => {
            eprintln!("halfling-greeter is started by greetd and takes no arguments");
            ExitCode::FAILURE
        }
    }
}
