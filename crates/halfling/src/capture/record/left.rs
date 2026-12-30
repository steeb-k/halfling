//! A note on each recording under way, so that a shell that was stopped or
//! killed leaves nothing running unseen and no file unfinished: the next one
//! ends what is still running and finishes its file.

use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::Spec;

const PREFIX: &str = "recording-";
const PATIENCE: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Left {
    /// The recorder's process.
    pub pid: u32,
    pub working: PathBuf,
    pub path: PathBuf,
    /// Sound was asked for.
    pub sound: bool,
    /// The recording was ended by a lock, which may be in its last pictures.
    #[serde(default)]
    pub locked: bool,
}

impl Left {
    pub fn new(pid: u32, spec: &Spec, locked: bool) -> Self {
        Self {
            pid,
            working: spec.working.clone(),
            path: spec.path.clone(),
            sound: spec.source.is_some(),
            locked,
        }
    }
}

fn note(state: &Path, pid: u32) -> PathBuf {
    state.join(format!("{PREFIX}{pid}.json"))
}

pub fn write(state: Option<&Path>, left: &Left) {
    let Some(state) = state else { return };
    let written = fs::create_dir_all(state)
        .and_then(|()| fs::write(note(state, left.pid), serde_json::to_vec(left)?));
    if let Err(error) = written {
        log::warn!("the recording is not noted, so a restart would not finish it: {error}");
    }
}

pub fn remove(state: Option<&Path>, pid: u32) {
    if let Some(state) = state {
        let _ = fs::remove_file(note(state, pid));
    }
}

/// Whether process `pid` is the one that writes `working`.
fn writes(pid: u32, working: &Path) -> bool {
    fs::read(format!("/proc/{pid}/cmdline")).is_ok_and(|line| {
        line.split(|&byte| byte == 0)
            .any(|word| OsStr::from_bytes(word) == working.as_os_str())
    })
}

/// Ends the recorder of `left`, if it is still running: asked first, then
/// killed. Blocks.
fn end(left: &Left) {
    let pid = left.pid;
    if pid <= 1 || !writes(pid, &left.working) {
        return;
    }
    log::warn!("a recorder was left running; ending it");
    // SAFETY: a signal to the process checked above.
    unsafe { libc::kill(pid as i32, libc::SIGINT) };
    let deadline = Instant::now() + PATIENCE;
    while writes(pid, &left.working) {
        if Instant::now() > deadline {
            unsafe { libc::kill(pid as i32, libc::SIGKILL) };
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
}

/// The recordings noted, with their recorders ended. Their notes stay until
/// [`remove`]. Blocks.
pub fn recover(state: Option<&Path>) -> Vec<Left> {
    let Some(state) = state else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(state) else {
        return Vec::new();
    };
    let mut all = Vec::new();
    for entry in entries.filter_map(Result::ok) {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with(PREFIX) || !name.ends_with(".json") {
            continue;
        }
        let read = fs::read(entry.path())
            .ok()
            .and_then(|text| serde_json::from_slice::<Left>(&text).ok());
        match read {
            Some(left) => {
                end(&left);
                all.push(left);
            }
            None => {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

    #[test]
    fn a_left_recorder_is_ended_and_only_it() {
        let dir = std::env::temp_dir().join(format!("halfling-left-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let working = dir.join("a.mkv");
        // Stands for a recorder: it has the file among its arguments.
        let mut child = Command::new("sh")
            .args(["-c", "while :; do sleep 0.05; done", "x"])
            .arg(&working)
            .spawn()
            .unwrap();
        let left = Left {
            pid: child.id(),
            working: working.clone(),
            path: dir.join("a.mp4"),
            sound: false,
            locked: false,
        };
        write(Some(&dir), &left);
        // Its arguments can be read only a moment after it has started.
        let deadline = Instant::now() + PATIENCE;
        while !writes(left.pid, &working) {
            assert!(Instant::now() < deadline, "it did not start");
            thread::sleep(Duration::from_millis(1));
        }
        // Another process of that number would be left alone.
        assert!(!writes(left.pid, &dir.join("b.mkv")));
        let waiter = thread::spawn(move || child.wait());
        assert_eq!(recover(Some(&dir)), std::slice::from_ref(&left));
        assert!(!waiter.join().unwrap().unwrap().success());
        remove(Some(&dir), left.pid);
        assert!(recover(Some(&dir)).is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }
}
