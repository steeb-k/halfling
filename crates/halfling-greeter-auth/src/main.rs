//! `halfling-greeter-auth <fingerprint|face>`: one biometric factor of the login
//! screen, run as root by `pam_exec` inside greetd's PAM stack.
//!
//! greetd cannot cancel a session while a PAM module blocks, so a module that
//! waits for a finger or a face cannot sit in its stack: a typed password would
//! wait with it. This program runs the module in a transaction of its own
//! instead, and ends, module and all, as soon as the login screen asks for
//! that.
//!
//! It exits 0 only when PAM said yes to that transaction. Every other way out,
//! a crash included, lets the stack go on to the password.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::fd::{AsRawFd, FromRawFd};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use halfling_auth::account::{self, State};
use halfling_auth::greeter::{self, Alive, Factor, Line};
use halfling_auth::pam::{self, Converser};
use halfling_auth::secret::Secret;
use halfling_auth::{messages, process};

/// How often the login screen's wishes are looked at.
const POLL: Duration = Duration::from_millis(50);
/// Longest a factor may take, whatever its module does. `pam_fprintd` is given
/// 30 s and Gaze takes about 12.
const FINGERPRINT_PATIENCE: Duration = Duration::from_secs(45);
const FACE_PATIENCE: Duration = Duration::from_secs(30);

/// Lines a module may say before it is given up on. greetd passes them on one
/// at a time, and a typed password waits behind those already said.
const TALKATIVE: usize = 60;

fn patience(factor: Factor) -> Duration {
    match factor {
        Factor::Fingerprint => FINGERPRINT_PATIENCE,
        Factor::Face => FACE_PATIENCE,
    }
}

/// The way to the login screen: lines that `pam_exec` passes on.
#[derive(Clone)]
struct Speaker {
    out: Arc<Mutex<Box<dyn Write + Send>>>,
    spoke: Arc<AtomicBool>,
}

impl Speaker {
    fn new(out: impl Write + Send + 'static) -> Self {
        Self {
            out: Arc::new(Mutex::new(Box::new(out))),
            spoke: Arc::default(),
        }
    }

    fn say(&self, line: &Line) -> bool {
        self.spoke.store(true, Ordering::SeqCst);
        let mut out = self
            .out
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        writeln!(out, "{}", line.encode())
            .and_then(|()| out.flush())
            .is_ok()
    }

    /// Takes the factor's indicator down, if it ever went up.
    fn end(&self, factor: Factor) {
        if self.spoke.load(Ordering::SeqCst) {
            self.say(&Line::End(factor));
        }
    }
}

/// Why a factor may not run, or may not go on.
fn called_off(runtime: &Path, alive: &Alive) -> bool {
    greeter::exists(&runtime.join(greeter::PASSWORD_ONLY)) || !alive.is_held()
}

/// A finger or a face gets only into an account that is known not to be locked.
fn may_log_in(account: State) -> bool {
    account == State::Open
}

/// The conversation of the factor's own transaction.
struct Talk {
    factor: Factor,
    runtime: PathBuf,
    speaker: Speaker,
    /// Lines said so far.
    said: usize,
}

impl Talk {
    fn say(&mut self, text: String) -> bool {
        self.said += 1;
        self.said <= TALKATIVE && self.speaker.say(&Line::Said(self.factor, text))
    }
}

impl Converser for Talk {
    /// Only Gaze's request to confirm a recognized face is answered, and only
    /// once the person has said so at the login screen.
    fn prompt(&mut self, _visible: bool, text: String) -> Option<Secret> {
        let answer = messages::confirmation(&text).filter(|_| self.factor == Factor::Face)?;
        let confirm = self.runtime.join(greeter::CONFIRM);
        // One from before this question does not count.
        let _ = std::fs::remove_file(&confirm);
        if !self.speaker.say(&Line::Asks(self.factor, text)) {
            return None;
        }
        // The watcher ends the wait if it has to.
        while !greeter::exists(&confirm) {
            thread::sleep(POLL);
        }
        Secret::copy_of(answer.as_bytes())
    }

    fn info(&mut self, text: String) -> bool {
        self.say(text)
    }

    fn error(&mut self, text: String) -> bool {
        self.say(text)
    }
}

/// Makes a write to a full pipe fail instead of wait. The other end reads only
/// as fast as the login screen acknowledges, and one that is gone never does; a
/// writer stuck here would keep the watcher from ending the scan.
fn never_wait(out: &File) -> bool {
    // SAFETY: an open descriptor. The pipe's reading end is not affected.
    unsafe {
        let flags = libc::fcntl(out.as_raw_fd(), libc::F_GETFL);
        flags >= 0 && libc::fcntl(out.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) == 0
    }
}

