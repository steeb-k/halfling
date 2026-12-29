//! Whether an account's password is locked, as after `passwd -l`. A finger or a
//! face must not get into such an account: only [`State::Open`] lets one.
//!
//! "Locked" is what `passwd -S` reports as `L`: the hash in shadow starts with
//! `!` or `*`. An empty password is not locked.
//!
//! The login screen's helper runs as root and reads shadow. The lock screen
//! cannot, and asks `passwd -S` about its own account.

use std::ffi::CStr;
use std::io::Read;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Open,
    Locked,
    /// It cannot be told, which counts as locked.
    Unknown,
}

/// Longest `passwd` may take. Without an answer the account is `Unknown`.
pub const PATIENCE: Duration = Duration::from_secs(5);

/// Where `passwd` is: NixOS's setuid wrapper, then everybody else's place.
/// Never looked up in `PATH`.
const PASSWD: [&str; 2] = ["/run/wrappers/bin/passwd", "/usr/bin/passwd"];

/// What the hash field of a shadow entry says.
pub fn hash_state(hash: &[u8]) -> State {
    match hash.first() {
        Some(b'!' | b'*') => State::Locked,
        _ => State::Open,
    }
}

/// From the shadow database, which only root may read. No entry is `Unknown`.
pub fn shadow_state(user: &CStr) -> State {
    let mut buffer = vec![0u8; 64 * 1024];
    // SAFETY: getspnam_r writes into the buffers given to it, and the hash is
    // looked at before they are dropped.
    unsafe {
        let mut entry: libc::spwd = std::mem::zeroed();
        let mut found: *mut libc::spwd = std::ptr::null_mut();
        let status = libc::getspnam_r(
            user.as_ptr(),
            &mut entry,
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            &mut found,
        );
        let state = if status != 0 || found.is_null() || entry.sp_pwdp.is_null() {
            State::Unknown
        } else {
            hash_state(CStr::from_ptr(entry.sp_pwdp).to_bytes())
        };
        crate::secret::wipe(&mut buffer);
        state
    }
}

/// What `passwd -S` printed about `user`:
/// `name status date min max warn inactive`.
pub fn status_state(user: &str, output: &str) -> State {
    let fields: Vec<&str> = output
        .lines()
        .next()
        .unwrap_or_default()
        .split_whitespace()
        .collect();
    match fields[..] {
        [name, "L", ..] if name == user => State::Locked,
        // Without the dates, shadow was not read: `passwd` then only has the
        // `x` of /etc/passwd, and would call a locked account usable.
        [name, "P" | "NP", _, _, _, _, _] if name == user => State::Open,
        _ => State::Unknown,
    }
}

/// The command that asks about `user`, to be run in the C locale. `None` if
/// there is no `passwd` to run.
pub fn status_command(user: &str) -> Option<[&str; 4]> {
    let program = PASSWD
        .into_iter()
        .find(|path| std::path::Path::new(path).is_file())?;
    Some([program, "-S", "--", user])
}

/// Asks `passwd` about an account of the caller's own, and waits.
pub fn own_state(user: &str) -> State {
    let Some([program, arguments @ ..]) = status_command(user) else {
        return State::Unknown;
    };
    let mut command = Command::new(program);
    command.args(arguments).env("LC_ALL", "C");
    match said(command, PATIENCE) {
        Some(output) => status_state(user, &output),
        None => State::Unknown,
    }
}

/// What `command` prints, if it ends well and in time. It is one line, so the
/// pipe holds it until the command has ended.
fn said(mut command: Command, patience: Duration) -> Option<String> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + patience;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(5)),
            Ok(Some(_)) => return None,
            _ => {
                // Not waited for: it may be stuck where no signal reaches it.
                let _ = child.kill();
                return None;
            }
        }
    }
    let mut output = Vec::new();
    child.stdout.take()?.read_to_end(&mut output).ok()?;
    Some(String::from_utf8_lossy(&output).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of_line(line: &str) -> State {
        hash_state(line.split(':').nth(1).unwrap().as_bytes())
    }

    #[test]
    fn a_shadow_line_is_locked_as_passwd_says() {
        for line in [
            "ada:!$y$j9T$salt$hash:20000:0:99999:7:::",
            "ada:!!:20000::::::",
            "ada:!:20000::::::",
            "ada:*:20000::::::",
            "ada:!*:20000::::::",
            "ada:*LK*:20000::::::",
        ] {
            assert_eq!(of_line(line), State::Locked, "{line}");
        }
        for line in [
            "ada:$y$j9T$salt$hash:20000:0:99999:7:::",
            "ada:$6$sa!lt$ha*sh:20000::::::",
            // No password at all is not a locked one.
            "ada::20000:0:99999:7:::",
        ] {
            assert_eq!(of_line(line), State::Open, "{line}");
        }
    }

    #[test]
    fn what_passwd_prints_is_read() {
        let read = |output| status_state("ada", output);
        assert_eq!(read("ada P 2026-01-01 0 99999 7 -1\n"), State::Open);
        assert_eq!(read("ada NP 2026-01-01 -1 99999 7 -1\n"), State::Open);
        assert_eq!(read("ada P never 0 99999 7 -1"), State::Open);
        assert_eq!(read("ada L 2026-01-01 0 99999 7 -1\n"), State::Locked);
        assert_eq!(read("ada L\n"), State::Locked);
    }

    #[test]
    fn anything_else_does_not_open() {
        for output in [
            "",
            "\n",
            // Without shadow, `x` passes for a password.
            "ada P\n",
            "ada NP\n",
            // Somebody else's.
            "eve P 2026-01-01 0 99999 7 -1\n",
            "ada PS 2026-01-01 0 99999 7 -1\n",
            "passwd: Permission denied.\n",
            "Password locked.\nada P 2026-01-01 0 99999 7 -1\n",
        ] {
            assert_eq!(status_state("ada", output), State::Unknown, "{output:?}");
        }
    }

    #[test]
    fn a_passwd_that_hangs_or_fails_says_nothing() {
        let shell = |script: &str| {
            let mut command = Command::new("sh");
            command.args(["-c", script]);
            command
        };
        let long = Duration::from_secs(20);
        assert_eq!(said(shell("echo hello"), long).as_deref(), Some("hello\n"));
        assert_eq!(said(shell("echo hello; exit 1"), long), None);
        let began = Instant::now();
        let short = Duration::from_millis(50);
        assert_eq!(said(shell("echo hello; exec sleep 30"), short), None);
        assert!(began.elapsed() < long);
    }

    #[test]
    fn an_account_that_is_not_there_is_unknown() {
        assert_eq!(shadow_state(c"halfling-no-such-account"), State::Unknown);
    }
}
