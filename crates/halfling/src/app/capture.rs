//! The shell's side of screen capture: the surfaces, asking niri, and the one
//! notification that says what came of it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use halfling_config::capture::Dirs;
use halfling_ipc::Response;
use halfling_ipc::capture::{CaptureAction, CaptureMode, Take};
use halfling_niri::{Screenshot, Shot, ShotResult};
use halfling_services::notifications::{DEFAULT, Image, Post, Slot};

use super::{LOCKED, Msg, Shell};
use crate::capture::files::{self, Picture, Places};
use crate::capture::machine::{Effect, Job, Machine, Outcome, Target};
use crate::capture::options::Options;
use crate::capture::record::machine::Reason;
use crate::capture::{CaptureMsg, Countdown, Sentinel, Toolbar};
use crate::panels::Panel;
use crate::session;

/// Between putting halfling's surfaces away and asking niri, on top of the
/// round trip that says niri has seen them go.
pub(super) const CLEAR: Duration = Duration::from_millis(80);

/// What the last notification's actions act on.
struct Last {
    number: u64,
    /// The file, if one was kept.
    path: Option<String>,
    png: Rc<Vec<u8>>,
}

pub(super) struct Capture {
    machine: Machine,
    pub(super) toolbar: Toolbar,
    countdown: Countdown,
    sentinel: Sentinel,
    /// The window and the output as they were when the toolbar was opened.
    window: Option<u64>,
    output: Option<String>,
    /// Where the countdown shows.
    counting_on: Option<String>,
    ticket: u64,
    /// Who waits on the control socket, by ticket.
    replies: HashMap<u64, mpsc::Sender<Response>>,
    timer: Option<glib::SourceId>,
    notified: u64,
    last: Option<Last>,
}

impl Capture {
    pub(super) fn new(shell: &relm4::Sender<Msg>) -> Self {
        files::clear_passing(runtime().as_deref());
        Self {
            machine: Machine::default(),
            toolbar: Toolbar::new(shell),
            countdown: Countdown::new(shell, "Capture", || {
                Msg::Capture(CaptureMsg::CancelCountdown)
            }),
            sentinel: Sentinel::new(shell),
            window: None,
            output: None,
            counting_on: None,
            ticket: 0,
            replies: HashMap::new(),
            timer: None,
            notified: 0,
            last: None,
        }
    }
}

pub(super) fn runtime() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from)
}

pub(super) fn monitor(connector: Option<&str>) -> Option<gdk::Monitor> {
    let connector = connector?;
    gdk::Display::default()?
        .monitors()
        .iter::<gdk::Monitor>()
        .filter_map(Result::ok)
        .find(|monitor| monitor.connector().as_deref() == Some(connector))
}

pub(super) fn refusal(message: impl Into<String>) -> Response {
    Response::Error {
        message: message.into(),
    }
}

pub(super) fn answer(reply: Option<mpsc::Sender<Response>>, response: Response) {
    // The client may have given up.
    if let Some(reply) = reply {
        let _ = reply.send(response);
    }
}

impl Shell {
    pub(super) fn focused(&self) -> (Option<String>, Option<u64>) {
        match self.snapshot.focused() {
            Some((output, window)) => (Some(output.to_owned()), window),
            None => (None, None),
        }
    }

    /// Opens the toolbar, or closes it if it is open.
    pub(super) fn capture_toolbar(&mut self) -> Response {
        if self.session_lock.is_locked() {
            return refusal(LOCKED);
        }
        if self.capture.toolbar.visible() {
            self.capture.toolbar.hide();
            return Response::Ok;
        }
        let effects = self.capture.machine.cancel_countdown();
        self.capture_effects(effects);
        self.record_cancel();
        // Before it takes the keyboard.
        (self.capture.output, self.capture.window) = self.focused();
        self.close_others(Panel::Capture);
        let monitor = monitor(self.capture.output.as_deref());
        self.capture.toolbar.show(
            Options::load(self.paths.state.as_deref()),
            monitor.as_ref(),
            self.config.niri.input.touchpad.natural_scroll,
            self.config.capture.frame_rate,
            self.niri_features
                .copy_option
                .then_some(self.config.capture.copy_to_clipboard),
            self.record.indicator.is_some(),
        );
        Response::Ok
    }

