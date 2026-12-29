//! Hardware encoding when it works, software otherwise. It is tried with
//! ffmpeg on a made-up picture, which the recorder's own libraries then stand
//! for, and the answer is remembered. A hardware encoder that fails the
//! recorder all the same is remembered as such.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use halfling_config::VideoFormat;
pub use halfling_ipc::capture::Encoder;
use halfling_ipc::capture::{RECORDER_REPORT, RecorderReport};

use super::tools::{Tools, output};

/// `software` or `vaapi`, for trying out either way.
const ENCODER_ENV: &str = "HALFLING_ENCODER";
const PATIENCE: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Forced {
    No,
    Software,
    /// Without trying it first, so that the fallback can be seen.
    Hardware,
}

impl Forced {
    fn from_env() -> Self {
        match std::env::var(ENCODER_ENV).as_deref() {
            Ok("software") => Self::Software,
            Ok("vaapi") => Self::Hardware,
            _ => Self::No,
        }
    }
}

pub fn software(format: VideoFormat) -> Encoder {
    let codec = match format {
        VideoFormat::Mp4 => "libx264",
        VideoFormat::Webm => "libvpx",
    };
    Encoder {
        codec: codec.into(),
        hardware: false,
    }
}

fn candidates(format: VideoFormat) -> &'static [&'static str] {
    match format {
        VideoFormat::Mp4 => &["h264_vaapi"],
        VideoFormat::Webm => &["vp9_vaapi", "vp8_vaapi"],
    }
}

pub fn choose(format: VideoFormat, forced: Forced, works: impl Fn(&str) -> bool) -> Encoder {
    let found = match forced {
        Forced::Software => None,
        Forced::Hardware => candidates(format).first(),
        Forced::No => candidates(format).iter().find(|codec| works(codec)),
    };
    found.map_or_else(
        || software(format),
        |codec| Encoder {
            codec: (*codec).into(),
            hardware: true,
        },
    )
}

/// The first of the machine's render nodes.
fn render_node() -> Option<PathBuf> {
    fs::read_dir("/dev/dri")
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("renderD"))
        })
        .min()
}

fn encodes(ffmpeg: &Path, device: &Path, codec: &str) -> bool {
    let mut command = Command::new(ffmpeg);
    command
        .args(["-nostdin", "-hide_banner", "-v", "error", "-vaapi_device"])
        .arg(device)
        .args(["-f", "lavfi", "-i", "color=size=320x240:rate=5"])
        .args([
            "-frames:v",
            "3",
            "-vf",
            "format=nv12,hwupload",
            "-c:v",
            codec,
        ])
        .args(["-f", "null", "-"]);
    output(command, PATIENCE).is_some()
}

/// Whether the recorder knows `--no-cursor`, which the Nix package adds to it.
fn hides_pointer(recorder: &Path) -> bool {
    let mut command = Command::new(recorder);
    command.arg("--help");
    output(command, PATIENCE)
        .is_some_and(|help| String::from_utf8_lossy(&help).contains("--no-cursor"))
}

fn read(state: &Path) -> Option<RecorderReport> {
    serde_json::from_slice(&fs::read(state.join(RECORDER_REPORT)).ok()?).ok()
}

fn write(state: &Path, report: &RecorderReport) {
    let written = fs::create_dir_all(state).and_then(|()| {
        let partial = state.join(format!("{RECORDER_REPORT}.tmp"));
        fs::write(&partial, serde_json::to_vec(report)?)?;
        fs::rename(partial, state.join(RECORDER_REPORT))
    });
    if let Err(error) = written {
        log::warn!("what was found to record with is not remembered: {error}");
    }
}

/// What there is to record with: remembered, unless a program or the graphics
/// device has changed.
pub fn report(tools: &Tools, state: Option<&Path>) -> RecorderReport {
    let forced = Forced::from_env();
    let device = render_node();
    // A link into the Nix store changes target with the version.
    let real = |path: &Option<PathBuf>| {
        path.as_ref()
            .map(|path| fs::canonicalize(path).unwrap_or_else(|_| path.clone()))
    };
    let key = format!(
        "{:?} {:?} {device:?}",
        real(&tools.recorder),
        real(&tools.ffmpeg)
    );
    if forced == Forced::No
        && let Some(known) = state.and_then(read)
        && known.key == key
    {
        return known;
    }
    let works = |codec: &str| match (&tools.ffmpeg, &device) {
        (Some(ffmpeg), Some(device)) => encodes(ffmpeg, device, codec),
        _ => false,
    };
    let report = RecorderReport {
        key,
        found: tools.recorder.is_some(),
        hides_pointer: tools.recorder.as_deref().is_some_and(hides_pointer),
        mp4: choose(VideoFormat::Mp4, forced, works),
        webm: choose(VideoFormat::Webm, forced, works),
    };
    if forced == Forced::No
        && let Some(state) = state
    {
        write(state, &report);
    }
    report
}

/// The hardware encoder for `format` passed the trial and failed the recorder.
pub fn hardware_failed(state: Option<&Path>, format: VideoFormat) {
    let Some(state) = state else { return };
    let Some(mut report) = read(state) else {
        return;
    };
    match format {
        VideoFormat::Mp4 => report.mp4 = software(format),
        VideoFormat::Webm => report.webm = software(format),
    }
    write(state, &report);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hardware_is_used_only_if_it_works() {
        let mp4 = |forced, works: bool| choose(VideoFormat::Mp4, forced, |_| works).codec;
        assert_eq!(mp4(Forced::No, true), "h264_vaapi");
        assert_eq!(mp4(Forced::No, false), "libx264");
        assert_eq!(mp4(Forced::Software, true), "libx264");
        assert_eq!(mp4(Forced::Hardware, false), "h264_vaapi");
        let second = choose(VideoFormat::Webm, Forced::No, |codec| codec == "vp8_vaapi");
        assert_eq!(
            (second.codec.as_str(), second.hardware),
            ("vp8_vaapi", true)
        );
        assert_eq!(software(VideoFormat::Webm).codec, "libvpx");
    }

    #[test]
    fn a_failure_at_work_is_remembered() {
        let dir = std::env::temp_dir().join(format!("halfling-encoder-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let report = RecorderReport {
            key: "k".into(),
            mp4: Encoder {
                codec: "h264_vaapi".into(),
                hardware: true,
            },
            ..RecorderReport::default()
        };
        write(&dir, &report);
        hardware_failed(Some(&dir), VideoFormat::Mp4);
        let after = read(&dir).unwrap();
        assert_eq!(after.mp4, software(VideoFormat::Mp4));
        assert_eq!(after.key, "k");
        fs::remove_dir_all(&dir).unwrap();
    }
}
