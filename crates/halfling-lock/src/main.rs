//! `halfling-lock`: halfling's lock screen. Run without arguments to lock.
//!
//! The same program, given [`helper::MODE`], is the process that talks to PAM.

mod app;
mod helper;
mod machine;
mod pam;
mod proto;
mod ui;

use std::process::ExitCode;

use halfling_auth::process;

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match arguments.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [helper::MODE, service, user] => {
            logging();
            helper::run(service, user)
        }
        [] => {
            logging();
            process::keep_memory_private();
            // A locker that half works is worse than none: a dead one is
            // started again.
            let report = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |panic| {
                report(panic);
                std::process::abort();
            }));
            app::run()
        }
        ["--version"] => {
            println!("{} {}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("halfling-lock locks the screen and takes no arguments");
            if arguments.iter().any(|a| a == "--help") {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
    }
}

fn logging() {
    env_logger::Builder::from_env(env_logger::Env::new().filter_or("HALFLING_LOG", "info")).init();
}
