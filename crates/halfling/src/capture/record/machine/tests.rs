use std::cell::RefCell;
use std::rc::Rc;

use halfling_config::VideoFormat;
use halfling_ipc::capture::{Record, RecordMode, Sound};

use super::*;
use crate::capture::record::Rect;
use crate::capture::record::encoder::Encoder;

/// What was done to the fake recorders, in order.
type Log = Rc<RefCell<Vec<String>>>;

#[derive(Default)]
struct Fake {
    log: Log,
    broken: bool,
}

struct Child(Log);

impl Handle for Child {
    fn interrupt(&mut self) {
        self.0.borrow_mut().push("interrupt".into());
    }

    fn kill(&mut self) {
        self.0.borrow_mut().push("kill".into());
    }
}

impl Recorder for Fake {
    type Handle = Child;

    fn start(&mut self, spec: &Spec) -> Result<Child, String> {
        if self.broken {
            return Err("not installed".into());
        }
        self.log
            .borrow_mut()
            .push(format!("start {}", spec.encoder.codec));
        Ok(Child(self.log.clone()))
    }
}

struct Scene {
    machine: Machine<Fake>,
    log: Log,
    start: Instant,
    now: Instant,
}

impl Scene {
    fn new() -> Self {
        let fake = Fake::default();
        let log = fake.log.clone();
        let start = Instant::now();
        Self {
            machine: Machine::new(fake),
            log,
            start,
            now: start,
        }
    }

    fn at(&mut self, ms: u64) -> Instant {
        self.now = self.start + Duration::from_millis(ms);
        self.now
    }

    fn tick(&mut self, ms: u64) -> Vec<String> {
        let now = self.at(ms);
        names(&self.machine.tick(Some(u64::MAX), now))
    }

    fn log(&self) -> Vec<String> {
        self.log.borrow().clone()
    }

    /// Up and running, with `change` made to the spec.
    fn running(change: impl FnOnce(&mut Spec)) -> Self {
        let mut scene = Self::new();
        scene.machine.start(job(0), scene.now).unwrap();
        let mut made = spec();
        change(&mut made);
        let effects = scene.machine.prepared(1, Ok(made), scene.now);
        assert_eq!(names(&effects), ["began"]);
        scene
    }
}

fn job(delay: u32) -> Job {
    Job {
        ticket: 1,
        record: Record {
            delay,
            ..Record::default()
        },
        output: "DP-1".into(),
        region: None,
    }
}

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
        working: "/v/a.mkv".into(),
        path: "/v/a.mp4".into(),
        most: None,
        floor: 500,
    }
}

fn names(effects: &[Effect]) -> Vec<String> {
    effects
        .iter()
        .map(|effect| match effect {
            Effect::Select(_) => "select".into(),
            Effect::HideSelector => "hide selector".into(),
            Effect::Countdown(n) => format!("countdown {n}"),
            Effect::HideCountdown => "hide countdown".into(),
            Effect::Prepare(_) => "prepare".into(),
            Effect::Began(_) => "began".into(),
            Effect::HardwareFailed(_) => "hardware failed".into(),
            Effect::Finished(_, reason) => format!("finished {reason:?}"),
            Effect::Abandoned(_, why) => format!("abandoned {why:?}"),
            Effect::Unwanted(_) => "unwanted".into(),
        })
        .collect()
}

#[test]
fn a_delay_counts_down_and_only_then_prepares() {
    let mut scene = Scene::new();
    let effects = scene.machine.start(job(2), scene.now).unwrap();
    assert_eq!(names(&effects), ["countdown 2"]);
    assert_eq!(scene.tick(500), ["countdown 2"]);
    assert_eq!(scene.tick(1500), ["countdown 1"]);
    assert_eq!(scene.tick(2000), ["hide countdown", "prepare"]);
    assert!(scene.log().is_empty());
    let now = scene.now;
    assert_eq!(
        names(&scene.machine.prepared(1, Ok(spec()), now)),
        ["began"]
    );
    assert_eq!(scene.log(), ["start libx264"]);
    let now = scene.at(12_500);
    let status = scene.machine.status(now).unwrap();
    assert_eq!((status.state, status.seconds), ("recording", 10));
    assert_eq!(status.what, "screen DP-1");
}

#[test]
fn one_recording_at_a_time() {
    let mut scene = Scene::running(|_| {});
    assert!(scene.machine.start(job(0), scene.now).is_none());
}

#[test]
fn a_region_is_chosen_first() {
    let mut scene = Scene::new();
    let mut wanted = job(3);
    wanted.record.mode = RecordMode::Region;
    let effects = scene.machine.start(wanted.clone(), scene.now).unwrap();
    assert_eq!(names(&effects), ["select"]);
    let effects = scene.machine.selected(Rect::default(), (0, 0), scene.now);
    assert_eq!(names(&effects), ["hide selector", "countdown 3"]);

    // Canceled, nothing is recorded.
    let mut scene = Scene::new();
    scene.machine.start(wanted, scene.now).unwrap();
    let effects = scene.machine.cancel(scene.now);
    assert_eq!(names(&effects), ["hide selector", "abandoned None"]);
    assert!(!scene.machine.busy() && scene.log().is_empty());
}