    /// A request on the control socket, answered when the capture has ended.
    pub(super) fn capture_requested(
        &mut self,
        action: CaptureAction,
        reply: mpsc::Sender<Response>,
    ) {
        match action {
            CaptureAction::Toolbar => answer(Some(reply), self.capture_toolbar()),
            CaptureAction::Take(_) if self.session_lock.is_locked() => {
                answer(Some(reply), refusal(LOCKED));
            }
            CaptureAction::Take(take)
                if take.copy == Some(false) && !self.niri_features.copy_option =>
            {
                let why = "this niri cannot leave a screenshot off the clipboard";
                answer(Some(reply), refusal(why));
            }
            CaptureAction::Take(take) => self.capture_start(take, None, None, Some(reply)),
            CaptureAction::Record(action) => self.record_requested(action, reply),
        }
    }

    fn capture_start(
        &mut self,
        take: Take,
        window: Option<u64>,
        output: Option<String>,
        reply: Option<mpsc::Sender<Response>>,
    ) {
        self.capture.ticket += 1;
        let job = Job {
            ticket: self.capture.ticket,
            take,
            window,
            output,
        };
        if let Some(reply) = reply {
            self.capture.replies.insert(job.ticket, reply);
        }
        self.capture.counting_on = job.output.clone().or_else(|| self.focused().0);
        let effects = self.capture.machine.start(job, Instant::now());
        self.capture_effects(effects);
    }

    /// Locked, or being locked: nothing further happens.
    pub(super) fn capture_stop(&mut self) {
        self.capture.toolbar.hide();
        let effects = self.capture.machine.cancel_all();
        self.capture_effects(effects);
    }

    pub(super) fn captured(&mut self, path: Option<&str>) {
        let effects = self.capture.machine.captured(path, Instant::now());
        // A niri that answers its requests says there what came late; this
        // event may be about a picture that is still being read.
        if let (Some(path), true, false) = (path, effects.is_empty(), self.niri_features.result) {
            files::remove_late(runtime().as_deref(), Path::new(path));
        }
        self.capture_effects(effects);
    }

    pub(super) fn capture_asked(&mut self, message: CaptureMsg) {
        match message {
            CaptureMsg::Take(mode) => {
                let take = Options::load(self.paths.state.as_deref()).take(mode);
                self.capture.toolbar.hide();
                if !self.session_lock.is_locked() {
                    let (window, output) = (self.capture.window, self.capture.output.clone());
                    self.capture_start(take, window, output, None);
                }
            }
            CaptureMsg::Record(mode) => {
                let record = Options::load(self.paths.state.as_deref()).record(mode);
                self.capture.toolbar.hide();
                let output = self.capture.output.clone();
                self.record_start(record, output, None);
            }
            CaptureMsg::StopRecording => {
                self.capture.toolbar.hide();
                self.record_stop(Reason::User);
            }
            CaptureMsg::Options(options) => {
                if let Err(error) = options.save_to(self.paths.state.as_deref()) {
                    log::warn!("the capture options will not be remembered: {error}");
                }
            }
            CaptureMsg::Close => self.capture.toolbar.hide(),
            CaptureMsg::CancelCountdown => {
                let effects = self.capture.machine.cancel_countdown();
                self.capture_effects(effects);
            }
            CaptureMsg::Cleared(job) => self.capture_shoot(job),
            CaptureMsg::Refused(ticket, why) => {
                let effects = self.capture.machine.refused(ticket, why);
                self.capture_effects(effects);
            }
            CaptureMsg::Result(ticket, result) => self.capture_result(ticket, &result),
            CaptureMsg::PickerUp(ticket) => {
                if self.capture.machine.choosing(ticket) {
                    self.capture.sentinel.watch();
                }
            }
            CaptureMsg::PickerGone => {
                self.capture.machine.picker_gone(Instant::now());
                self.capture_effects(Vec::new());
            }
            CaptureMsg::Tick => {
                // The source is gone once it has run.
                self.capture.timer = None;
                let effects = self.capture.machine.tick(Instant::now());
                self.capture_effects(effects);
            }
            CaptureMsg::Read(job, target, picture) => self.capture_read(job, target, picture),
            CaptureMsg::Action(number, key) => self.capture_action(number, &key),
        }
    }

    /// A patched niri's answer.
    fn capture_result(&mut self, ticket: u64, result: &ShotResult) {
        log::debug!("screen capture {ticket}: niri answers {result:?}");
        if matches!(result, ShotResult::Failed { .. }) {
            for path in self.capture.machine.paths(ticket) {
                files::remove_partial(Path::new(&path));
            }
        }
        let effects = self.capture.machine.result(ticket, result);
        // Given up on already.
        if let (true, ShotResult::Saved { path }) = (effects.is_empty(), result) {
            files::remove_late(runtime().as_deref(), Path::new(path));
        }
        self.capture_effects(effects);
    }

