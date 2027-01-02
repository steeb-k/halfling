//! Run as root through `pkexec`, under the polkit action
//! `org.halfling.settings.login`. Takes `name=value` arguments for the login
//! screen's settings, and none at all to only ask for the rights. It reads no
//! environment variable, no standard input and no path.

use std::process::ExitCode;

use halfling_login_helper::{parse_all, system_file, write};

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|argument| argument.into_string().unwrap_or_default())
        .collect();
    let settings = match parse_all(&arguments) {
        Ok(settings) => settings,
        Err(error) => {
            eprintln!("halfling-login-helper: {error}");
            return ExitCode::from(2);
        }
    };
    match write(&system_file(), &settings) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("halfling-login-helper: {error}");
            ExitCode::FAILURE
        }
    }
}
