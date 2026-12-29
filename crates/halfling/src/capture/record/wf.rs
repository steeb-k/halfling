//! `wf-recorder`: what it is told, and the process.
//!
//! As released, it takes a picture only when the screen changes and acts on a
//! signal only then, so a still screen gives nothing and does not stop. The Nix
//! package patches that (`nix/wf-recorder.patch`); a recorder without the patch
//! is told to take pictures all the time, which works at the cost of more CPU.

use std::ffi::OsString;
use std::fs::File;
use std::io;
use std::os::unix::process::{CommandExt as _, ExitStatusExt as _};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use halfling_config::VideoFormat;

use super::Spec;
use super::machine::{Handle, Recorder};

/// The arguments, each one as the recorder gets it: no shell reads them.
pub fn arguments(spec: &Spec) -> Vec<OsString> {
    let mut all: Vec<OsString> = Vec::new();
    let mut add = |words: &[&str]| all.extend(words.iter().map(OsString::from));
    add(&["-y", "-o", &spec.output]);
    if let Some((rect, (x, y))) = spec.region {
        let geometry = format!(
            "{},{} {}x{}",
            x + rect.x,
            y + rect.y,
            rect.width,
            rect.height
        );
        add(&["-g", &geometry]);
    }
    add(&["-r", &spec.fps.to_string()]);
    add(&["-c", &spec.encoder.codec]);
    if !spec.encoder.hardware {
        add(&["-x", "yuv420p"]);
    }
    // The defaults of these are a blur.
    if spec.encoder.codec.starts_with("vp") {
        add(&["-p", "b=8M"]);
        if !spec.encoder.hardware {
            add(&["-p", "crf=10"]);
        }
    }
    if let Some(source) = &spec.source {
        let codec = match spec.format {
            VideoFormat::Mp4 => "aac",
            VideoFormat::Webm => "libopus",
        };
        add(&[&format!("--audio={source}"), "-C", codec]);
    }
    if !spec.patched {
        add(&["--no-damage"]);
    } else if !spec.pointer {
        add(&["--no-cursor"]);
    }
    all.push("-f".into());
    all.push(spec.working.clone().into());
    all
}

/// How the process ended, once it has and has been collected.
type Ended = Arc<Mutex<Option<ExitStatus>>>;

pub struct Process {
    pid: u32,
    ended: Ended,
}

impl Process {
    pub fn pid(&self) -> u32 {
        self.pid
    }

    fn signal(&self, signal: i32) {
        let ended = self.ended.lock().unwrap_or_else(PoisonError::into_inner);
        // Once collected, the number may be someone else's.
        if ended.is_none() {
            // SAFETY: a signal to a child of ours.
            unsafe { libc::kill(self.pid as i32, signal) };
        }
    }
}

impl Handle for Process {
    fn interrupt(&mut self) {
        self.signal(libc::SIGINT);
    }

    fn kill(&mut self) {
        self.signal(libc::SIGKILL);
    }
}

pub struct WfRecorder {
    program: PathBuf,
    /// Where it writes what it has to say.
    log: Option<PathBuf>,
    /// The last one started.
    ended: Ended,
    on_exit: Arc<dyn Fn(u64) + Send + Sync>,
}

impl WfRecorder {
    /// `on_exit` hears, on another thread, that the recorder of a ticket ended.
    pub fn new(log: Option<PathBuf>, on_exit: impl Fn(u64) + Send + Sync + 'static) -> Self {
        Self {
            program: "wf-recorder".into(),
            log,
            ended: Ended::default(),
            on_exit: Arc::new(on_exit),
        }
    }

    pub fn set_program(&mut self, program: PathBuf) {
        self.program = program;
    }

    /// What there is to say about how the recorder ended: the signal that
    /// killed it, else its last words.
    pub fn said(&self) -> Option<String> {
        let ended = *self.ended.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(signal) = ended.and_then(|status| status.signal()) {
            return Some(format!("the recorder was killed (signal {signal})"));
        }
        let text = std::fs::read(self.log.as_deref()?).ok()?;
        let text = String::from_utf8_lossy(&text);
        let line = text.lines().rev().find(|line| !line.trim().is_empty())?;
        Some(line.chars().take(200).collect())
    }

    /// Where its two streams go. A file, not a pipe: a pipe would break under
    /// it if the shell died, while it still has its own file to finish.
    fn streams(&self) -> (Stdio, Stdio) {
        let file = self.log.as_deref().and_then(|path| File::create(path).ok());
        // One place in the file for both.
        let second = file.as_ref().and_then(|file| file.try_clone().ok());
        (
            file.map_or_else(Stdio::null, Stdio::from),
            second.map_or_else(Stdio::null, Stdio::from),
        )
    }
}

impl Recorder for WfRecorder {
    type Handle = Process;

