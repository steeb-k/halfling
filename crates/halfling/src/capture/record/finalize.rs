//! What becomes of what the recorder wrote: checked, put into the format asked
//! for, measured and pictured. Nothing is reported saved that is not there, and
//! nothing that holds a picture is removed. Everything here may block.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use super::left::Left;
use super::prepare::free;
use super::tools::{Ran, Tools, output, run};
use crate::capture::files::{self, Thumbnail};

/// Copying a long recording into another container takes a while.
const REMUX: Duration = Duration::from_secs(120);
const LOOK: Duration = Duration::from_secs(20);
/// Left out at the end of a recording that a lock ended, in seconds. The shell
/// hears of a locker it did not start a moment after the lock is on screen.
const LOCK_CUT: f64 = 1.0;

#[derive(Debug)]
pub struct Made {
    pub path: PathBuf,
    pub seconds: Option<u64>,
    pub bytes: u64,
    pub thumbnail: Option<Thumbnail>,
    /// What did not go as asked.
    pub notes: Vec<String>,
}

/// A path as ffmpeg takes it for a file, whatever it looks like.
fn file(path: &Path) -> OsString {
    let mut name = OsString::from("file:");
    name.push(path);
    name
}

fn probe(ffprobe: &Path, path: &Path, arguments: &[&str]) -> Ran {
    let mut command = Command::new(ffprobe);
    command
        .args(["-v", "error"])
        .args(arguments)
        .args(["-of", "csv=p=0"])
        .arg(file(path));
    run(command, LOOK)
}

/// Whether there is anything in the stream. Yes if that cannot be told: a file
/// is removed for this.
fn holds(tools: &Tools, path: &Path, stream: &str) -> bool {
    let Some(ffprobe) = &tools.ffprobe else {
        return true;
    };
    let first = [
        "-select_streams",
        stream,
        "-read_intervals",
        "%+#1",
        "-show_entries",
        "packet=size",
    ];
    match probe(ffprobe, path, &first) {
        Ran::Done(found) => !found.trim_ascii().is_empty(),
        Ran::Failed => false,
        Ran::Unknown => true,
    }
}

fn duration(tools: &Tools, path: &Path) -> Option<f64> {
    let ffprobe = tools.ffprobe.as_deref()?;
    let Ran::Done(text) = probe(ffprobe, path, &["-show_entries", "format=duration"]) else {
        return None;
    };
    std::str::from_utf8(&text).ok()?.trim().parse().ok()
}

/// The picture half a second in, or the first if there is no such thing.
fn thumbnail(tools: &Tools, path: &Path) -> Option<Thumbnail> {
    let ffmpeg = tools.ffmpeg.as_deref()?;
    ["0.5", "0"].into_iter().find_map(|at| {
        let mut command = Command::new(ffmpeg);
        command
            .args(["-nostdin", "-v", "error", "-ss", at, "-i"])
            .arg(file(path))
            .args(["-frames:v", "1", "-vf"])
            .arg("scale=256:256:force_original_aspect_ratio=decrease")
            .args(["-f", "image2pipe", "-c:v", "png", "-"]);
        let png = output(command, LOOK).filter(|png| !png.is_empty())?;
        files::thumbnail(&png)
    })
}

/// Copies the streams of `working` into `path`, by way of a name of its own, so
/// that a half-made file never has the name asked for. Only the first `most`
/// seconds, if that is given.
fn remux(ffmpeg: &Path, working: &Path, path: &Path, most: Option<f64>) -> Result<(), String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let partial = path.with_file_name(format!(".{name}.part"));
    let format = path.extension().unwrap_or_default();
    let mut command = Command::new(ffmpeg);
    command
        .args(["-nostdin", "-v", "error", "-y", "-i"])
        .arg(file(working))
        .args(["-map", "0", "-c", "copy"]);
    if let Some(most) = most {
        command.arg("-t").arg(format!("{most:.3}"));
    }
    if format == "mp4" {
        command.args(["-movflags", "+faststart"]);
    }
    command.arg("-f").arg(format).arg(file(&partial));
    let done = output(command, REMUX).is_some();
    let result = if done {
        fs::rename(&partial, path).map_err(|error| error.to_string())
    } else {
        Err("ffmpeg could not do it".into())
    };
    if result.is_err() {
        let _ = fs::remove_file(&partial);
    }
    result
}

const LOCK_SEEN: &str = "Its end may show the lock screen";

fn size(path: &Path) -> u64 {
    fs::symlink_metadata(path)
        .ok()
        .filter(fs::Metadata::is_file)
        .map_or(0, |metadata| metadata.len())
}