/// Ends this process with the greetd worker that runs it, which could not hear
/// its answer any more. `false` if that one is gone already.
fn end_with_parent() -> bool {
    // SAFETY: only changes an attribute of this process.
    unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) == 0 && libc::getppid() != 1 }
}

/// Keeps stdout for the lines and gives the modules /dev/null, so that nothing
/// they print or start holds `pam_exec`'s pipe.
fn take_stdout() -> Option<File> {
    // SAFETY: plain system calls; the new descriptor has no other owner.
    let out = unsafe {
        let out = libc::fcntl(1, libc::F_DUPFD_CLOEXEC, 3);
        if out < 0 {
            return None;
        }
        File::from_raw_fd(out)
    };
    if !never_wait(&out) {
        return None;
    }
    let null = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/null")
        .ok()?;
    for target in 0..=2 {
        // SAFETY: both descriptors are open.
        if unsafe { libc::dup2(null.as_raw_fd(), target) } < 0 {
            return None;
        }
    }
    Some(out)
}

fn service_exists(service: &str) -> bool {
    ["/etc/pam.d", "/usr/lib/pam.d"]
        .iter()
        .any(|dir| Path::new(dir).join(service).is_file())
}

fn run() -> Option<()> {
    let mut arguments = std::env::args().skip(1);
    let factor = Factor::from_name(&arguments.next()?)?;
    if std::env::var("PAM_TYPE").ok()? != "auth" {
        return None;
    }
    let user = std::env::var("PAM_USER")
        .ok()
        .filter(|user| !user.is_empty())?;
    let user = std::ffi::CString::new(user).ok()?;
    let service = std::ffi::CString::new(factor.service()).ok()?;
    let speaker = Speaker::new(take_stdout()?);

    let runtime = greeter::runtime_dir();
    let alive = Alive::open(&runtime)?;
    if called_off(&runtime, &alive) || !service_exists(factor.service()) {
        return None;
    }
    // Before any module runs: a locked password leaves only the password prompt,
    // which then refuses.
    if !may_log_in(account::shadow_state(&user)) {
        return None;
    }

    if factor == Factor::Face && greeter::exists(&runtime.join(greeter::FACE_WAITS)) {
        speaker.say(&Line::Waits(factor));
        return None;
    }

    // Exiting is what releases the reader and the camera: their daemons watch
    // for the caller to leave the bus.
    let watcher = speaker.clone();
    let watched = runtime.clone();
    let deadline = Instant::now() + patience(factor);
    thread::Builder::new()
        .spawn(move || {
            while !called_off(&watched, &alive) && Instant::now() < deadline {
                thread::sleep(POLL);
            }
            watcher.end(factor);
            // SAFETY: ends the process at once, the module with it.
            unsafe { libc::_exit(1) };
        })
        .ok()?;

    let mut talk = Talk {
        factor,
        runtime,
        speaker: speaker.clone(),
        said: 0,
    };
    // Asked again afterwards: it may have been locked during the scan.
    if pam::authenticate(&service, &user, &mut talk) == pam::SUCCESS
        && may_log_in(account::shadow_state(&user))
    {
        GRANTED.store(true, Ordering::SeqCst);
        // Unheard, the login screen would ask before going on.
        speaker.say(&Line::Success(factor));
        Some(())
    } else {
        speaker.end(factor);
        None
    }
}

/// PAM has said yes. Nothing else may end this program with 0.
static GRANTED: AtomicBool = AtomicBool::new(false);

/// Runs at every `exit`. A module, or a library it loads, that ends the program
/// from within would otherwise log somebody in if it does so with 0.
extern "C" fn no_other_way_out() {
    if !GRANTED.load(Ordering::SeqCst) {
        // SAFETY: ends the process.
        unsafe { libc::_exit(1) };
    }
}

