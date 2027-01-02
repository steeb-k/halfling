//! Run as root through `pkexec`, under the polkit action
//! `org.halfling.settings.shell`: makes fish the login shell of the person who
//! ran it. Takes no argument. The only input it reads is `PKEXEC_UID`.

use std::os::unix::fs::MetadataExt;
use std::process::ExitCode;

use halfling_login_helper::shell::{Outcome, Places, run};

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|argument| argument.into_string().unwrap_or_default())
        .collect();
    // Only with the rights that pkexec gives; as anybody else usermod would
    // refuse anyway, and nothing here is to be tried.
    if std::fs::metadata("/proc/self").map(|m| m.uid()).ok() != Some(0) {
        eprintln!("halfling-shell-helper: has to run as root, through pkexec");
        return ExitCode::from(2);
    }
    let uid = std::env::var("PKEXEC_UID").ok();
    match run(uid.as_deref(), &arguments, &Places::system()) {
        Ok(Outcome::Already) => ExitCode::SUCCESS,
        Ok(Outcome::Changed { name, shell }) => {
            eprintln!("halfling-shell-helper: {name} now has {shell}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("halfling-shell-helper: {error}");
            ExitCode::FAILURE
        }
    }
}
