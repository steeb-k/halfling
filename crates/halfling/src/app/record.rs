//! The shell's side of screen recording: what the state machine asks to be
//! done, the indicator, what stops a recording and the notification at its end.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use halfling_config::capture::Dirs;
use halfling_ipc::Response;
use halfling_ipc::capture::{Record, RecordAction, Recording, Sound};
use halfling_services::audio;
use halfling_services::notifications::{DEFAULT, Image, Post, Slot};
use relm4::ComponentController as _;

use super::capture::{CLEAR, answer, monitor, refusal};
use super::{LOCKED, Msg, Shell};
use crate::bar::Update;
use crate::bar::recording::Indicator;
use crate::capture::record::finalize::{Made, finalize};
use crate::capture::record::left::{self, Left};
use crate::capture::record::machine::{Effect, Machine, PATIENCE, Reason};
use crate::capture::record::prepare::{self, Places, prepare};
use crate::capture::record::tools::Tools;
use crate::capture::record::wf::WfRecorder;
use crate::capture::record::{Job, Spec, encoder};
use crate::capture::region::Rect;
use crate::capture::{Countdown, Selector};
use crate::panels::Panel;
use crate::session;

/// How often a recording is looked after. A locker the shell did not start is
/// noticed within this.
const TICK: Duration = Duration::from_millis(100);

#[derive(Debug)]
pub enum RecordMsg {
    /// The region has been confirmed: where on the output, and the output's
    /// corner.
    Selected(Rect, (i32, i32)),
    /// The selector or the countdown was canceled.
    Cancel,
    /// Stop the recording.
    Stop,
    /// Surfaces that must not be in the picture are gone.
    Cleared(Box<Job>),
    Prepared(u64, Result<Box<(Spec, Tools)>, String>),
    Tick,
    /// The session has been locked, by whatever locker.
    Locked,
    /// The recorder of this ticket has ended.
    Exited(u64),
    Finalized(Box<Finalized>),
    /// A button of the notification.
    Action(u64, String),
}

/// What came of a recorder that has ended.
#[derive(Debug)]
pub struct Finalized {
    pid: Option<u32>,
    result: Result<Made, String>,
    reason: Option<Reason>,
}

pub(super) struct Recorder {
    machine: Machine<WfRecorder>,
    selector: Selector,
    countdown: Countdown,
    ticket: u64,
    /// Who asked to start, by ticket.
    starting: HashMap<u64, mpsc::Sender<Response>>,
    /// Who asked to stop and waits for the file.
    stopping: Vec<mpsc::Sender<Response>>,
    timer: Option<glib::SourceId>,
    /// The process the note on disk is about.
    noted: Option<u32>,
    pub(super) indicator: Option<Indicator>,
    /// How the recorded output was when the recorder started.
    shape: Option<Shape>,
    /// The shell is waiting for the recorder before it ends.
    quitting: bool,
    notified: u64,
    last: Option<(u64, PathBuf)>,
}

impl Recorder {
    pub(super) fn new(shell: &relm4::Sender<Msg>) -> Self {
        let log = super::capture::runtime().map(|dir| dir.join("halfling-recorder.log"));
        let input = shell.clone();
        let wf = WfRecorder::new(log, move |ticket| {
            // Fails only during shutdown.
            let _ = input.send(message(RecordMsg::Exited(ticket)));
        });
        Self {
            machine: Machine::new(wf),
            selector: Selector::new(shell),
            countdown: Countdown::new(shell, "Recording", || message(RecordMsg::Cancel)),
            ticket: 0,
            starting: HashMap::new(),
            stopping: Vec::new(),
            timer: None,
            noted: None,
            indicator: None,
            shape: None,
            quitting: false,
            notified: 0,
            last: None,
        }
    }

    pub(super) fn selecting(&self) -> bool {
        self.selector.visible()
    }
}

/// What of an output a recorder depends on: its size and its scale.
type Shape = (i32, i32, f64);

fn shape(connector: &str) -> Option<Shape> {
    let monitor = monitor(Some(connector))?;
    let area = monitor.geometry();
    Some((area.width(), area.height(), monitor.scale()))
}