/// An empty or unreadable recording is removed and said to have failed.
pub fn finalize(left: &Left, tools: &Tools) -> Result<Made, String> {
    let (working, path) = (left.working.as_path(), left.path.as_path());
    let mut notes = Vec::new();
    // An earlier shell may have got as far as the finished file.
    let result = if fs::symlink_metadata(working).is_err() && size(path) > 0 {
        path.to_owned()
    } else {
        let bytes = size(working);
        if bytes == 0 || !holds(tools, working, "v:0") {
            let _ = fs::remove_file(working);
            return Err("nothing was recorded".into());
        }
        let most = if left.locked {
            duration(tools, working).map(|seconds| seconds - LOCK_CUT)
        } else {
            None
        };
        if most.is_some_and(|most| most <= 0.0) {
            let _ = fs::remove_file(working);
            return Err("the screen was locked at once".into());
        }
        let room = path
            .parent()
            .and_then(free)
            .is_none_or(|free| free > bytes + (8 << 20));
        let remuxed = match &tools.ffmpeg {
            _ if working == path => Ok(()),
            None => Err("ffmpeg is not installed".into()),
            Some(_) if !room => Err("the disk is too full".into()),
            Some(ffmpeg) => remux(ffmpeg, working, path, most),
        };
        match remuxed {
            Ok(()) => {
                if left.locked && most.is_none() {
                    notes.push(LOCK_SEEN.into());
                }
                if working != path {
                    let _ = fs::remove_file(working);
                }
                path.to_owned()
            }
            Err(why) => {
                notes.push(format!("Kept as Matroska: {why}"));
                if left.locked {
                    notes.push(LOCK_SEEN.into());
                }
                working.to_owned()
            }
        }
    };
    if left.sound && !holds(tools, &result, "a:0") {
        notes.push("No sound was recorded".into());
    }
    Ok(Made {
        seconds: duration(tools, &result).map(|seconds| seconds.round().max(0.0) as u64),
        bytes: size(&result),
        thumbnail: thumbnail(tools, &result),
        path: result,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    fn left(working: &Path, path: &Path) -> Left {
        Left {
            pid: 0,
            working: working.to_owned(),
            path: path.to_owned(),
            sound: false,
            locked: false,
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("halfling-finalize-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn an_empty_recording_is_removed_and_failed() {
        let dir = scratch("empty");
        let (working, path) = (dir.join("a.mkv"), dir.join("a.mp4"));
        for contents in [None, Some("")] {
            if let Some(contents) = contents {
                fs::write(&working, contents).unwrap();
            }
            let made = finalize(&left(&working, &path), &Tools::default());
            assert_eq!(made.unwrap_err(), "nothing was recorded");
            assert!(!working.exists() && !path.exists());
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn without_a_way_to_convert_it_the_recording_is_kept_and_said() {
        let dir = scratch("kept");
        let (working, path) = (dir.join("a.mkv"), dir.join("a.mp4"));
        fs::write(&working, "frames").unwrap();
        let made = finalize(&left(&working, &path), &Tools::default()).unwrap();
        assert_eq!((made.path.as_path(), made.bytes), (working.as_path(), 6));
        assert!(made.notes[0].contains("Matroska"), "{:?}", made.notes);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_a_probe_that_ran_and_found_nothing_removes_a_file() {
        let dir = scratch("probe");
        let (working, path) = (dir.join("a.mkv"), dir.join("a.mp4"));
        let program = |name: &str, script: &str| {
            let file = dir.join(name);
            fs::write(&file, format!("#!/bin/sh\n{script}\n")).unwrap();
            fs::set_permissions(&file, fs::Permissions::from_mode(0o700)).unwrap();
            Tools {
                ffprobe: Some(file),
                ..Tools::default()
            }
        };
        // Killed, as at the end of the session.
        fs::write(&working, "frames").unwrap();
        let killed = program("killed", "kill -TERM $$");
        let made = finalize(&left(&working, &path), &killed).unwrap();
        assert_eq!(made.path, working);
        for (name, script) in [("fails", "exit 1"), ("finds-nothing", "exit 0")] {
            fs::write(&working, "frames").unwrap();
            assert!(finalize(&left(&working, &path), &program(name, script)).is_err());
            assert!(!working.exists());
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_failed_conversion_keeps_the_original_and_leaves_no_part() {
        let dir = scratch("failed");
        let (working, path) = (dir.join("a.mkv"), dir.join("a.mp4"));
        fs::write(&working, "frames").unwrap();
        // Writes something where told to make a file, then fails.
        let script = dir.join("ffmpeg");
        fs::write(
            &script,
            "#!/bin/sh\nfor a; do last=$a; done\ncase $last in file:*) echo x > \"${last#file:}\" ;; esac\nexit 1\n",
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
        let tools = Tools {
            ffmpeg: Some(script),
            ..Tools::default()
        };
        let made = finalize(&left(&working, &path), &tools).unwrap();
        assert_eq!(made.path, working);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn what_a_lock_ended_loses_its_last_second() {
        let dir = scratch("locked");
        let (working, path) = (dir.join("a.mkv"), dir.join("a.mp4"));
        let program = |name: &str, script: &str| {
            let file = dir.join(name);
            fs::write(&file, format!("#!/bin/sh\n{script}\n")).unwrap();
            fs::set_permissions(&file, fs::Permissions::from_mode(0o700)).unwrap();
            Some(file)
        };
        // Notes what it was told in the file it makes.
        let ffmpeg = "for a; do last=$a; done\ncase $last in file:*) echo \"$@\" > \"${last#file:}\" ;; esac";
        let tools = |seconds: &str| Tools {
            ffmpeg: program("ffmpeg", ffmpeg),
            ffprobe: program("ffprobe", &format!("echo {seconds}")),
            ..Tools::default()
        };
        let locked = Left {
            locked: true,
            ..left(&working, &path)
        };
        fs::write(&working, "frames").unwrap();
        let made = finalize(&locked, &tools("7.5")).unwrap();
        assert!(made.notes.is_empty(), "{:?}", made.notes);
        let told = fs::read_to_string(&path).unwrap();
        assert!(told.contains(" -t 6.500 "), "{told}");

        fs::write(&working, "frames").unwrap();
        assert!(finalize(&locked, &tools("0.8")).is_err());
        assert!(!working.exists());

        // Without the length it cannot be cut, which is said.
        fs::write(&working, "frames").unwrap();
        let made = finalize(&locked, &tools("N/A")).unwrap();
        assert_eq!(made.notes, [LOCK_SEEN]);
        fs::remove_dir_all(&dir).unwrap();
    }
}
