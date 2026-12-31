//! Starting the lock screen.
//!
//! Always as a unit of its own, through `systemd-run --user`: the locker must
//! not end with whoever started it, and niri ignores a request to start
//! anything while the session is locked, which is when a dead locker has to be
//! replaced.

use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// halfling's own lock screen, the default `session.lock_command`.
pub const BUILTIN: &str = "halfling-lock";

/// How long killing a lock command may take before the lock screen is started
/// anyway.
const KILL_PATIENCE: Duration = Duration::from_millis(500);

/// Whether `command` is halfling's own lock screen and nothing else.
pub fn is_builtin(command: &str) -> bool {
    command.trim() == BUILTIN
}

/// What the lock command needs of the caller's environment when systemd starts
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

/// Runs the lock command. Returns at once; a failure is only logged, as what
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

/// The arguments that run `command` as `unit` and wait until everything it
/// started has ended, so that a failure is seen and all of it can be killed.
fn watched_arguments(command: &str, unit: &str, set: impl Fn(&str) -> bool) -> Vec<String> {
    let mut arguments = arguments(command, set);
    let own = [
        "--wait".to_owned(),
        format!("--unit={unit}"),
        "--property=ExitType=cgroup".to_owned(),
    ];
    arguments.splice(0..0, own);
    arguments
}

/// Runs a custom lock command. `ended` is called, from another thread, when it
/// and all it started have ended, whenever that is, or if it cannot be started:
/// with what went wrong, or `None`.
pub fn start_watched(
    command: &str,
    unit: &str,
    ended: impl FnOnce(Option<String>) + Send + 'static,
) {
    let mut run = Command::new("systemd-run");
    run.args(watched_arguments(command, unit, |name| {
        std::env::var_os(name).is_some()
    }));
    watch(run, ended);
}

fn watch(mut run: Command, ended: impl FnOnce(Option<String>) + Send + 'static) {
    run.stdin(Stdio::null());
    thread::spawn(move || {
        ended(match run.status() {
            Ok(status) if status.success() => None,
            Ok(status) => Some(format!("ended with {status}")),
            Err(error) => Some(format!("could not be started: {error}")),
        });
    });
}

/// Kills everything in `unit`.
fn kill_arguments(unit: &str) -> [String; 5] {
    [
        "--user".into(),
        "kill".into(),
        "--kill-whom=all".into(),
        "--signal=SIGKILL".into(),
        format!("{unit}.service"),
    ]
}

/// Kills the custom lock command that runs as `unit`, and only then starts
/// halfling's lock screen: never two lockers at once. If the command had
/// locked after all, the compositor keeps the screen locked and halfling's
/// takes it over. Returns at once.
pub fn replace(unit: &str) {
    let mut kill = Command::new("systemctl");
    kill.args(kill_arguments(unit));
    thread::spawn(move || {
        run_briefly(kill, KILL_PATIENCE);
        start(BUILTIN);
    });
}

/// Runs a command, waiting for it no longer than `patience`.
fn run_briefly(mut command: Command, patience: Duration) {
    // A unit that has ended already is not there to be killed.
    let child = command.stdin(Stdio::null()).stderr(Stdio::null()).spawn();
    let mut child = match child {
        Ok(child) => child,
        Err(error) => return log::warn!("cannot stop the lock command: {error}"),
    };
    let since = Instant::now();
    while matches!(child.try_wait(), Ok(None)) {
        if since.elapsed() >= patience {
            let _ = child.kill();
            let _ = child.wait();
            return log::warn!("stopping the lock command takes too long");
        }
        thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn outcome(program: &str, arguments: &[&str]) -> Option<String> {
        let (sender, receiver) = mpsc::channel();
        let mut command = Command::new(program);
        command.args(arguments);
        watch(command, move |why| {
            let _ = sender.send(why);
        });
        receiver.recv_timeout(Duration::from_secs(10)).unwrap()
    }

    #[test]
    fn a_missing_or_failing_command_is_told_and_a_good_one_is_not() {
        let missing = outcome("/nonexistent/halfling-test", &[]).unwrap();
        assert!(missing.starts_with("could not be started"), "{missing}");
        let failed = outcome("sh", &["-c", "exit 1"]).unwrap();
        assert!(failed.starts_with("ended with"), "{failed}");
        assert!(outcome("sh", &["-c", "/nonexistent/halfling-test 2>/dev/null"]).is_some());
        assert_eq!(outcome("sh", &["-c", "exit 0"]), None);
    }

    #[test]
    fn a_stuck_kill_is_not_waited_for() {
        let mut command = Command::new("sleep");
        command.arg("30");
        let since = Instant::now();
        run_briefly(command, Duration::from_millis(100));
        assert!(since.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_custom_command_is_watched_and_can_be_killed_whole() {
        let arguments = watched_arguments("swaylock -f", "lockcmd-1", |_| false);
        assert_eq!(
            arguments,
            [
                "--wait",
                "--unit=lockcmd-1",
                "--property=ExitType=cgroup",
                "--user",
                "--collect",
                "--quiet",
                "--property=KillMode=process",
                "--",
                "sh",
                "-c",
                "swaylock -f"
            ]
        );
        assert_eq!(
            kill_arguments("lockcmd-1"),
            [
                "--user",
                "kill",
                "--kill-whom=all",
                "--signal=SIGKILL",
                "lockcmd-1.service"
            ]
        );
        assert!(is_builtin(" halfling-lock "));
        assert!(!is_builtin("swaylock -f"));
    }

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
