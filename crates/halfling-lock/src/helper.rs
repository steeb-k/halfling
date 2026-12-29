//! Both ends of a helper: one process for one PAM transaction, so that a module
//! that blocks can be cancelled by killing it.

use std::ffi::{CStr, CString};
use std::fs::{File, OpenOptions};
use std::io::{self, BufReader};
use std::mem::ManuallyDrop;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::process::CommandExt;
use std::process::{ChildStdin, Command, ExitCode, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;

use crate::pam;
use crate::proto::{self, FromHelper};
use halfling_auth::account::{self, State};
use halfling_auth::process;
use halfling_auth::secret::Secret;
use halfling_lockinfo::pam_service;

/// The first argument of the helper mode.
pub const MODE: &str = "--pam-helper";

/// The helper: talks on stdin and stdout, and exits when PAM has answered.
pub fn run(service: &str, user_name: &str) -> ExitCode {
    process::keep_memory_private();
    // Its own name, so that `pkill halfling-lock` means the lock screen.
    // SAFETY: a NUL-terminated string of under 16 bytes.
    unsafe { libc::prctl(libc::PR_SET_NAME, c"halfling-pam".as_ptr()) };
    // SAFETY: plain system calls on this process, before any thread exists. The
    // signals are the locker's, and `pkill halfling-lock` matches helpers too.
    let out = unsafe {
        libc::signal(libc::SIGUSR1, libc::SIG_IGN);
        libc::signal(libc::SIGUSR2, libc::SIG_IGN);
        // No controlling terminal for a module to read from or write to.
        libc::setsid();
        libc::fcntl(1, libc::F_DUPFD_CLOEXEC, 3)
    };
    if out < 0 {
        return ExitCode::FAILURE;
    }
    // SAFETY: `out` was just made and nothing else owns it.
    let mut to_locker = unsafe { File::from_raw_fd(out) };
    // A module that prints must not write into the protocol.
    let Ok(null) = OpenOptions::new().write(true).open("/dev/null") else {
        return ExitCode::FAILURE;
    };
    // SAFETY: both descriptors are open.
    if unsafe { libc::dup2(null.as_raw_fd(), 1) } < 0 {
        return ExitCode::FAILURE;
    }
    // Not `io::stdin`, which would keep a copy of the password in its buffer.
    // SAFETY: descriptor 0 is the pipe; it is left open.
    let mut from_locker = ManuallyDrop::new(unsafe { File::from_raw_fd(0) });
    let (Ok(service), Ok(user)) = (CString::new(service), CString::new(user_name)) else {
        return ExitCode::FAILURE;
    };
    let mut channel = pam::Channel {
        from_locker: &mut *from_locker,
        to_locker: &mut to_locker,
    };
    let status = gated(
        &service,
        || account::own_state(&user_name),
        || halfling_auth::pam::authenticate(&service, &user, &mut channel),
    );
    match proto::send(&mut to_locker, &FromHelper::Result(status)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

/// Runs `authenticate`, for a fingerprint or a face only while the account's
/// password is not locked. It is asked before the module runs, and again after
/// it says yes. The password needs no asking: PAM refuses a locked one.
fn gated(service: &CStr, account: impl Fn() -> State, authenticate: impl FnOnce() -> i32) -> i32 {
    let biometric = [pam_service::FINGERPRINT, pam_service::FACE]
        .iter()
        .any(|name| name.as_bytes() == service.to_bytes());
    if !biometric {
        return authenticate();
    }
    if account() != State::Open {
        return halfling_auth::pam::PERM_DENIED;
    }
    match authenticate() {
        halfling_auth::pam::SUCCESS if account() != State::Open => halfling_auth::pam::PERM_DENIED,
        status => status,
    }
}

/// The helper's pid until it has been reaped.
type Child = Arc<Mutex<Option<libc::pid_t>>>;

fn signal(child: &Child, signal: libc::c_int) {
    let alive = child
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(pid) = *alive {
        // SAFETY: not reaped yet, so the pid is still the helper's.
        unsafe { libc::kill(pid, signal) };
    }
}

/// The locker's handle on a helper. Dropping it kills the helper.
pub struct Helper {
    child: Child,
    input: ChildStdin,
}

impl Helper {
    /// Starts one. `report` is called from another thread with each message,
    /// and with `None` once the helper is gone.
    ///
    /// Call from the main thread only: the kernel kills the helper when the
    /// thread that started it ends.
    pub fn start(
        service: &str,
        user: &str,
        report: impl Fn(Option<FromHelper>) + Send + 'static,
    ) -> io::Result<Self> {
        let mut command = Command::new("/proc/self/exe");
        command
            .arg0("halfling-lock")
            .args([MODE, service, user])
            // The messages of the modules are matched as written.
            .env("LC_ALL", "C")
            .env_remove("LANGUAGE")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        // SAFETY: prctl is async-signal-safe.
        unsafe {
            command.pre_exec(|| {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = command.spawn()?;
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::other("the helper has no pipes"));
        };
        let pid = child.id() as libc::pid_t;
        let alive = Arc::new(Mutex::new(Some(pid)));
        let reaped = alive.clone();
        thread::Builder::new()
            .name("helper-wait".into())
            .spawn(move || {
                // Waits without reaping, so that the pid stays ours until the
                // lock below is held.
                // SAFETY: `info` is a valid place for the answer.
                unsafe {
                    let mut info: libc::siginfo_t = std::mem::zeroed();
                    while libc::waitid(
                        libc::P_PID,
                        pid as libc::id_t,
                        &mut info,
                        libc::WEXITED | libc::WNOWAIT,
                    ) != 0
                        && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted
                    {
                    }
                }
                let mut alive = reaped
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let _ = child.wait();
                *alive = None;
            })?;
        let speaker = alive.clone();
        let helper = Self {
            child: alive,
            input,
        };
        thread::Builder::new()
            .name("helper-read".into())
            .spawn(move || {
                let mut output = BufReader::new(output);
                loop {
                    match proto::receive(&mut output) {
                        Ok(Some(message)) => report(Some(message)),
                        Ok(None) => break,
                        Err(error) => {
                            log::warn!("a helper said something unreadable: {error}");
                            // It is reported as gone.
                            signal(&speaker, libc::SIGKILL);
                            break;
                        }
                    }
                }
                report(None);
            })?;
        Ok(helper)
    }

    /// Freezes it: it does nothing more, and its connections stay open.
    pub fn hold(&self) {
        signal(&self.child, libc::SIGSTOP);
    }

    pub fn answer(&mut self, answer: &Secret) -> io::Result<()> {
        proto::send_answer(&mut self.input, answer)
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        signal(&self.child, libc::SIGKILL);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use halfling_auth::pam::{PERM_DENIED, SUCCESS};

    use super::*;

    #[test]
    fn a_locked_account_runs_no_biometric_module() {
        for service in [c"halfling-lock-fingerprint", c"halfling-lock-face"] {
            for state in [State::Locked, State::Unknown] {
                let status = gated(service, || state, || panic!("the module ran"));
                assert_eq!(status, PERM_DENIED);
            }
            assert_eq!(gated(service, || State::Open, || SUCCESS), SUCCESS);
            assert_eq!(gated(service, || State::Open, || 7), 7);
        }
    }

    #[test]
    fn an_account_locked_during_the_scan_stays_shut() {
        let asked = Cell::new(0);
        let account = || {
            asked.set(asked.get() + 1);
            if asked.get() == 1 {
                State::Open
            } else {
                State::Locked
            }
        };
        let status = gated(c"halfling-lock-face", account, || SUCCESS);
        assert_eq!(status, PERM_DENIED);
    }

    #[test]
    fn the_password_is_left_to_pam() {
        for service in [c"halfling-lock", c"login"] {
            let never = || panic!("the account was asked about");
            assert_eq!(gated(service, never, || SUCCESS), SUCCESS);
        }
    }
}
