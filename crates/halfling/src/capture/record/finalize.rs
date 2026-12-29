//! What becomes of what the recorder wrote: checked, put into the format asked
//! for, measured and pictured. Nothing is reported saved that is not there, and
//! nothing that holds a picture is removed. Everything here may block.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use super::prepare::free;
use super::tools::{Ran, Tools, output, run};
use crate::capture::files::{self, Thumbnail};

/// Copying a long recording into another container takes a while.
const REMUX: Duration = Duration::from_secs(120);
const LOOK: Duration = Duration::from_secs(20);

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

fn duration(tools: &Tools, path: &Path) -> Option<u64> {
    let ffprobe = tools.ffprobe.as_deref()?;
    let Ran::Done(text) = probe(ffprobe, path, &["-show_entries", "format=duration"]) else {
        return None;
    };
    let seconds: f64 = std::str::from_utf8(&text).ok()?.trim().parse().ok()?;
    Some(seconds.round().max(0.0) as u64)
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
/// that a half-made file never has the name asked for.
fn remux(ffmpeg: &Path, working: &Path, path: &Path) -> Result<(), String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let partial = path.with_file_name(format!(".{name}.part"));
    let format = path.extension().unwrap_or_default();
    let mut command = Command::new(ffmpeg);
    command
        .args(["-nostdin", "-v", "error", "-y", "-i"])
        .arg(file(working))
        .args(["-map", "0", "-c", "copy"]);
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

fn size(path: &Path) -> u64 {
    fs::symlink_metadata(path)
        .ok()
        .filter(fs::Metadata::is_file)
        .map_or(0, |metadata| metadata.len())
}

/// `sound` says that sound was asked for. An empty or unreadable recording is
/// removed and said to have failed.
pub fn finalize(working: &Path, path: &Path, sound: bool, tools: &Tools) -> Result<Made, String> {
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
        let room = path
            .parent()
            .and_then(free)
            .is_none_or(|free| free > bytes + (8 << 20));
        let remuxed = match &tools.ffmpeg {
            _ if working == path => Ok(()),
            None => Err("ffmpeg is not installed".into()),
            Some(_) if !room => Err("the disk is too full".into()),
            Some(ffmpeg) => remux(ffmpeg, working, path),
        };
        match remuxed {
            Ok(()) => {
                if working != path {
                    let _ = fs::remove_file(working);
                }
                path.to_owned()
            }
            Err(why) => {
                notes.push(format!("Kept as Matroska: {why}"));
                working.to_owned()
            }
        }
    };
    if sound && !holds(tools, &result, "a:0") {
        notes.push("No sound was recorded".into());
    }
    Ok(Made {
        seconds: duration(tools, &result),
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
            let made = finalize(&working, &path, false, &Tools::default());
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
        let made = finalize(&working, &path, false, &Tools::default()).unwrap();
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
        let made = finalize(&working, &path, false, &killed).unwrap();
        assert_eq!(made.path, working);
        for (name, script) in [("fails", "exit 1"), ("finds-nothing", "exit 0")] {
            fs::write(&working, "frames").unwrap();
            assert!(finalize(&working, &path, false, &program(name, script)).is_err());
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
        let made = finalize(&working, &path, false, &tools).unwrap();
        assert_eq!(made.path, working);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        fs::remove_dir_all(&dir).unwrap();
    }
}