/// Whether the output is there still, but not as it was.
fn reshaped(before: Option<Shape>, now: Option<Shape>) -> bool {
    before.zip(now).is_some_and(|(before, now)| before != now)
}

fn message(message: RecordMsg) -> Msg {
    Msg::Record(Box::new(message))
}

fn connectors() -> Vec<String> {
    let Some(display) = gdk::Display::default() else {
        return Vec::new();
    };
    display
        .monitors()
        .iter::<gdk::Monitor>()
        .filter_map(Result::ok)
        .filter_map(|monitor| monitor.connector())
        .map(Into::into)
        .collect()
}

/// Runs `work` on a thread of its own, which may block.
fn elsewhere(work: impl FnOnce() + Send + 'static) {
    if let Err(error) = thread::Builder::new().name("recording".into()).spawn(work) {
        log::error!("cannot start a thread for the recording: {error}");
    }
}

/// Removes the mixed source made for a recording.
fn unmix(spec: &Spec) {
    if let Some(mix) = spec.mix.clone() {
        elsewhere(move || mix.unload());
    }
}

/// What an earlier shell left: sound modules, running recorders and unfinished
/// files. Then looks at what there is to record with, so that the first
/// recording does not wait for it.
pub(super) fn recover(input: &relm4::Sender<Msg>, state: Option<PathBuf>) {
    let input = input.clone();
    elsewhere(move || {
        audio::unload_leftovers();
        let tools = Tools::find();
        for left in left::recover(state.as_deref()) {
            let result = finalize(&left, &tools);
            let finalized = Finalized {
                pid: Some(left.pid),
                result,
                reason: Some(Reason::Shutdown),
            };
            let _ = input.send(message(RecordMsg::Finalized(Box::new(finalized))));
        }
        encoder::report(&tools, state.as_deref());
    });
}

fn why(reason: Option<Reason>) -> Option<&'static str> {
    match reason {
        Some(Reason::User) => None,
        Some(Reason::Locked) => Some("Stopped because the screen was locked"),
        Some(Reason::OutputLost) => Some("Stopped because the display was disconnected"),
        Some(Reason::OutputChanged) => Some("Stopped because the display's settings changed"),
        Some(Reason::DiskFull) => Some("Stopped because the disk is nearly full"),
        Some(Reason::MaxLength) => Some("Stopped at the longest length set"),
        Some(Reason::Shutdown) => Some("Stopped because halfling restarted"),
        None => Some("The recorder ended on its own"),
    }
}

fn length(seconds: u64) -> String {
    match seconds / 3600 {
        0 => format!("{}:{:02}", seconds / 60, seconds % 60),
        hours => format!("{hours}:{:02}:{:02}", seconds / 60 % 60, seconds % 60),
    }
}

/// The body of the notification about a saved recording. What is out of the
/// ordinary comes first; a long body is cut off at its end.
fn body(made: &Made, reason: Option<Reason>) -> String {
    let name = made.path.file_name().unwrap_or_default().to_string_lossy();
    let size = glib::format_size(made.bytes);
    let mut lines: Vec<String> = why(reason)
        .map(|why| format!("{why}."))
        .into_iter()
        .collect();
    lines.extend(made.notes.iter().map(|note| format!("{note}.")));
    lines.push(match made.seconds {
        Some(seconds) => format!("{} · {size} · {name}", length(seconds)),
        None => format!("{size} · {name}"),
    });
    lines.join("\n")
}

impl Shell {
    fn record_status(&self) -> Recording {
        match self.record.machine.status(Instant::now()) {
            Some(status) => Recording {
                state: status.state.into(),
                what: Some(status.what),
                seconds: status.seconds,
                path: status.path.map(|path| path.display().to_string()),
            },
            None => Recording {
                state: "idle".into(),
                what: None,
                seconds: 0,
                path: None,
            },
        }
    }