    /// To be called on the main thread: the recorder is told to end when the
    /// thread that started it does.
    fn start(&mut self, spec: &Spec) -> Result<Process, String> {
        let (output, errors) = self.streams();
        let mut command = Command::new(&self.program);
        command
            .args(arguments(spec))
            .stdin(Stdio::null())
            .stdout(output)
            .stderr(errors);
        // SAFETY: prctl is safe to call between fork and exec.
        unsafe {
            command.pre_exec(|| {
                // Should the shell be killed, the file is finished.
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGINT) == -1 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = command
            .spawn()
            .map_err(|error| explain(&self.program, &error))?;
        let ended = Ended::default();
        self.ended = ended.clone();
        let process = Process {
            pid: child.id(),
            ended: ended.clone(),
        };
        let (ticket, on_exit) = (spec.ticket, self.on_exit.clone());
        let waiter = thread::Builder::new()
            .name("recorder".into())
            .spawn(move || {
                let status = child.wait();
                log::info!("the recorder ended: {status:?}");
                *ended.lock().unwrap_or_else(PoisonError::into_inner) =
                    Some(status.unwrap_or_default());
                on_exit(ticket);
            });
        if let Err(error) = waiter {
            // Nobody would hear of it.
            unsafe { libc::kill(process.pid as i32, libc::SIGKILL) };
            return Err(format!("cannot watch the recorder: {error}"));
        }
        Ok(process)
    }
}

/// A recorder that could not be started.
pub fn explain(program: &Path, error: &io::Error) -> String {
    if error.kind() == io::ErrorKind::NotFound {
        NOT_INSTALLED.into()
    } else {
        format!("cannot start {}: {error}", program.display())
    }
}

pub const NOT_INSTALLED: &str =
    "wf-recorder is not installed. Install the wf-recorder package to record the screen.";

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use halfling_ipc::capture::Sound;

    use super::*;
    use crate::capture::record::Rect;
    use crate::capture::record::encoder::Encoder;

    fn spec() -> Spec {
        let software = Encoder {
            codec: "libx264".into(),
            hardware: false,
        };
        Spec {
            ticket: 1,
            output: "DP-1".into(),
            region: None,
            sound: Sound::None,
            source: None,
            mix: None,
            pointer: false,
            patched: true,
            fps: 30,
            format: VideoFormat::Mp4,
            encoder: software.clone(),
            software,
            working: "/v/a b.mkv".into(),
            path: "/v/a b.mp4".into(),
            most: None,
            floor: 0,
        }
    }

    fn words(spec: &Spec) -> Vec<String> {
        arguments(spec)
            .into_iter()
            .map(|word| word.into_string().unwrap())
            .collect()
    }

    #[test]
    fn a_screen_a_region_and_sound() {
        assert_eq!(
            words(&spec()),
            [
                "-y",
                "-o",
                "DP-1",
                "-r",
                "30",
                "-c",
                "libx264",
                "-x",
                "yuv420p",
                "--no-cursor",
                "-f",
                "/v/a b.mkv"
            ]
        );
        let mut spec = spec();
        spec.region = Some((
            Rect {
                x: 10,
                y: 20,
                width: 300,
                height: 200,
            },
            (-1280, 0),
        ));
        spec.pointer = true;
        spec.fps = 60;
        spec.format = VideoFormat::Webm;
        spec.encoder = Encoder {
            codec: "vp9_vaapi".into(),
            hardware: true,
        };
        spec.source = Some("x.monitor".into());
        assert_eq!(
            words(&spec),
            [
                "-y",
                "-o",
                "DP-1",
                "-g",
                "-1270,20 300x200",
                "-r",
                "60",
                "-c",
                "vp9_vaapi",
                "-p",
                "b=8M",
                "--audio=x.monitor",
                "-C",
                "libopus",
                "-f",
                "/v/a b.mkv"
            ]
        );
    }

    #[test]
    fn hostile_names_stay_one_argument_each() {
        let mut spec = spec();
        spec.output = "DP-1; rm -rf ~".into();
        spec.source = Some("mic $(reboot) -f /etc/passwd".into());
        spec.working = "/v/$(x) `y` '\" -y.mkv".into();
        let words = arguments(&spec);
        assert_eq!(words[2], "DP-1; rm -rf ~");
        assert_eq!(words.last().unwrap(), "/v/$(x) `y` '\" -y.mkv");
        assert!(words.contains(&"--audio=mic $(reboot) -f /etc/passwd".into()));
        // A stock recorder is not told what it does not know.
        spec.patched = false;
        let words = arguments(&spec);
        assert!(!words.contains(&"--no-cursor".into()));
        assert!(words.contains(&"--no-damage".into()));
    }

    #[test]
    fn a_missing_recorder_says_what_to_install() {
        let mut recorder = WfRecorder::new(None, |_| {});
        recorder.set_program("/nonexistent/wf-recorder".into());
        let why = recorder.start(&spec()).err().unwrap();
        assert!(why.contains("Install the wf-recorder package"), "{why}");
    }

    #[test]
    fn the_end_of_the_process_is_heard() {
        let (sender, heard) = std::sync::mpsc::channel();
        let mut recorder = WfRecorder::new(None, move |ticket| {
            let _ = sender.send(ticket);
        });
        // Takes any arguments and ends.
        recorder.set_program(crate::capture::record::tools::find("true".as_ref()).unwrap());
        let mut process = recorder.start(&spec()).unwrap();
        let ticket = heard.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(ticket, 1);
        assert!(process.ended.lock().unwrap().unwrap().success());
        process.kill();
    }
}