    fn capture_effects(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                Effect::Countdown(seconds) => {
                    let monitor = monitor(self.capture.counting_on.as_deref());
                    self.capture.countdown.show(seconds, monitor.as_ref());
                }
                Effect::HideCountdown => self.capture.countdown.hide(),
                Effect::Shoot(job) => self.capture_clear(job),
                Effect::Done(job, target, outcome) => self.capture_done(job, target, outcome),
            }
        }
        if !self.capture.machine.picker_up() {
            self.capture.sentinel.hide();
        }
        if let Some(timer) = self.capture.timer.take() {
            timer.remove();
        }
        let now = Instant::now();
        if let Some(deadline) = self.capture.machine.deadline(now) {
            let input = self.input.clone();
            let wait = deadline.saturating_duration_since(now) + Duration::from_millis(1);
            self.capture.timer = Some(glib::timeout_add_local_once(wait, move || {
                // Fails only during shutdown.
                let _ = input.send(Msg::Capture(CaptureMsg::Tick));
            }));
        }
    }

    /// Puts away what must not be in the picture, and waits for it to be gone.
    fn capture_clear(&mut self, job: Job) {
        self.capture.toolbar.hide();
        self.capture.countdown.hide();
        // The last capture's popup: it would be in this picture.
        self.services.notifications.retire_own();
        if let Some(display) = gdk::Display::default() {
            // niri has handled all that was sent before this returns.
            display.sync();
        }
        let input = self.input.clone();
        glib::timeout_add_local_once(CLEAR, move || {
            let _ = input.send(Msg::Capture(CaptureMsg::Cleared(job)));
        });
    }

    fn capture_target(&self, job: &Job) -> Result<Target, String> {
        let users = self
            .paths
            .niri
            .as_deref()
            .and_then(halfling_niri::user_screenshot_path);
        let dirs = Dirs::from_env();
        let places = Places {
            capture: &self.config.capture,
            dirs: &dirs,
            users,
            runtime: runtime(),
            taken: self
                .capture
                .machine
                .targets()
                .map(|target| target.path.as_str())
                .collect(),
        };
        places.target(job.take.save, job.ticket, &chrono::Local::now())
    }

    fn capture_shoot(&mut self, mut job: Job) {
        if self.session_lock.is_locked() {
            self.capture_done(job, Target::default(), Outcome::Canceled);
            return;
        }
        // Again: popups leave a moment after they are told to.
        if let Some(display) = gdk::Display::default() {
            display.sync();
        }
        let (focused_output, front) = self.focused();
        let window = job.window.or(front);
        if job.take.mode == CaptureMode::Window && window.is_none() {
            let why = "there is no window to capture".to_owned();
            self.capture_done(job, Target::default(), Outcome::Failed(why));
            return;
        }
        // niri would say nothing.
        if job.take.mode == CaptureMode::Window
            && window.is_some_and(|id| !self.snapshot.windows.contains(&id))
        {
            let why = "the window has been closed".to_owned();
            self.capture_done(job, Target::default(), Outcome::Failed(why));
            return;
        }
        let target = match self.capture_target(&job) {
            Ok(target) => target,
            Err(why) => {
                self.capture_done(job, Target::default(), Outcome::Failed(why));
                return;
            }
        };
        let features = self.niri_features;
        let copy = !features.copy_option
            || job
                .take
                .copy
                .unwrap_or(self.config.capture.copy_to_clipboard);
        job.take.copy = Some(copy);
        let machine = &mut self.capture.machine;
        let standing = job.take.mode == CaptureMode::Region && machine.picker_standing();
        let effects = machine.shooting(job.clone(), target.clone(), Instant::now());
        if features.result {
            machine.answered(job.ticket);
        }
        // Before niri is asked: it sends its notification before its event.
        self.capture_effects(effects);
        self.capture_expect();
        // The picker is up and its request will be answered.
        if standing {
            return;
        }

        let (niri, input) = (self.niri.clone(), self.input.clone());
        let elsewhere = job.output.clone().filter(|output| {
            job.take.mode == CaptureMode::Screen && focused_output.as_ref() != Some(output)
        });
        let spawned = thread::Builder::new()
            .name("capture".into())
            .spawn(move || {
                let Take { mode, pointer, .. } = job.take;
                let shot = match (mode, window) {
                    (CaptureMode::Region, _) => Shot::Region,
                    (CaptureMode::Window, Some(id)) => Shot::Window(id),
                    // Ruled out above.
                    (CaptureMode::Window, None) => return,
                    (CaptureMode::Screen, _) => Shot::Screen,
                };
                let screenshot = Screenshot {
                    shot,
                    pointer,
                    path: Some(target.path),
                    copy,
                };
                let asked = elsewhere
                    .map_or(Ok(()), |output| niri.focus_output(&output))
                    .and_then(|()| niri.screenshot(&screenshot, features));
                let message = match asked {
                    Ok(Some(result)) => CaptureMsg::Result(job.ticket, result),
                    // niri answers once its picker is up, or will not be.
                    Ok(None) if mode == CaptureMode::Region => CaptureMsg::PickerUp(job.ticket),
                    Ok(None) => return,
                    Err(error) => CaptureMsg::Refused(job.ticket, format!("niri: {error}")),
                };
                let _ = input.send(Msg::Capture(message));
            });
        if let Err(error) = spawned {
            log::error!("cannot ask niri for a screenshot: {error}");
        }
    }

    /// Tells the notification service which of niri's notifications are about
    /// captures that will be reported here.
    fn capture_expect(&self) {
        // Nothing to hold back where niri is told not to notify.
        let notifies = !self.niri_features.notification_option;
        let targets = self.capture.machine.targets().filter(|_| notifies);
        let files = targets.filter_map(|target| {
            // niri names the file by its canonical path.
            let path = Path::new(&target.path);
            Some(path.parent()?.canonicalize().ok()?.join(path.file_name()?))
        });
        self.services.notifications.expect_niris(files.collect());
    }

    fn capture_done(&mut self, job: Job, target: Target, outcome: Outcome) {
        self.capture_expect();
        match outcome {
            Outcome::Canceled => {
                let reply = self.capture.replies.remove(&job.ticket);
                answer(reply, refusal("no picture was taken"));
            }
            Outcome::Failed(why) => self.capture_failed(job.ticket, why),
            Outcome::File => {
                let input = self.input.clone();
                glib::spawn_future_local(async move {
                    let (path, temporary) = (target.path.clone(), target.temporary);
                    let picture =
                        gio::spawn_blocking(move || files::read(Path::new(&path), temporary)).await;
                    let picture =
                        picture.unwrap_or_else(|_| Err("the picture could not be read".into()));
                    let message = CaptureMsg::Read(job, target, picture);
                    let _ = input.send(Msg::Capture(message));
                });
            }
            Outcome::NoFile => self.capture_unwritten(&job, &target),
        }
    }

    /// niri took the picture and wrote no file.
    fn capture_unwritten(&mut self, job: &Job, target: &Target) {
        let path = Path::new(&target.path);
        let partial = files::remove_partial(path);
        let writable = path
            .parent()
            .is_some_and(|dir| files::writable(dir).is_ok());
        // Ctrl+C in the picker copies without saving. A failed write reads the
        // same, unless the disk shows it.
        if job.take.mode != CaptureMode::Region || partial || !writable {
            let why = if job.take.copy == Some(false) {
                "the picture could not be saved"
            } else {
                "the picture could not be saved; it is on the clipboard"
            };
            self.capture_failed(job.ticket, why.into());
            return;
        }
        // There is no picture here to show. niri has said so itself, unless it
        // was told not to.
        if self.niri_features.notification_option {
            self.capture_post(
                Post {
                    icon: "camera-photo-symbolic",
                    summary: "Screenshot Copied".into(),
                    body: "Not saved to disk".into(),
                    ..Post::default()
                },
                None,
                Vec::new(),
            );
        }
        let reply = self.capture.replies.remove(&job.ticket);
        answer(reply, Response::Captured { path: None });
    }

    fn capture_read(&mut self, job: Job, target: Target, picture: Result<Picture, String>) {
        match picture {
            Ok(picture) => {
                let path = (!target.temporary).then_some(target.path);
                let copied = job.take.copy != Some(false);
                self.capture_notify(path.clone(), picture, copied);
                let reply = self.capture.replies.remove(&job.ticket);
                answer(reply, Response::Captured { path });
            }
            Err(why) => self.capture_failed(job.ticket, why),
        }
    }

    fn capture_failed(&mut self, ticket: u64, why: String) {
        log::warn!("screen capture: {why}");
        self.capture_post(
            Post {
                icon: "dialog-error-symbolic",
                summary: "Screenshot Failed".into(),
                body: why.clone(),
                ..Post::default()
            },
            None,
            Vec::new(),
        );
        let reply = self.capture.replies.remove(&ticket);
        answer(reply, refusal(why));
    }

    /// `path` is the file kept, `picture` what was read of it.
    fn capture_notify(&mut self, path: Option<String>, picture: Picture, copied: bool) {
        let name = path
            .as_deref()
            .and_then(|path| Path::new(path).file_name())
            .map(|name| name.to_string_lossy().into_owned());
        let mut actions = Vec::new();
        if path.is_some() {
            actions.extend([
                (DEFAULT, "Open"),
                ("open", "Open"),
                ("show", "Show in Files"),
            ]);
        }
        actions.push(("copy", "Copy"));
        if path.is_some() {
            actions.push(("delete", "Delete"));
        }
        self.capture_post(
            Post {
                icon: "camera-photo-symbolic",
                summary: match (&name, copied) {
                    (Some(_), _) => "Screenshot Saved",
                    (None, true) => "Screenshot Copied",
                    (None, false) => "Screenshot Taken",
                }
                .into(),
                body: name.unwrap_or_else(|| {
                    if copied {
                        "Not saved to disk".into()
                    } else {
                        "Not saved or copied".into()
                    }
                }),
                image: picture.thumbnail.map(|(width, height, rgba)| Image {
                    width,
                    height,
                    rgba: rgba.into(),
                }),
                actions,
                ..Post::default()
            },
            path,
            picture.png,
        );
    }

    fn capture_post(&mut self, mut post: Post, path: Option<String>, png: Vec<u8>) {
        post.app_name = "Screen Capture";
        self.capture.notified += 1;
        let number = self.capture.notified;
        self.capture.last = Some(Last {
            number,
            path,
            png: Rc::new(png),
        });
        let input = self.input.clone();
        self.services
            .notifications
            .post(Slot::Screenshot, post, move |key| {
                let message = CaptureMsg::Action(number, key.to_owned());
                let _ = input.send(Msg::Capture(message));
            });
    }

    fn capture_action(&mut self, number: u64, key: &str) {
        let Some(last) = self.capture.last.as_ref().filter(|l| l.number == number) else {
            return;
        };
        let (path, png) = (last.path.clone(), last.png.clone());
        let notifications = self.services.notifications.clone();
        match (key, path) {
            ("copy", _) => {
                if let Err(error) = self.services.clipboard.put_png(png.to_vec()) {
                    log::warn!("{error}");
                }
            }
            (DEFAULT | "open" | "show", Some(path)) if !Path::new(&path).exists() => {
                self.capture_post(
                    Post {
                        icon: "dialog-error-symbolic",
                        summary: "Screenshot Not Found".into(),
                        body: format!("{path} is not there any more"),
                        ..Post::default()
                    },
                    None,
                    Vec::new(),
                );
            }
            (DEFAULT | "open", Some(path)) => {
                let uri = gio::File::for_path(path).uri();
                session::open_link(&self.niri, &uri);
                notifications.dismiss_own(Slot::Screenshot);
            }
            ("show", Some(path)) => {
                self.show_in_files(Path::new(&path));
                notifications.dismiss_own(Slot::Screenshot);
            }
            ("delete", Some(path)) => match std::fs::remove_file(&path) {
                Ok(()) => notifications.dismiss_own(Slot::Screenshot),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    notifications.dismiss_own(Slot::Screenshot);
                }
                Err(error) => {
                    self.capture_post(
                        Post {
                            icon: "dialog-error-symbolic",
                            summary: "Screenshot Not Deleted".into(),
                            body: format!("{path}: {error}"),
                            ..Post::default()
                        },
                        None,
                        Vec::new(),
                    );
                }
            },
            _ => {}
        }
    }

    /// Asks the file manager to show the file; without one that answers, opens
    /// its directory.
    pub(super) fn show_in_files(&self, path: &Path) {
        self.ask_files("ShowItems", path, path.parent());
    }

    /// Opens a folder in the file manager. Not `xdg-open` at once: a terminal
    /// may have made itself the program for folders.
    pub(super) fn open_in_files(&self, folder: &Path) {
        self.ask_files("ShowFolders", folder, Some(folder));
    }

    fn ask_files(&self, method: &'static str, path: &Path, otherwise: Option<&Path>) {
        let uri = |path: &Path| gio::File::for_path(path).uri().to_string();
        let otherwise = otherwise.map(uri);
        let uri = uri(path);
        let niri = self.niri.clone();
        glib::spawn_future_local(async move {
            let asked = async {
                let bus = gio::bus_get_future(gio::BusType::Session).await?;
                bus.call_future(
                    Some("org.freedesktop.FileManager1"),
                    "/org/freedesktop/FileManager1",
                    "org.freedesktop.FileManager1",
                    method,
                    Some(&(vec![uri], "").to_variant()),
                    None,
                    gio::DBusCallFlags::NONE,
                    5000,
                )
                .await
            };
            if let Err(error) = asked.await {
                log::info!("no file manager to show {method}: {error}");
                if let Some(otherwise) = otherwise {
                    session::open_link(&niri, &otherwise);
                }
            }
        });
    }
}