    pub(super) fn record_requested(&mut self, action: RecordAction, reply: mpsc::Sender<Response>) {
        match action {
            RecordAction::Status => {
                answer(Some(reply), Response::Recording(self.record_status()));
            }
            RecordAction::Start(record) => {
                let output = self.focused().0;
                self.record_start(record, output, Some(reply));
            }
            RecordAction::Stop => {
                if !self.record.machine.busy() {
                    answer(Some(reply), refusal("nothing is being recorded"));
                    return;
                }
                self.record.stopping.push(reply);
                self.record_stop(Reason::User);
            }
            RecordAction::Toggle => {
                if self.record.machine.busy() {
                    self.record.stopping.push(reply);
                    self.record_stop(Reason::User);
                } else {
                    // Not the toolbar's options: as with the keys that take a
                    // screenshot at once, it is always the same.
                    let output = self.focused().0;
                    self.record_start(Record::default(), output, Some(reply));
                }
            }
        }
    }

    /// `output` is the connector to record, else the first there is.
    pub(super) fn record_start(
        &mut self,
        record: Record,
        output: Option<String>,
        reply: Option<mpsc::Sender<Response>>,
    ) {
        if self.session_lock.is_locked() {
            answer(reply, refusal(LOCKED));
            return;
        }
        let present = connectors();
        let output = output
            .filter(|output| present.contains(output))
            .or_else(|| present.first().cloned());
        let Some(output) = output else {
            answer(reply, refusal("there is no display to record"));
            return;
        };
        self.record.ticket += 1;
        let job = Job {
            ticket: self.record.ticket,
            record,
            output,
            region: None,
        };
        let ticket = job.ticket;
        match self.record.machine.start(job, Instant::now()) {
            Some(effects) => {
                if let Some(reply) = reply {
                    self.record.starting.insert(ticket, reply);
                }
                self.record_effects(effects);
            }
            None => answer(reply, refusal("a recording is already under way")),
        }
    }

    pub(super) fn record_stop(&mut self, reason: Reason) {
        let effects = self.record.machine.stop(reason, Instant::now());
        self.record_effects(effects);
    }

    /// Calls off a recording that has not begun.
    pub(super) fn record_cancel(&mut self) {
        let effects = self.record.machine.cancel(Instant::now());
        self.record_effects(effects);
    }

    pub(super) fn record_outputs_changed(&mut self) {
        let effects = self
            .record
            .machine
            .output_gone(&connectors(), Instant::now());
        self.record_effects(effects);
    }

    /// Asked to quit. False if that has to wait for the recorder to end; the
    /// next shell finishes its file.
    pub(super) fn record_quit(&mut self) -> bool {
        let running = self.record.machine.running().is_some();
        if !running {
            self.record_cancel();
            return true;
        }
        if std::mem::replace(&mut self.record.quitting, true) {
            return true;
        }
        self.record_stop(Reason::Shutdown);
        let input = self.input.clone();
        glib::timeout_add_local_once(PATIENCE / 2, move || {
            let _ = input.send(Msg::Quit);
        });
        false
    }

    pub(super) fn record_asked(&mut self, message: RecordMsg) {
        match message {
            RecordMsg::Selected(rect, origin) => {
                let effects = self.record.machine.selected(rect, origin, Instant::now());
                self.record_effects(effects);
            }
            RecordMsg::Cancel => self.record_cancel(),
            RecordMsg::Stop => self.record_stop(Reason::User),
            RecordMsg::Cleared(job) => self.record_prepare(*job),
            RecordMsg::Prepared(ticket, prepared) => self.record_prepared(ticket, prepared),
            RecordMsg::Tick => self.record_tick(),
            RecordMsg::Locked => self.record_stop(Reason::Locked),
            RecordMsg::Exited(ticket) => {
                let changed = self.record_reshaped();
                let effects = self.record.machine.exited(ticket, changed, Instant::now());
                self.record_effects(effects);
            }
            RecordMsg::Finalized(finalized) => self.record_finalized(*finalized),
            RecordMsg::Action(number, key) => self.record_action(number, &key),
        }
    }

    /// Whether the recorded output has changed since the recorder started.
    fn record_reshaped(&self) -> bool {
        let running = self.record.machine.running();
        running.is_some_and(|spec| reshaped(self.record.shape, shape(&spec.output)))
    }