#[test]
fn every_way_to_stop_asks_the_recorder_once_and_then_finishes() {
    for reason in [
        Reason::User,
        Reason::Locked,
        Reason::OutputLost,
        Reason::Shutdown,
    ] {
        let mut scene = Scene::running(|_| {});
        let now = scene.at(100);
        scene.machine.stop(reason, now);
        assert!(scene.machine.stop(Reason::User, now).is_empty());
        assert_eq!(scene.machine.status(now).unwrap().state, "stopping");
        assert_eq!(scene.log(), ["start libx264", "interrupt"]);
        let effects = scene.machine.exited(1, false, now);
        assert_eq!(names(&effects), [format!("finished Some({reason:?})")]);
        assert!(!scene.machine.busy());
    }
}

#[test]
fn a_recorder_that_does_not_end_is_killed_once() {
    let mut scene = Scene::running(|_| {});
    let now = scene.at(1000);
    scene.machine.stop(Reason::User, now);
    assert!(scene.tick(2000).is_empty());
    assert!(scene.tick(9000).is_empty());
    assert!(scene.tick(9500).is_empty());
    assert_eq!(scene.log(), ["start libx264", "interrupt", "kill"]);
}

#[test]
fn lock_calls_off_what_has_not_begun() {
    for delay in [0, 5] {
        let mut scene = Scene::new();
        scene.machine.start(job(delay), scene.now).unwrap();
        let effects = scene.machine.stop(Reason::Locked, scene.now);
        assert!(names(&effects).contains(&"abandoned None".to_owned()));
        // What was being prepared for it is not used.
        let effects = scene.machine.prepared(1, Ok(spec()), scene.now);
        assert_eq!(names(&effects), ["unwanted"]);
        assert!(scene.log().is_empty());
    }
}

#[test]
fn a_lost_output_stops_only_the_recording_on_it() {
    let mut scene = Scene::running(|_| {});
    let now = scene.now;
    let present = ["DP-1".to_owned(), "DP-2".to_owned()];
    assert!(scene.machine.output_gone(&present, now).is_empty());
    let effects = scene.machine.output_gone(&["DP-2".to_owned()], now);
    assert!(effects.is_empty());
    assert_eq!(scene.machine.status(now).unwrap().state, "stopping");
}

#[test]
fn the_disk_floor_and_the_longest_length_stop_it() {
    let mut scene = Scene::running(|spec| spec.most = Some(Duration::from_secs(60)));
    assert!(scene.tick(59_000).is_empty());
    scene.tick(60_000);
    let effects = scene.machine.exited(1, false, scene.now);
    assert_eq!(names(&effects), ["finished Some(MaxLength)"]);

    let mut scene = Scene::running(|_| {});
    let now = scene.at(1000);
    assert!(scene.machine.tick(Some(500), now).is_empty());
    assert!(scene.machine.tick(None, now).is_empty());
    scene.machine.tick(Some(499), now);
    let effects = scene.machine.exited(1, false, now);
    assert_eq!(names(&effects), ["finished Some(DiskFull)"]);
}

#[test]
fn a_recorder_that_cannot_start_or_dies_is_reported() {
    let mut scene = Scene::new();
    scene.machine.recorder.broken = true;
    scene.machine.start(job(0), scene.now).unwrap();
    let effects = scene.machine.prepared(1, Ok(spec()), scene.now);
    assert_eq!(
        names(&effects),
        ["unwanted", "abandoned Some(\"not installed\")"]
    );
    assert!(!scene.machine.busy());

    // With software it is not tried again, early or late.
    for ms in [100, 60_000] {
        let mut scene = Scene::running(|_| {});
        let now = scene.at(ms);
        assert_eq!(
            names(&scene.machine.exited(1, false, now)),
            ["finished None"]
        );
    }
}

#[test]
fn a_hardware_encoder_that_fails_at_once_gives_way_to_software() {
    let hardware = |spec: &mut Spec| {
        spec.encoder = Encoder {
            codec: "h264_vaapi".into(),
            hardware: true,
        };
    };
    let mut scene = Scene::running(hardware);
    let now = scene.at(500);
    let effects = scene.machine.exited(1, false, now);
    assert_eq!(names(&effects), ["hardware failed", "began"]);
    assert_eq!(scene.log(), ["start h264_vaapi", "start libx264"]);

    // After working for a while it is a crash like any other.
    let mut scene = Scene::running(hardware);
    let now = scene.at(20_000);
    assert_eq!(
        names(&scene.machine.exited(1, false, now)),
        ["finished None"]
    );
    // Nor is one whose output changed under it: that is not the encoder's fault.
    let mut scene = Scene::running(hardware);
    let now = scene.at(500);
    assert_eq!(
        names(&scene.machine.exited(1, true, now)),
        ["finished Some(OutputChanged)"]
    );
    // What it was asked to stop for comes first.
    let mut scene = Scene::running(|_| {});
    let now = scene.at(500);
    scene.machine.stop(Reason::Locked, now);
    assert_eq!(
        names(&scene.machine.exited(1, true, now)),
        ["finished Some(Locked)"]
    );
    // And one that was asked to stop is not started again.
    let mut scene = Scene::running(hardware);
    let now = scene.at(500);
    scene.machine.stop(Reason::User, now);
    assert_eq!(
        names(&scene.machine.exited(1, false, now)),
        ["finished Some(User)"]
    );
}
