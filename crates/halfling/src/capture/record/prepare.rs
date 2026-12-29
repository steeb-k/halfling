//! What is settled before the recorder starts: where the file goes, what is
//! listened to and how it is encoded. Everything here may block.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, Local};
use halfling_config::Capture;
use halfling_config::VideoFormat;
use halfling_config::capture::Dirs;
use halfling_ipc::capture::Sound;
use halfling_services::audio::{Mix, Sources};

use super::tools::Tools;
use super::{DISK_FLOOR, Job, Spec, encoder, wf};
use crate::capture::files;

/// What the machine and the config have to say.
pub struct Places {
    pub capture: Capture,
    pub dirs: Dirs,
    pub sources: Sources,
    pub state: Option<PathBuf>,
}

/// The source for `sound`, and the mix made for it if it takes one.
fn source(
    sound: Sound,
    sources: &Sources,
    mix: impl FnOnce(&str, &str) -> Result<Mix, String>,
) -> Result<(Option<String>, Option<Mix>), String> {
    let output = || {
        sources
            .output
            .as_deref()
            .ok_or("there is no sound output to record")
    };
    let mic = || {
        sources
            .mic
            .as_deref()
            .ok_or("there is no microphone to record")
    };
    Ok(match sound {
        Sound::None => (None, None),
        Sound::Output => (Some(output()?.into()), None),
        Sound::Mic => (Some(mic()?.into()), None),
        Sound::Both => {
            let mixed = mix(output()?, mic()?).map_err(|error| {
                format!(
                    "system sound and microphone cannot be mixed here ({error}); \
                     record one of them"
                )
            })?;
            (Some(Mix::source()), Some(mixed))
        }
    })
}

/// The bytes free where `dir` is.
pub fn free(dir: &Path) -> Option<u64> {
    let stat = rustix::fs::statvfs(dir).ok()?;
    Some(stat.f_bavail.saturating_mul(stat.f_frsize))
}

/// A name in `dir` that neither the recording nor what it becomes would write
/// over.
fn unused(dir: &Path, stem: &str, format: VideoFormat) -> (PathBuf, PathBuf) {
    let mut n = 1;
    loop {
        let numbered = if n == 1 {
            stem.to_owned()
        } else {
            format!("{stem} ({n})")
        };
        let working = dir.join(format!("{numbered}.mkv"));
        let path = dir.join(format!("{numbered}.{}", format.extension()));
        // Not `exists`, which follows links.
        if [&working, &path]
            .iter()
            .all(|file| fs::symlink_metadata(file).is_err())
        {
            return (working, path);
        }
        n += 1;
    }
}

pub fn prepare(
    job: &Job,
    places: &Places,
    tools: &Tools,
    now: &DateTime<Local>,
) -> Result<Spec, String> {
    // The shell knows of its own locker; this is about any other.
    // SAFETY: getuid cannot fail.
    if halfling_lockinfo::logind::is_locked(unsafe { libc::getuid() }) {
        return Err(crate::app::LOCKED.into());
    }
    if tools.recorder.is_none() {
        return Err(wf::NOT_INSTALLED.into());
    }
    let capture = &places.capture;
    let dir = capture
        .video_directory(&places.dirs)
        .ok_or("there is no home directory to save to")?;
    fs::create_dir_all(&dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    files::writable(&dir).map_err(|error| format!("cannot write to {}: {error}", dir.display()))?;
    if free(&dir).is_some_and(|free| free < DISK_FLOOR) {
        return Err(format!(
            "less than {} MiB is free in {}",
            DISK_FLOOR >> 20,
            dir.display()
        ));
    }
    let report = encoder::report(tools, places.state.as_deref());
    let format = capture.video_format;
    let (working, path) = unused(&dir, &capture.video_stem(now), format);
    // Last, so that nothing is left loaded by a failure above.
    let (source, mix) = source(job.record.audio, &places.sources, Mix::load)?;
    Ok(Spec {
        ticket: job.ticket,
        output: job.output.clone(),
        region: job.region,
        sound: job.record.audio,
        source,
        mix,
        pointer: job.record.pointer,
        patched: report.patched,
        fps: job.record.fps.unwrap_or(capture.frame_rate),
        format,
        encoder: match format {
            VideoFormat::Mp4 => report.mp4,
            VideoFormat::Webm => report.webm,
        },
        software: encoder::software(format),
        working,
        path,
        most: (capture.max_minutes > 0)
            .then(|| Duration::from_secs(u64::from(capture.max_minutes) * 60)),
        floor: DISK_FLOOR,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sources() -> Sources {
        Sources {
            output: Some("out.monitor".into()),
            mic: Some("mic".into()),
        }
    }

    #[test]
    fn each_choice_of_sound_has_its_source_or_says_why_not() {
        let no_mix = |_: &str, _: &str| Err("refused".to_owned());
        let of = |sound, sources: &Sources| source(sound, sources, no_mix).map(|(name, _)| name);
        assert_eq!(of(Sound::None, &Sources::default()), Ok(None));
        assert_eq!(
            of(Sound::Output, &sources()),
            Ok(Some("out.monitor".into()))
        );
        assert_eq!(of(Sound::Mic, &sources()), Ok(Some("mic".into())));
        assert!(of(Sound::Output, &Sources::default()).is_err());
        assert!(of(Sound::Mic, &Sources::default()).is_err());
        let why = of(Sound::Both, &sources()).unwrap_err();
        assert!(why.contains("record one of them"), "{why}");
    }

    #[test]
    fn no_file_is_written_over_under_either_name() {
        let dir = std::env::temp_dir().join(format!("halfling-names-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let next = || unused(&dir, "a", VideoFormat::Mp4);
        assert_eq!(next(), (dir.join("a.mkv"), dir.join("a.mp4")));
        fs::write(dir.join("a.mp4"), "").unwrap();
        fs::write(dir.join("a (2).mkv"), "").unwrap();
        assert_eq!(next().1, dir.join("a (3).mp4"));
        assert!(free(&dir).is_some_and(|free| free > 0));
        fs::remove_dir_all(&dir).unwrap();
    }
}