    fn record_tick(&mut self) {
        if self.session_lock.is_locked() {
            self.record_stop(Reason::Locked);
        }
        // The recorder ends by itself when the picture gets smaller; when it
        // gets larger it would go on with a corner of it.
        if self.record_reshaped() {
            self.record_stop(Reason::OutputChanged);
        }
        let free = self
            .record
            .machine
            .running()
            .and_then(|spec| prepare::free(spec.working.parent()?));
        let effects = self.record.machine.tick(free, Instant::now());
        self.record_effects(effects);
    }

    fn record_effects(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            self.record_effect(effect);
        }
        self.record_sync();
    }

    fn record_effect(&mut self, effect: Effect) {
        match effect {
            Effect::Select(job) => match monitor(Some(&job.output)) {
                Some(monitor) => {
                    self.close_others(Panel::Capture);
                    self.capture.toolbar.hide();
                    self.record.selector.open(&monitor);
                    self.sync_panels();
                }
                None => self.record_cancel(),
            },
            Effect::HideSelector => {
                self.record.selector.hide();
                self.sync_panels();
            }
            Effect::Countdown(seconds) => {
                let output = self.record.machine.status(Instant::now());
                let monitor = output.and_then(|status| monitor(status.what.strip_prefix("on ")));
                self.record.countdown.show(seconds, monitor.as_ref());
            }
            Effect::HideCountdown => self.record.countdown.hide(),
            Effect::Prepare(job) => self.record_clear(job),
            Effect::Began(spec) => self.record_began(&spec),
            Effect::HardwareFailed(spec) => {
                log::warn!(
                    "the {} encoder did not work; using software",
                    spec.encoder.codec
                );
                encoder::hardware_failed(self.paths.state.as_deref(), spec.format);
                if let Some(pid) = self.record.noted.take() {
                    left::remove(self.paths.state.as_deref(), pid);
                }
            }
            Effect::Finished(spec, reason) => self.record_finished(*spec, reason),
            Effect::Abandoned(ticket, why) => self.record_abandoned(ticket, why),
            Effect::Unwanted(spec) => unmix(&spec),
        }
    }

    /// Puts away what must not be in the video, and waits for it to be gone.
    fn record_clear(&mut self, job: Job) {
        self.capture.toolbar.hide();
        self.record.selector.hide();
        self.record.countdown.hide();
        self.osd.hide();
        let notifications = &self.services.notifications;
        if self.config.capture.hide_notifications {
            notifications.set_silenced(true);
        }
        notifications.retire_own();
        if let Some(display) = gdk::Display::default() {
            display.sync();
        }
        let input = self.input.clone();
        glib::timeout_add_local_once(CLEAR, move || {
            let _ = input.send(message(RecordMsg::Cleared(Box::new(job))));
        });
    }

    fn record_prepare(&mut self, job: Job) {
        let sources = match job.record.audio {
            Sound::None => Default::default(),
            _ => self.services.audio.record_sources(),
        };
        let places = Places {
            capture: self.config.capture.clone(),
            dirs: Dirs::from_env(),
            sources,
            state: self.paths.state.clone(),
        };
        let input = self.input.clone();
        elsewhere(move || {
            let tools = Tools::find();
            let prepared = prepare(&job, &places, &tools, &chrono::Local::now())
                .map(|spec| Box::new((spec, tools)));
            let _ = input.send(message(RecordMsg::Prepared(job.ticket, prepared)));
        });
    }

    fn record_prepared(&mut self, ticket: u64, prepared: Result<Box<(Spec, Tools)>, String>) {
        let spec = prepared.map(|prepared| {
            let (spec, tools) = *prepared;
            if let Some(program) = tools.recorder {
                self.record.machine.recorder().set_program(program);
            }
            spec
        });
        // Popups leave a moment after they are told to.
        if let Some(display) = gdk::Display::default() {
            display.sync();
        }
        if self.session_lock.is_locked() {
            self.record_stop(Reason::Locked);
        }
        let effects = self.record.machine.prepared(ticket, spec, Instant::now());
        self.record_effects(effects);
    }

    fn record_began(&mut self, spec: &Spec) {
        self.record.shape = shape(&spec.output);
        if let Some(handle) = self.record.machine.handle() {
            let pid = handle.pid();
            self.record.noted = Some(pid);
            left::write(self.paths.state.as_deref(), &Left::new(pid, spec, false));
        }
        // Nobody may be touching the machine while it records.
        let todo = self.session_lock.set_held_awake(true);
        self.idle_asked(todo);
        let reply = self.record.starting.remove(&spec.ticket);
        answer(reply, Response::Recording(self.record_status()));
    }

    /// What holds while a recording does, undone.
    fn record_release(&mut self) {
        self.services.notifications.set_silenced(false);
        let todo = self.session_lock.set_held_awake(false);
        self.idle_asked(todo);
    }

    fn record_finished(&mut self, spec: Spec, reason: Option<Reason>) {
        self.record_release();
        let pid = self.record.noted.take();
        if self.record.quitting {
            // The note stays: the next shell finishes the file.
            if let Some(mix) = &spec.mix {
                mix.unload();
            }
            let _ = self.input.send(Msg::Quit);
            return;
        }
        let left = Left::new(
            pid.unwrap_or_default(),
            &spec,
            reason == Some(Reason::Locked),
        );
        if left.locked && pid.is_some() {
            left::write(self.paths.state.as_deref(), &left);
        }
        let said = self.record.machine.recorder().said();
        let tools = Tools::find();
        let input = self.input.clone();
        elsewhere(move || {
            if let Some(mix) = &spec.mix {
                mix.unload();
            }
            let result = finalize(&left, &tools).map_err(|error| match &said {
                Some(said) if reason.is_none() => format!("{error}: {said}"),
                _ => error,
            });
            let finalized = Finalized {
                pid,
                result,
                reason,
            };
            let _ = input.send(message(RecordMsg::Finalized(Box::new(finalized))));
        });
    }

    fn record_abandoned(&mut self, ticket: u64, why: Option<String>) {
        self.record_release();
        let reply = self.record.starting.remove(&ticket);
        answer(
            reply,
            refusal(why.clone().unwrap_or_else(|| "nothing was recorded".into())),
        );
        for reply in self.record.stopping.drain(..) {
            answer(Some(reply), Response::Ok);
        }
        if let Some(why) = why {
            self.record_failed(why);
        }
    }

    fn record_finalized(&mut self, finalized: Finalized) {
        let Finalized {
            pid,
            result,
            reason,
        } = finalized;
        if let Some(pid) = pid {
            left::remove(self.paths.state.as_deref(), pid);
        }
        let response = match result {
            Ok(made) => {
                let response = Response::Recording(Recording {
                    state: "saved".into(),
                    what: None,
                    seconds: made.seconds.unwrap_or_default(),
                    path: Some(made.path.display().to_string()),
                });
                self.record_saved(made, reason);
                response
            }
            Err(error) => {
                self.record_failed(error.clone());
                refusal(error)
            }
        };
        for reply in self.record.stopping.drain(..) {
            answer(Some(reply), response.clone());
        }
    }

    fn record_post(&mut self, mut post: Post, path: Option<PathBuf>) {
        post.app_name = "Screen Capture";
        self.record.notified += 1;
        let number = self.record.notified;
        self.record.last = path.map(|path| (number, path));
        let input = self.input.clone();
        self.services
            .notifications
            .post(Slot::Recording, post, move |key| {
                let _ = input.send(message(RecordMsg::Action(number, key.to_owned())));
            });
    }

    fn record_failed(&mut self, why: String) {
        log::warn!("screen recording: {why}");
        self.record_post(
            Post {
                icon: "dialog-error-symbolic",
                summary: "Screen Recording Failed".into(),
                body: why,
                ..Post::default()
            },
            None,
        );
    }

    fn record_saved(&mut self, made: Made, reason: Option<Reason>) {
        let body = body(&made, reason);
        self.record_post(
            Post {
                icon: "camera-video-symbolic",
                summary: "Screen Recording Saved".into(),
                body,
                image: made.thumbnail.map(|(width, height, rgba)| Image {
                    width,
                    height,
                    rgba: rgba.into(),
                }),
                actions: vec![
                    (DEFAULT, "Open"),
                    ("open", "Open"),
                    ("show", "Show in Files"),
                    ("delete", "Delete"),
                ],
                ..Post::default()
            },
            Some(made.path),
        );
    }

    fn record_action(&mut self, number: u64, key: &str) {
        let Some((_, path)) = self.record.last.clone().filter(|(n, _)| *n == number) else {
            return;
        };
        let dismiss = |shell: &Self| shell.services.notifications.dismiss_own(Slot::Recording);
        if key == "delete" {
            match std::fs::remove_file(&path) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => self.record_post(
                    Post {
                        icon: "dialog-error-symbolic",
                        summary: "Screen Recording Not Deleted".into(),
                        body: format!("{}: {error}", path.display()),
                        ..Post::default()
                    },
                    None,
                ),
                _ => dismiss(self),
            }
        } else if !path.exists() {
            self.record_post(
                Post {
                    icon: "dialog-error-symbolic",
                    summary: "Screen Recording Not Found".into(),
                    body: format!("{} is not there any more", path.display()),
                    ..Post::default()
                },
                None,
            );
        } else if key == "show" {
            self.show_in_files(Path::new(&path));
            dismiss(self);
        } else {
            session::open_link(&self.niri, &gio::File::for_path(&path).uri());
            dismiss(self);
        }
    }

    /// The timer, and the indicator on the bars.
    fn record_sync(&mut self) {
        let busy = self.record.machine.busy();
        if busy && self.record.timer.is_none() {
            let input = self.input.clone();
            self.record.timer = Some(glib::timeout_add_local(TICK, move || {
                // Fails only during shutdown.
                let _ = input.send(message(RecordMsg::Tick));
                glib::ControlFlow::Continue
            }));
        } else if !busy && let Some(timer) = self.record.timer.take() {
            timer.remove();
        }

        let indicator = self.record.machine.running().and_then(|_| {
            let status = self.record.machine.status(Instant::now())?;
            Some(Indicator {
                what: status.what,
                seconds: status.seconds,
            })
        });
        if indicator == self.record.indicator {
            return;
        }
        let forced = indicator.is_some() != self.record.indicator.is_some();
        self.record.indicator = indicator.clone();
        // A bar that was turned off shows for as long as the recording does.
        if forced {
            self.sync_bars();
        }
        let update = Update::Recording(indicator);
        for (_, bar) in &self.bars {
            bar.emit(update.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use halfling_ipc::capture::RecordMode;

    use super::*;

    #[test]
    fn the_notification_says_how_long_how_big_and_why_it_stopped() {
        let made = Made {
            path: "/v/Screencast.mp4".into(),
            seconds: Some(75),
            bytes: 1_200_000,
            thumbnail: None,
            notes: vec!["No sound was recorded".into()],
        };
        let said = body(&made, Some(Reason::Locked));
        let lines: Vec<&str> = said.lines().collect();
        assert_eq!(lines[0], "Stopped because the screen was locked.");
        assert_eq!(lines[1], "No sound was recorded.");
        assert!(lines[2].starts_with("1:15 · 1.2"), "{said}");
        assert!(lines[2].ends_with(" · Screencast.mp4"), "{said}");
        assert_eq!(body(&made, Some(Reason::User)).lines().count(), 2);
        assert_eq!(length(3723), "1:02:03");
        let said = body(&made, Some(Reason::OutputChanged));
        assert!(said.starts_with("Stopped because the display's settings changed.\n"));
    }

    #[test]
    fn an_output_has_changed_only_if_it_is_there_and_different() {
        let before = Some((640, 400, 2.0));
        assert!(!reshaped(before, before));
        assert!(reshaped(before, Some((1280, 800, 1.0))));
        assert!(reshaped(before, Some((400, 640, 2.0))));
        // Gone is another reason, and an unknown start says nothing.
        assert!(!reshaped(before, None));
        assert!(!reshaped(None, before));
    }

    #[test]
    fn the_direct_key_records_the_screen_plainly() {
        let record = Record::default();
        assert_eq!(record.mode, RecordMode::Screen);
        assert_eq!(record.audio, Sound::None);
        assert_eq!((record.delay, record.pointer, record.fps), (0, false, None));
    }
}