fn main() -> ExitCode {
    // SAFETY: a plain function, registered before anything else is loaded.
    if unsafe { libc::atexit(no_other_way_out) } != 0 {
        return ExitCode::FAILURE;
    }
    process::keep_memory_private();
    // SAFETY: before any thread. No terminal for a module to talk to.
    unsafe { libc::setsid() };
    if end_with_parent() && run().is_some() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Default)]
    struct Pipe(Arc<Mutex<Vec<u8>>>);

    impl Pipe {
        fn lines(&self) -> Vec<Line> {
            String::from_utf8(self.0.lock().unwrap().clone())
                .unwrap()
                .lines()
                .map(|line| Line::parse(line).unwrap())
                .collect()
        }
    }

    impl Write for Pipe {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("halfling-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn talk(factor: Factor, runtime: &Path, pipe: &Pipe) -> Talk {
        Talk {
            factor,
            runtime: runtime.into(),
            speaker: Speaker::new(pipe.clone()),
            said: 0,
        }
    }

    #[test]
    fn only_an_open_account_is_let_in_by_a_factor() {
        assert!(may_log_in(State::Open));
        assert!(!may_log_in(State::Locked));
        assert!(!may_log_in(State::Unknown));
    }

    #[test]
    fn a_factor_is_called_off_by_the_flag_or_a_gone_login_screen() {
        let dir = scratch("called-off");
        let held = greeter::stay_alive(&dir).unwrap();
        let alive = Alive::open(&dir).unwrap();
        assert!(!called_off(&dir, &alive));
        std::fs::write(dir.join(greeter::PASSWORD_ONLY), "").unwrap();
        assert!(called_off(&dir, &alive));
        std::fs::remove_file(dir.join(greeter::PASSWORD_ONLY)).unwrap();
        drop(held);
        assert!(called_off(&dir, &alive));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn what_the_module_says_is_passed_on_and_ended() {
        let dir = scratch("said");
        let pipe = Pipe::default();
        let mut talk = talk(Factor::Fingerprint, &dir, &pipe);
        talk.speaker.end(Factor::Fingerprint);
        assert_eq!(pipe.lines(), []);
        assert!(talk.info("Place your finger".into()));
        assert!(talk.error("Failed to match fingerprint".into()));
        talk.speaker.end(Factor::Fingerprint);
        assert_eq!(
            pipe.lines(),
            [
                Line::Said(Factor::Fingerprint, "Place your finger".into()),
                Line::Said(Factor::Fingerprint, "Failed to match fingerprint".into()),
                Line::End(Factor::Fingerprint),
            ]
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_module_that_never_stops_talking_is_given_up_on() {
        let dir = scratch("talkative");
        let pipe = Pipe::default();
        let mut talk = talk(Factor::Face, &dir, &pipe);
        assert!((0..TALKATIVE).all(|_| talk.info("again".into())));
        assert!(!talk.info("again".into()) && !talk.error("again".into()));
        assert_eq!(pipe.lines().len(), TALKATIVE);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_pipe_nobody_reads_does_not_hold_the_helper() {
        let mut ends = [0; 2];
        // SAFETY: both descriptors are new and owned from here on.
        let (_reader, writer) = unsafe {
            assert_eq!(libc::pipe2(ends.as_mut_ptr(), libc::O_CLOEXEC), 0);
            (File::from_raw_fd(ends[0]), File::from_raw_fd(ends[1]))
        };
        assert!(never_wait(&writer));
        let speaker = Speaker::new(writer);
        let line = Line::Said(Factor::Face, "x".repeat(900));
        assert!(speaker.say(&line));
        assert!((0..1000).any(|_| !speaker.say(&line)));
        speaker.end(Factor::Face);
    }

    #[test]
    fn no_password_or_other_question_is_answered() {
        let dir = scratch("questions");
        let pipe = Pipe::default();
        for factor in [Factor::Fingerprint, Factor::Face] {
            let mut talk = talk(factor, &dir, &pipe);
            assert!(talk.prompt(false, "Password: ".into()).is_none());
            assert!(talk.prompt(true, "Code: ".into()).is_none());
        }
        let mut finger = talk(Factor::Fingerprint, &dir, &pipe);
        let asked = "Face Verified. Press Enter to confirm.".into();
        assert!(finger.prompt(false, asked).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_face_is_confirmed_only_after_the_question() {
        let dir = scratch("confirm");
        std::fs::write(dir.join(greeter::CONFIRM), "").unwrap();
        let pipe = Pipe::default();
        let mut talk = talk(Factor::Face, &dir, &pipe);
        let confirm = dir.join(greeter::CONFIRM);
        let seen = pipe.clone();
        let person = thread::spawn(move || {
            while seen.lines().is_empty() {
                thread::sleep(POLL);
            }
            // The old one is gone by the time the question is out.
            assert!(!confirm.exists());
            std::fs::write(confirm, "").unwrap();
        });
        let answer = talk
            .prompt(false, "Face Verified. Press Enter to confirm.".into())
            .unwrap();
        assert_eq!(answer.bytes(), b"");
        person.join().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
