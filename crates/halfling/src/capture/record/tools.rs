//! The programs recording runs, found and run with arguments only, never
//! through a shell. Everything here may block.

use std::ffi::OsStr;
use std::io::Read as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// Names another recorder than `wf-recorder`, for trying out.
const RECORDER_ENV: &str = "HALFLING_RECORDER";

/// What is there to record with.
#[derive(Debug, Clone, Default)]
pub struct Tools {
    pub recorder: Option<PathBuf>,
    pub ffmpeg: Option<PathBuf>,
    pub ffprobe: Option<PathBuf>,
}

impl Tools {
    pub fn find() -> Self {
        let recorder = std::env::var_os(RECORDER_ENV).filter(|name| !name.is_empty());
        Self {
            recorder: find(recorder.as_deref().unwrap_or(OsStr::new("wf-recorder"))),
            ffmpeg: find(OsStr::new("ffmpeg")),
            ffprobe: find(OsStr::new("ffprobe")),
        }
    }
}

/// The program `name`, by its path or from `PATH`.
pub fn find(name: &OsStr) -> Option<PathBuf> {
    let runs = |path: &Path| {
        path.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    if name.to_string_lossy().contains('/') {
        return Some(PathBuf::from(name)).filter(|path| runs(path));
    }
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(name))
        .find(|path| runs(path))
}

/// How a program ran.
#[derive(Debug, PartialEq, Eq)]
pub enum Ran {
    /// What it printed.
    Done(Vec<u8>),
    /// It ran and said no.
    Failed,
    /// It could not be started, took too long or was killed: nothing is known.
    Unknown,
}

/// What `command` printed, if it did what was asked within `patience`.
pub fn output(command: Command, patience: Duration) -> Option<Vec<u8>> {
    match run(command, patience) {
        Ran::Done(output) => Some(output),
        Ran::Failed | Ran::Unknown => None,
    }
}

/// Runs `command` to its end, at most for `patience`.
pub fn run(mut command: Command, patience: Duration) -> Ran {
    let spawned = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = spawned else {
        return Ran::Unknown;
    };
    let Some(mut stdout) = child.stdout.take() else {
        return Ran::Unknown;
    };
    // Read meanwhile: a full pipe would hold the program up.
    let reader = thread::spawn(move || {
        let mut output = Vec::new();
        let _ = (&mut stdout).take(16 << 20).read_to_end(&mut output);
        output
    });
    let deadline = Instant::now() + patience;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Ran::Unknown;
            }
        }
    };
    match reader.join() {
        Ok(output) if status.success() => Ran::Done(output),
        Ok(_) if status.code().is_some() => Ran::Failed,
        _ => Ran::Unknown,
    }
}
