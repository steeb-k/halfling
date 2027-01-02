//! Starting the lock screen.
//!
//! Always as a unit of its own, through `systemd-run --user`: the locker must
//! not end with whoever started it, and niri ignores a request to start
//! anything while the session is locked, which is when a dead locker has to be
//! replaced.

use std::process::{Command, Stdio};
use std::thread;

/// halfling's own lock screen.
pub const BUILTIN: &str = "halfling-lock";

/// What the lock screen needs of the caller's environment when systemd starts
/// it, whose own may be older.
const ENVIRONMENT: [&str; 7] = [
    "PATH",
    "WAYLAND_DISPLAY",
    "NIRI_SOCKET",
    "XDG_CACHE_HOME",
    "XDG_CONFIG_HOME",
    "XDG_SESSION_ID",
    "HALFLING_LOG",
];

/// The arguments for `systemd-run` that start `command` as a unit of its own,
/// with those of [`ENVIRONMENT`] that are set.
fn arguments(command: &str, set: impl Fn(&str) -> bool) -> Vec<String> {
    let mut arguments: Vec<String> = [
        "--user",
        "--collect",
        "--quiet",
        // What the command leaves running is not stopped with it.
        "--property=KillMode=process",
    ]
    .map(String::from)
    .to_vec();
    arguments.extend(
        ENVIRONMENT
            .into_iter()
            .filter(|name| set(name))
            .map(|name| format!("--setenv={name}")),
    );
    arguments.extend(["--", "sh", "-c", command].map(String::from));
    arguments
}

/// Runs the lock screen. Returns at once; a failure is only logged, as what
/// counts is whether the lock screen appears.
pub fn start(command: &str) {
    let arguments = arguments(command, |name| std::env::var_os(name).is_some());
    match Command::new("systemd-run")
        .args(arguments)
        .stdin(Stdio::null())
        .spawn()
    {
        Ok(mut child) => {
            thread::spawn(move || match child.wait() {
                Ok(status) if status.success() => {}
                Ok(status) => log::error!("systemd-run ended with {status}"),
                Err(error) => log::error!("systemd-run: {error}"),
            });
        }
        Err(error) => log::error!("cannot start the lock screen: {error}"),
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn the_locker_is_started_in_a_unit_of_its_own() {
        let arguments = super::arguments("halfling-lock", |name| name == "NIRI_SOCKET");
        assert_eq!(
            arguments,
            [
                "--user",
                "--collect",
                "--quiet",
                "--property=KillMode=process",
                "--setenv=NIRI_SOCKET",
                "--",
                "sh",
                "-c",
                "halfling-lock"
            ]
        );
    }
}
