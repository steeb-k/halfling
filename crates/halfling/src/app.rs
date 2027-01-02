//! The shell's root component: it owns the config and the service handles and
//! keeps one bar per monitor.

mod capture;
mod clipboard;
mod displays;
mod launcher;
mod record;
mod rules;
pub mod system;
mod wallpaper;

pub use record::RecordMsg;
pub use rules::RulesMsg;
pub use wallpaper::WallpaperMsg;

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::{gdk, glib};
use halfling_config::edit;
use halfling_config::{
    Capture as CaptureConfig, ColorScheme, Config, Loaded, Module, Paths, niri::Niri as NiriConfig,
};
use halfling_ipc::clipboard::ClipboardAction;
use halfling_ipc::display::Display;
use halfling_ipc::wallpaper::WallpaperAction;
use halfling_ipc::{
    BarAction, BrightnessAction, IdleAction, Page, ProfileAction, QuickSettingsAction, Request,
    Response, SettingsPage, VolumeAction,
    notification::{DndAction, NotificationAction},
};
use halfling_niri::{Niri, Outcome, OutputState, Seen, Snapshot, Verdict};
use halfling_services::apps::{App, Environment, Usage};
use halfling_services::{Error, Services, Subscription, audio, notifications, step};
use relm4::{Component, ComponentController, ComponentParts, ComponentSender, Controller};
use relm4::{SimpleComponent, adw};

use crate::bar::{BarInit, BarWindow, Update, notifications::Indicator};
use crate::capture::CaptureMsg;
use crate::capture::record::machine::Reason;
use crate::clipboard::{Picker, PickerMsg};
use crate::clock_panel::MediaMsg;
use crate::display_change::Pending;
use crate::idle;
use crate::launcher::{Launcher, LauncherMsg};
use crate::notifications::{NotificationCenter, NotificationMsg, Popups};
use crate::osd::{self, Osd};
use crate::panels::{self, Panel};
use crate::quick_settings::{List, PanelMsg, QuickSettings, StatusClick};
use crate::rule_picker::{ListMsg, RulePicker};
use crate::server::Server;
use crate::session::{self, RealSystem, SessionAction};
use crate::session_lock::SessionLock;
use crate::style::Styles;
use crate::tray;
use halfling_config::watch;
use halfling_services::location;

/// The settings application's program.
const SETTINGS: &str = "halfling-settings";

pub const LOCKED: &str = "the session is locked";

/// How long after starting a volume key waits for PipeWire rather than fail.
const STARTUP_GRACE: Duration = Duration::from_secs(3);
const STARTUP_RETRY: Duration = Duration::from_millis(100);

/// Whether a request is to wait for the first news of the audio service.
/// (Brightness is read while the services are built, so it has no such gap.)
fn awaits_audio(request: &Request, audio: &audio::State, since_start: Duration) -> bool {
    since_start < STARTUP_GRACE
        && match request {
            Request::Volume { .. } => !audio.available,
            Request::MicMute => !audio.input_present,
            _ => false,
        }
}

#[derive(Debug)]
pub enum Msg {
    Niri(Snapshot),
    /// A service's state changed.
    Service(Update),
    /// The volume was scrolled by this many steps, up being positive.
    ScrollVolume(i32),
    /// The status button was pressed, then clicked.
    StatusPressed,
    StatusClicked,
    /// The notifications changed.
    NotificationsChanged,
    /// The light or dark style changed, and with it what niri's files say of
    /// windows that are not focused.
    StyleChanged,
    /// Something was asked for in a popup or in the list.
    Notification(NotificationMsg),
    /// What is playing changed.
    MediaChanged,
    Media(MediaMsg),
    WeatherChanged,
    /// The automatic location has news.
    LocationChanged,
    /// The weather in the panel was pressed.
    WeatherClicked,
    /// Its settings were asked for.
    WeatherSettings,
    /// The link to where it is from was.
    WeatherSource,
    /// The bar's clock, with its bell, was pressed, then clicked.
    NotificationsPressed,
    NotificationsClicked,
    /// Something was asked for in the quick settings panel.
    Panel(PanelMsg),
    /// Writing niri's files finished.
    Generated(Outcome),
    /// A config file, the stylesheet or `user.kdl` changed.
    FilesChanged,
    MonitorsChanged,
    /// A new monitor's connector name arrived.
    MonitorNamed,
    /// Something was asked for in the launcher.
    Launcher(LauncherMsg),
    /// Something was asked for in the clipboard picker.
    Picker(PickerMsg),
    /// Something happened around a screen capture.
    Capture(CaptureMsg),
    /// Something happened around a screen recording.
    Record(Box<RecordMsg>),
    /// Something happened around the wallpaper.
    Wallpaper(Box<WallpaperMsg>),
    /// What came of choosing a window for a rule.
    Rules(RulesMsg),
    /// Something was asked for in the list of windows.
    RuleList(ListMsg),
    /// What the niri there now offers beyond an unpatched one.
    NiriFeatures(halfling_niri::Features),
    /// Whether niri would hand on a key typed in the overview now.
    OverviewSearch(bool),
    /// How far a swipe for the focused application has come.
    Swipe(halfling_niri::gestures::SwipeEvent),
    /// niri has taken a screenshot.
    Captured(Option<String>),
    /// The clipboard history changed.
    ClipboardChanged,
    /// The bar's launcher button.
    LauncherClicked,
    /// The applications, as just read.
    Apps(Vec<App>),
    /// What came of a launch that took a while.
    /// Start the application with this desktop file.
    StartApp(String),
    Launched {
        id: String,
        name: String,
        result: Result<(), String>,
    },
    /// A request from the control socket, the connection it came over, and
    /// where to send the answer.
    Ipc(Request, u64, mpsc::Sender<Response>),
    /// A second has passed: look at the lock.
    LockCheck,
    /// The system bus is there.
    SystemBus(gio::DBusConnection),
    /// logind asks for the session to be locked.
    LogindLock,
    /// The machine is about to sleep, or has woken.
    Sleep(bool),
    /// The input has stopped or come back.
    Idle(idle::wayland::Notice),
    System(system::SystemMsg),
    /// A connection that asked for a display change closed.
    Disconnected(u64),
    /// What niri showed before display change `.0`.
    DisplaysRead(u64, Result<Vec<Display>, String>),
    /// What niri made of display change `.0`.
    DisplaysChecked(u64, Result<Verdict, String>),
    /// The countdown of display change `.0` should be over.
    DisplayCountdown(u64),
    Quit,
}

pub struct Shell {
    input: relm4::Sender<Msg>,
    paths: Paths,
    config: Config,
    niri: Niri,
    snapshot: Snapshot,
    niri_features: halfling_niri::Features,
    styles: Styles,
    bars: Vec<(gdk::Monitor, Controller<BarWindow>)>,
    /// Set by `bar show`/`hide`/`toggle`; the bar is shown otherwise.
    bar_override: Option<bool>,
    server: Option<Server>,
    /// The problems last logged, so each is logged once.
    reported: Vec<String>,
    /// The `[niri]` config and `user.kdl` contents that niri's files were last
    /// generated from, if that worked. Anything else is tried again at the next
    /// change.
    niri_applied: Option<NiriInput>,
    /// The last generation's result, so each problem is logged once.
    niri_outcome: Option<Outcome>,
    /// What is being generated on another thread.
    niri_running: Option<NiriInput>,
    /// To be generated after that, and whether regardless.
    niri_queued: Option<(Loaded, bool)>,
    /// Answers to `reload`, held until niri's files are written.
    niri_waiting: Vec<(mpsc::Sender<Response>, Response)>,
    /// The display change that waits to be kept or reverted.
    pending: Pending,
    /// What is still to be done and answered for a new one.
    applying: Option<displays::Applying>,
    services: Services,
    power: halfling_services::power::Power,
    system_state: system::State,
    system_subscriptions: Option<(Subscription, Subscription, Subscription)>,
    radio_subscriptions: Option<(Subscription, Subscription, Subscription)>,
    osd: Osd,
    swipe: crate::swipe::Marks,
    /// Whether the touchpad scrolls the natural way.
    natural_scroll: bool,
    panel: QuickSettings,
    status_click: StatusClick,
    popups: Popups,
    center: NotificationCenter,
    center_click: StatusClick,
    launcher: Launcher,
    /// The output the launcher waits on for typing in the overview.
    standby_output: Option<String>,
    /// What niri last said about typing in the overview.
    search_ready: bool,
    /// Whether it may, since the overview was opened.
    overview_arm: crate::launcher::arm::Arm,
    /// Whether the overview has just opened over an open launcher.
    launcher_cover: crate::launcher::arm::Cover,
    /// The launcher has been on screen once, so that waiting starts quickly.
    launcher_warmed: bool,
    picker: Picker,
    rule_picker: RulePicker,
    rule_pick: Option<rules::Pick>,
    /// How many there have been.
    rule_picks: u64,
    capture: capture::Capture,
    record: record::Recorder,
    wallpaper: wallpaper::State,
    /// `None` until first read.
    apps: Option<Rc<Vec<App>>>,
    usage: Rc<RefCell<Usage>>,
    environment: Environment,
    system: RealSystem,
    session_lock: SessionLock,
    dimmer: idle::dim::Dimmer,
    started: Instant,
    _subscriptions: [Subscription; 11],
}

/// What niri's files depend on.
type NiriInput = (
    NiriConfig,
    CaptureConfig,
    bool,
    Option<Vec<u8>>,
    halfling_config::Gestures,
);

impl SimpleComponent for Shell {
    type Init = ();
    type Input = Msg;
    type Output = ();
    type Root = gtk::Window;
    type Widgets = ();

    fn init_root() -> Self::Root {
        gtk::Window::new()
    }

    fn init(
        _init: Self::Init,
        _root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let input = sender.input_sender().clone();
        {
            let input = input.clone();
            adw::StyleManager::default().connect_dark_notify(move |_| {
                let _ = input.send(Msg::StyleChanged);
            });
        }

        // Before anything else, so that a second instance does not get far.
        let server = match Server::start(input.clone()) {
            Ok(server) => Some(server),
            Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {
                log::error!("{error}");
                std::process::exit(1);
            }
            Err(error) => {
                log::error!("no control socket, halflingctl will not work: {error}");
                None
            }
        };

        let paths = Paths::from_env();
        // Before the config is read: a display change that was still waiting
        // when the last shell stopped is taken back.
        let mut pending = Pending::new(paths.state.clone());
        match pending.recover() {
            Some(Ok(())) => log::info!("reverted the display change that was pending"),
            Some(Err(error)) => log::error!(
                "cannot revert a pending display change yet; trying again when the file changes: \
                 {error}"
            ),
            None => {}
        }
        let loaded = halfling_config::load(&paths);
        let reported = problems(&loaded);
        log_problems(&loaded, "");

        let services = Services::new(paths.state.as_deref());
        let sound = services.audio.clone();
        let subscriptions = subscribe(&services, &input);
        let niri = Niri::from_env();
        let initial = loaded.clone();
        let usage = Rc::new(RefCell::new(Usage::load(paths.state.as_deref())));
        let environment = Environment::from_env();
        let mut model = Shell {
            input: input.clone(),
            styles: Styles::new(paths.style.clone()),
            config: loaded.config,
            niri: niri.clone(),
            snapshot: Snapshot::default(),
            // Asked here too, for a capture that comes before the event stream
            // has said it.
            niri_features: niri.features().unwrap_or_default(),
            bars: Vec::new(),
            bar_override: None,
            server,
            reported,
            niri_applied: None,
            niri_outcome: None,
            niri_running: None,
            niri_queued: None,
            niri_waiting: Vec::new(),
            pending,
            applying: None,
            services,
            power: halfling_services::power::Power::new(),
            system_state: system::State::default(),
            system_subscriptions: None,
            radio_subscriptions: None,
            osd: Osd::default(),
            swipe: Default::default(),
            natural_scroll: true,
            panel: QuickSettings::new(&input, &sound),
            status_click: StatusClick::default(),
            popups: Popups::new(&input),
            center: NotificationCenter::new(&input),
            center_click: StatusClick::default(),
            launcher: Launcher::new(&input, usage.clone()),
            standby_output: None,
            search_ready: false,
            overview_arm: Default::default(),
            launcher_cover: Default::default(),
            launcher_warmed: false,
            picker: Picker::new(&input),
            rule_picker: RulePicker::new(&input),
            rule_pick: None,
            rule_picks: 0,
            capture: capture::Capture::new(&input),
            record: record::Recorder::new(&input),
            wallpaper: wallpaper::State::new(&input),
            apps: None,
            usage,
            environment,
            session_lock: SessionLock::new(&input),
            dimmer: idle::dim::Dimmer::default(),
            system: RealSystem {
                niri: niri.clone(),
                state: paths.state.clone(),
            },
            started: Instant::now(),
            _subscriptions: subscriptions,
            paths,
        };
        model.sync_niri(&initial, true);
        model.configure_idle();
        model.check_lock();
        model.apply_appearance();
        model.start_system();
        wallpaper::watch_style(&input);
        model.wallpaper.portal = wallpaper::watch_portal(&input);
        model.configure_swipes();
        model.sync_wallpaper();
        model.panel.configure(&model.config);
        model.configure_notifications();
        model.configure_launcher();
        model.configure_clipboard();
        launcher::watch_applications(model.environment.clone(), input.clone());
        model.refresh_panel();
        model.sync_tray();
        model.sync_panels();
        model.sync_bars();
        record::recover(&input, model.paths.state.clone());

        let niri_input = input.clone();
        niri.watch(move |seen| {
            niri_input
                .send(match seen {
                    Seen::Snapshot(snapshot) => Msg::Niri(snapshot),
                    Seen::Features(features) => Msg::NiriFeatures(features),
                    Seen::Captured(path) => Msg::Captured(path),
                })
                .is_ok()
        });
        let search_input = input.clone();
        niri.watch_overview_search(move |ready| {
            search_input.send(Msg::OverviewSearch(ready)).is_ok()
        });
        let swipe_input = input.clone();
        niri.watch_swipes(move |event| swipe_input.send(Msg::Swipe(event)).is_ok());

        let mut watched: Vec<_> = model.paths.files().collect();
        watched.extend(model.paths.style.clone());
        // Not generated: a fixed user.kdl must be included again, and a broken
        // one left out.
        watched.extend(model.user_kdl());
        let watch_input = input.clone();
        if let Err(error) =
            watch::spawn(watched, move || watch_input.send(Msg::FilesChanged).is_ok())
        {
            log::error!("live reload is off: {error}");
        }

        if let Some(display) = gdk::Display::default() {
            let monitors_input = input.clone();
            display.monitors().connect_items_changed(move |_, _, _, _| {
                // Fails only during shutdown.
                let _ = monitors_input.send(Msg::MonitorsChanged);
            });
        }

        // Stop cleanly, removing the socket.
        for signal in [libc::SIGINT, libc::SIGTERM] {
            let signal_input = input.clone();
            glib_unix::unix_signal_add_local(signal, move || {
                let _ = signal_input.send(Msg::Quit);
                glib::ControlFlow::Continue
            });
        }

        ComponentParts { model, widgets: () }
    }

    fn update(&mut self, message: Msg, _sender: ComponentSender<Self>) {
        match message {
            Msg::OverviewSearch(ready) => self.search_ready = ready,
            Msg::Swipe(event) => self.swiped(&event),
            Msg::Niri(snapshot) => {
                self.snapshot = snapshot;
                self.wallpaper.desktop.set_overview(self.snapshot.overview);
                self.update_bars();
            }
            Msg::Capture(message) => self.capture_asked(message),
            Msg::Record(message) => self.record_asked(*message),
            Msg::NiriFeatures(features) => {
                let swipes_changed = features.swipes != self.niri_features.swipes;
                self.niri_features = features;
                // A niri of another build reads the files now.
                if swipes_changed {
                    let _ = self.reload(true);
                }
            }
            Msg::Captured(path) => self.captured(path.as_deref()),
            Msg::Rules(message) => self.rules_answered(message),
            Msg::RuleList(message) => self.rule_list_asked(message),
            Msg::Service(update) => {
                // The daemon may have come only now.
                if matches!(update, Update::PowerProfile(_)) {
                    self.apply_power_mode();
                }
                self.panel.update(&update);
                for (_, bar) in &self.bars {
                    bar.emit(update.clone());
                }
            }
            Msg::ScrollVolume(steps) => self.scroll_volume(steps),
            Msg::StatusPressed => {
                self.status_click
                    .press(self.panel.visible(), Instant::now());
            }
            Msg::StatusClicked => {
                if self.status_click.click(self.panel.visible()) {
                    self.show_panel(false);
                } else {
                    self.panel.hide();
                }
                self.show_question();
            }
            Msg::StyleChanged => {
                // Reads the config again, which writes niri's files if the style
                // made them differ.
                let _ = self.reload(false);
                // The prompt's colors are the style's too.
                session::follow_prompt(
                    self.paths.state.as_deref(),
                    self.config.appearance.accent,
                    adw::StyleManager::default().is_dark(),
                );
            }
            Msg::NotificationsChanged => self.notifications_changed(),
            Msg::Notification(message) => self.notification_asked(message),
            Msg::MediaChanged => self.center.show_media(&self.services.media.state()),
            Msg::WeatherChanged => self.center.show_weather(&self.services.weather.state()),
            Msg::LocationChanged => self.place_weather(),
            Msg::WeatherClicked if self.services.weather.state().place.is_some() => {
                self.center.show_forecast();
            }
            Msg::WeatherSource => {
                self.center.hide();
                session::open_link(&self.niri, halfling_services::weather::SOURCE);
            }
            Msg::WeatherClicked | Msg::WeatherSettings => {
                self.center.hide();
                if let Response::Error { message } =
                    self.open_settings(Some(SettingsPage::Clock), &[])
                {
                    log::error!("{message}");
                }
            }
            Msg::Media(MediaMsg::Control(control)) => self.services.media.control(control),
            Msg::Media(MediaMsg::NextPlayer) => self.services.media.next_player(),
            Msg::NotificationsPressed => {
                self.center_click
                    .press(self.center.visible(), Instant::now());
            }
            Msg::NotificationsClicked => {
                if self.center_click.click(self.center.visible()) {
                    // On a narrow screen, whichever there is a reason for.
                    let unread = self.services.notifications.state().unread > 0;
                    self.show_center(unread);
                } else {
                    self.center.hide();
                }
            }
            Msg::Panel(message) => self.panel_asked(message),
            Msg::Launcher(message) => self.launcher_asked(message),
            Msg::LauncherClicked => self.show_launcher(),
            Msg::Picker(message) => self.picker_asked(message),
            Msg::ClipboardChanged => self.picker.update(&self.services.clipboard.state()),
            Msg::Apps(apps) => {
                self.set_apps(apps);
                self.configure_notifications();
            }
            Msg::StartApp(id) => self.start(id, None),
            Msg::Launched { id, name, result } => self.launched(&id, &name, result),
            Msg::Generated(outcome) => self.generated(outcome),
            Msg::FilesChanged => {
                self.retry_revert();
                let _ = self.reload(false);
            }
            Msg::Wallpaper(message) => self.wallpaper_asked(*message),
            Msg::MonitorsChanged => {
                self.sync_wallpaper();
                self.sync_bars();
                self.record_outputs_changed();
            }
            Msg::MonitorNamed => self.update_bars(),
            Msg::Ipc(request, connection, reply)
                if awaits_audio(
                    &request,
                    &self.services.audio.state(),
                    self.started.elapsed(),
                ) =>
            {
                let input = self.input.clone();
                glib::timeout_add_local_once(STARTUP_RETRY, move || {
                    // Fails only during shutdown.
                    let _ = input.send(Msg::Ipc(request, connection, reply));
                });
            }
            Msg::Ipc(Request::DisplayApply { changes }, connection, reply) => {
                self.apply_displays(Some(changes), connection, reply);
            }
            Msg::Ipc(Request::DisplayReset, connection, reply) => {
                self.apply_displays(None, connection, reply);
            }
            Msg::Ipc(Request::Capture { action }, _, reply) => {
                self.capture_requested(action, reply);
            }
            Msg::Ipc(Request::Rules { action }, _, reply) => {
                self.rules_requested(action, reply);
            }
            Msg::Ipc(Request::Wallpaper { action }, _, reply)
                if matches!(
                    action,
                    WallpaperAction::Set { .. } | WallpaperAction::Step { .. }
                ) =>
            {
                self.wallpaper_later(action, reply);
            }
            Msg::Ipc(request, _, reply) => {
                let reload = request == Request::Reload;
                let response = self.handle(request);
                if reload && self.niri_running.is_some() {
                    self.niri_waiting.push((reply, response));
                } else {
                    // The client may have given up.
                    let _ = reply.send(response);
                }
            }
            Msg::Disconnected(connection) => self.lease_lost(connection),
            Msg::DisplaysRead(id, displays) => self.displays_read(id, displays),
            Msg::DisplaysChecked(id, verdict) => self.displays_checked(id, verdict),
            Msg::DisplayCountdown(id) => self.countdown(id),
            Msg::LockCheck => self.check_lock(),
            Msg::SystemBus(bus) => {
                self.session_lock.connected(bus, &self.input);
                self.sync_inhibitor();
            }
            Msg::System(message) => self.system_asked(message),
            Msg::LogindLock => self.lock_for_logind(),
            Msg::Sleep(sleeping) => self.sleep(sleeping),
            Msg::Idle(notice) => {
                let todo = self.session_lock.notice(notice);
                self.idle_asked(todo);
            }
            Msg::Quit => {
                if !self.record_quit() {
                    return;
                }
                self.revert_before_quitting();
                self.server = None;
                relm4::main_application().quit();
            }
        }
        self.sync_panels();
        self.sync_standby();
    }
}

impl Shell {
    fn handle(&mut self, request: Request) -> Response {
        match request {
            Request::Ping => Response::Pong,
            Request::Version => Response::Version {
                version: env!("CARGO_PKG_VERSION").into(),
            },
            Request::Reload => match self.reload(true) {
                Ok(()) => Response::Ok,
                Err(message) => Response::Error { message },
            },
            Request::Bar { action } => {
                self.bar_override = Some(match action {
                    BarAction::Show => true,
                    BarAction::Hide => false,
                    BarAction::Toggle => !self.bar_visible(),
                });
                self.sync_bars();
                Response::Bar {
                    visible: self.bar_visible(),
                }
            }
            Request::Status => Response::Status(Box::new(self.services.status())),
            Request::Location => Response::Location(self.services.location.state().report()),
            Request::Volume { action } => {
                let before = self.services.audio.state();
                answer(self.volume(action).map(|()| {
                    let state = self.services.audio.state();
                    // At a limit: the lock screen would not hear of it.
                    if !audio::volume_changed(&before, &state) {
                        self.session_lock.show_volume();
                    }
                    self.popup(&osd::volume(&state, self.config.audio.max));
                    Response::Ok
                }))
            }
            Request::MicMute => {
                let muted = self.services.audio.state().input_muted;
                answer(
                    self.services
                        .audio
                        .set_input_muted(!muted)
                        .map(|()| Response::Ok),
                )
            }
            Request::Brightness { action } => answer(self.brightness(action).map(|()| {
                self.popup(&osd::brightness(&self.services.brightness.state()));
                Response::Ok
            })),
            Request::PowerProfile { action } => answer(self.power_profile(action)),
            Request::QuickSettings { .. }
            | Request::Notifications {
                action: NotificationAction::Toggle | NotificationAction::Show,
            }
            | Request::Launcher { .. }
            | Request::Clipboard {
                action: ClipboardAction::Toggle,
            }
            | Request::Settings { .. }
            | Request::Wallpaper {
                action: WallpaperAction::Browse,
            } if self.session_lock.is_locked() => Response::Error {
                message: LOCKED.into(),
            },
            Request::QuickSettings { action } => {
                match action {
                    QuickSettingsAction::Toggle if self.panel.visible() => self.panel.hide(),
                    QuickSettingsAction::Toggle => self.show_panel(false),
                    QuickSettingsAction::Show { page } => {
                        self.show_panel(page == Some(Page::Power));
                    }
                    QuickSettingsAction::Hide => self.panel.hide(),
                }
                self.show_question();
                Response::Ok
            }
            Request::Notifications { action } => self.notifications_request(action),
            Request::DoNotDisturb { action } => {
                let notifications = &self.services.notifications;
                let now = notifications.do_not_disturb();
                let on = match action {
                    DndAction::On => true,
                    DndAction::Off => false,
                    DndAction::Toggle => !now,
                    DndAction::Status => now,
                };
                if on != now {
                    notifications.set_do_not_disturb(on);
                }
                Response::DoNotDisturb { on }
            }
            Request::Launcher { action } => self.launcher_request(action),
            Request::Apps { query } => self.list_apps(query.as_deref()),
            Request::Clipboard { action } => self.clipboard_request(action),
            Request::Lock => {
                self.session(SessionAction::Lock);
                Response::Ok
            }
            Request::Idle { action } => {
                match action {
                    IdleAction::Inhibit => self.set_keep_awake(true),
                    IdleAction::Allow => self.set_keep_awake(false),
                    IdleAction::Status => {}
                }
                Response::Idle {
                    inhibited: self.session_lock.policy.keep_awake(),
                }
            }
            Request::PowerKey { key } => {
                self.power_key(key);
                Response::Ok
            }
            Request::Settings { page } => {
                self.panel.hide();
                self.center.hide();
                self.launcher.hide();
                self.picker.hide();
                self.capture.toolbar.hide();
                self.record_cancel();
                self.close_wallpapers();
                self.finish_pick(None);
                self.open_settings(page, &[])
            }
            Request::Wallpaper { action } => self.wallpaper_request(action),
            // Answered when the change is on screen, in `update`.
            Request::DisplayApply { .. } | Request::DisplayReset => Response::Error {
                message: "a display change cannot be answered here".into(),
            },
            Request::DisplayKeep => self.keep_displays(),
            Request::DisplayRevert => self.revert_displays(),
            Request::DisplayStatus => {
                let (pending, last) = self.pending.status(Instant::now());
                let revert_waiting = self.pending.waiting().map(str::to_owned);
                Response::DisplayStatus {
                    pending,
                    last,
                    revert_waiting,
                }
            }
            // Answered when the picture is there, in `update`.
            Request::Capture { .. } => Response::Error {
                message: "a capture cannot be answered here".into(),
            },
            // Answered when a window has been chosen, in `update`.
            Request::Rules { .. } => Response::Error {
                message: "a window cannot be chosen here".into(),
            },
            // The server sends `Msg::Quit` once the answer is written.
            Request::Quit => Response::Ok,
        }
    }

    /// Starts or raises the settings application, at `page` if given.
    fn open_settings(&mut self, page: Option<SettingsPage>, more: &[&str]) -> Response {
        self.leave_overview();
        // Installed beside the shell; else whatever `PATH` has.
        let program = std::env::current_exe()
            .ok()
            .and_then(|exe| Some(exe.parent()?.join(SETTINGS)))
            .filter(|path| path.is_file())
            .map_or_else(|| SETTINGS.into(), |path| path.display().to_string());
        let mut command = vec![program];
        command.extend(page.map(|page| page.name().to_owned()));
        command.extend(more.iter().map(|&word| word.to_owned()));
        // Started by niri: a child of halfling's would be stopped with it.
        if self.niri.spawn(command) {
            Response::Ok
        } else {
            Response::Unavailable {
                message: "there is no niri to start the settings application".into(),
            }
        }
    }

    fn session(&mut self, action: SessionAction) {
        if self.logout_blocked(action) {
            return;
        }
        self.perform_session(action);
    }

    fn perform_session(&mut self, action: SessionAction) {
        if action.needs_confirmation() {
            self.tell_programs_ending();
        }
        // Out of the way first; it may be what is on screen after unlocking.
        self.close_panels();
        // Before the lock is up: nothing of it, or behind it, is recorded.
        if action == SessionAction::Lock {
            self.record_stop(Reason::Locked);
        }
        session::perform(&self.system, action);
    }

    /// logind wants the session locked. `halfling-lockd` hears that too, and
    /// takes the two for one; asking it finds out whether it is there at all.
    fn lock_for_logind(&mut self) {
        if !self.session_lock.is_locked() {
            self.lock();
        }
    }

    fn close_panels(&mut self) {
        self.panel.hide();
        self.center.hide();
        self.launcher.hide();
        self.picker.hide();
        self.finish_pick(None);
        self.capture.toolbar.hide();
        self.close_wallpapers();
    }

    fn lock(&mut self) {
        self.session(SessionAction::Lock);
    }

    /// Takes note of who is locking the session, and starts a locker again for
    /// a session that lost its own.
    fn check_lock(&mut self) {
        let (start, changed) = self.session_lock.check();
        if start {
            log::warn!("the session is locked and the lock screen is gone; starting it again");
            halfling_lockinfo::locker::start(halfling_lockinfo::locker::BUILTIN);
        }
        if changed {
            if self.session_lock.locked {
                self.panel.hide();
                self.center.hide();
                self.launcher.hide();
                self.picker.hide();
                self.finish_pick(None);
                self.capture_stop();
                self.record_stop(Reason::Locked);
                self.close_wallpapers();
                let todo = self.session_lock.policy.locked();
                self.idle_asked(todo);
            }
            self.tell_programs_locked(self.session_lock.locked);
            self.sync_panels();
            self.notifications_changed();
            // No fading behind the lock screen.
            self.sync_wallpaper();
        }
        self.check_wallpaper();
    }

    fn configure_idle(&mut self) {
        let on_battery = self.system_state.on_battery;
        let todo = self.session_lock.configure(&self.config.idle, on_battery);
        self.idle_asked(todo);
    }

    /// Lowers the backlight, or gives it the level it had. Neither is the
    /// person's own choice of brightness, and neither shows the brightness.
    fn dim_backlight(&mut self, dim: bool) {
        let brightness = &self.services.brightness;
        let state = brightness.state();
        let level = state.available.then_some(state.level);
        let target = if dim {
            self.dimmer.dim(level, self.config.brightness.min)
        } else {
            self.dimmer.restore(level)
        };
        if let Some(target) = target
            && let Err(error) = brightness.set_level(target)
        {
            log::warn!("cannot set the backlight: {error}");
        }
    }

    fn set_keep_awake(&mut self, on: bool) {
        let todo = self.session_lock.set_keep_awake(on);
        self.idle_asked(todo);
        self.panel.show_keep_awake(on);
    }

    fn idle_asked(&mut self, todo: Vec<idle::Do>) {
        for task in todo {
            match task {
                idle::Do::Dim => self.dim_backlight(true),
                idle::Do::Undim => self.dim_backlight(false),
                idle::Do::Lock => self.lock(),
                idle::Do::DisplaysOff => self.niri.power_off_displays(),
                idle::Do::DisplaysOn => {
                    self.niri.power_on_displays();
                    self.session_lock.tell_locker_woke();
                }
                idle::Do::Suspend => self.session(SessionAction::Suspend),
            }
        }
    }

    /// The daemon holds sleep back until the lock is up; the shell asks for the
    /// lock, always, puts the backlight back, and starts its waits over after
    /// the wake.
    fn sleep(&mut self, sleeping: bool) {
        if !sleeping {
            let todo = self.session_lock.restart_waits();
            self.idle_asked(todo);
        } else {
            let todo = self.session_lock.sleeping();
            self.idle_asked(todo);
            self.lock_for_logind();
        }
    }

    /// Carries out what a control in the panel asked for.
    fn panel_asked(&mut self, message: PanelMsg) {
        if matches!(message, PanelMsg::Brightness(_)) {
            self.dim_backlight(false);
        }
        let slider = matches!(message, PanelMsg::Volume(_) | PanelMsg::Brightness(_));
        let services = &self.services;
        let result = match message {
            PanelMsg::Volume(volume) => {
                // As with the keys, turning it up is asking to hear it.
                let audio = &services.audio;
                if audio.state().muted && volume > 0.0 {
                    audio
                        .set_muted(false)
                        .and_then(|()| audio.set_volume(volume))
                } else {
                    audio.set_volume(volume)
                }
            }
            PanelMsg::Brightness(level) => {
                let percent = (level * 100.0).round() as u32;
                let level = step::brightness_set(percent, self.config.brightness.min);
                services.brightness.set_level(level)
            }
            PanelMsg::Muted(muted) => services.audio.set_muted(muted),
            PanelMsg::Wifi(enabled) => services.network.set_wifi_enabled(enabled),
            PanelMsg::Bluetooth(powered) => services.bluetooth.set_powered(powered),
            PanelMsg::Airplane(on) => {
                services.airplane.set(on);
                Ok(())
            }
            PanelMsg::Hotspot => {
                self.toggle_hotspot();
                // The switch has flipped itself, whatever came of it.
                self.show_radios();
                return;
            }
            PanelMsg::List(list) => {
                self.toggle_list(list);
                return;
            }
            PanelMsg::Pick(List::Networks, key) => {
                self.pick_network(&key);
                return;
            }
            PanelMsg::Pick(List::Devices, key) => {
                let bluetooth = &services.bluetooth;
                let devices = bluetooth.details().devices;
                if let Some(device) = devices.iter().find(|device| device.path == key) {
                    bluetooth.connect_device(&key, !device.connected);
                }
                return;
            }
            PanelMsg::Pick(List::PowerModes, key) => services.power_profile.set(&key),
            PanelMsg::DarkStyle => {
                if let Err(message) = self.toggle_dark_style() {
                    log::warn!("{message}");
                    self.panel.show_message(&message);
                }
                Ok(())
            }
            PanelMsg::DoNotDisturb(on) => {
                services.notifications.set_do_not_disturb(on);
                Ok(())
            }
            PanelMsg::KeepAwake(on) => {
                self.set_keep_awake(on);
                Ok(())
            }
            PanelMsg::Session(action) => {
                self.session(action);
                return;
            }
            PanelMsg::Settings(page) => {
                self.panel.hide();
                if let Response::Error { message } | Response::Unavailable { message } =
                    self.open_settings(page, &[])
                {
                    log::warn!("{message}");
                }
                return;
            }
            PanelMsg::FocusLost => {
                if self.panel.visible() {
                    self.status_click.focus_lost(Instant::now());
                    self.panel.hide();
                    self.system_state.asking_power = false;
                    self.show_question();
                }
                return;
            }
            PanelMsg::Close => {
                self.panel.hide();
                self.system_state.asking_power = false;
                self.show_question();
                return;
            }
            PanelMsg::Sync => Ok(()),
        };
        if let Err(error) = &result {
            log::warn!("{error}");
            self.panel.show_message(&error.to_string());
        }
        // A switch that was clicked has flipped itself, whatever came of it.
        // Sliders are left to the service's own updates, unless refused.
        if !slider || result.is_err() {
            self.refresh_panel();
        }
    }

    /// Opens quick settings; the list is in the same corner and gives way.
    fn show_panel(&mut self, power: bool) {
        if self.session_lock.is_locked() {
            return;
        }
        self.close_others(Panel::QuickSettings);
        self.panel.show(power);
    }

    /// Opens the panel behind the clock, where it is narrow with the list on top
    /// or the calendar.
    fn show_center(&mut self, list: bool) {
        if self.session_lock.is_locked() {
            return;
        }
        self.close_others(Panel::Notifications);
        let screen = focused_screen(&self.snapshot);
        self.services.weather.look();
        self.center.show(
            &self.services.notifications.state(),
            &self.services.media.state(),
            &self.services.weather.state(),
            screen,
            list,
        );
    }

    /// Only one panel is open at a time.
    fn close_others(&mut self, opening: Panel) {
        for panel in panels::others(opening) {
            match panel {
                Panel::QuickSettings => self.panel.hide(),
                Panel::Notifications => self.center.hide(),
                Panel::Launcher => self.launcher.hide(),
                Panel::Clipboard => self.picker.hide(),
                Panel::Wallpapers => self.close_wallpapers(),
                Panel::RulePicker => self.finish_pick(None),
                Panel::Capture => {
                    self.capture.toolbar.hide();
                    if self.record.selecting() {
                        self.record_cancel();
                    }
                }
            }
        }
    }

    fn open_panel(&self) -> Option<Panel> {
        [
            (self.panel.visible(), Panel::QuickSettings),
            (self.center.visible(), Panel::Notifications),
            (self.launcher.visible(), Panel::Launcher),
            (self.picker.visible(), Panel::Clipboard),
            (self.rule_picker.visible(), Panel::RulePicker),
            (self.wallpaper.browser.visible(), Panel::Wallpapers),
            (
                self.capture.toolbar.visible() || self.record.selecting(),
                Panel::Capture,
            ),
        ]
        .into_iter()
        .find_map(|(visible, panel)| visible.then_some(panel))
    }

    /// While a panel is open only critical popups show, clear of it; and what
    /// is in an open list counts as seen. While locked there are none at all.
    fn sync_panels(&mut self) {
        let open = self.open_panel();
        self.popups.set_position(panels::popup_position(
            self.config.notifications.position,
            open,
            &self.config.bar,
        ));
        let notifications = &self.services.notifications;
        notifications.set_list_open(self.center.lists());
        notifications.set_held(open.is_some() || self.session_lock.locked);
    }

    fn configure_launcher(&self) {
        let config = &self.config.launcher;
        self.launcher
            .configure(config.max_results as usize, config.show_actions);
    }

    fn configure_notifications(&mut self) {
        let config = &self.config.notifications;
        self.services
            .notifications
            .configure(notifications::Limits {
                timeout: Duration::from_millis(config.timeout_ms.into()),
                max_visible: config.max_visible as usize,
                history_max: config.history_max as usize,
            });
        // An application may go by its name instead of its desktop file's.
        let hidden = &config.hide_content_apps;
        let named = self.apps.iter().flat_map(|apps| apps.iter()).filter(|app| {
            let id = app.id.trim_end_matches(".desktop");
            hidden.iter().any(|name| name.eq_ignore_ascii_case(id))
        });
        let private = notifications::Private {
            all: config.hide_content,
            apps: hidden
                .iter()
                .cloned()
                .chain(named.map(|app| app.name.clone()))
                .collect(),
        };
        self.services.notifications.set_private(private);
        // GeoClue is asked for the location only while the user has turned the
        // automatic location on.
        self.services
            .location
            .set_wanted(location::wanted(&self.config.weather));
        self.place_weather();
        self.center
            .configure(&self.config.bar, self.config.weather.units);
    }

    /// Tells the weather where it is for: the computer's, if that is asked for
    /// and known, else the place chosen, if any.
    fn place_weather(&self) {
        let place = location::place(&self.config.weather, &self.services.location.state());
        self.services.weather.set_place(place);
    }

    fn notification_indicator(&self) -> Update {
        let state = self.services.notifications.state();
        Update::Notifications(Indicator {
            unread: state.unread,
            do_not_disturb: state.do_not_disturb,
            available: state.available,
        })
    }

    fn notifications_changed(&mut self) {
        let state = self.services.notifications.state();
        // Behind a lock screen there is nobody to show them to; they are in
        // the list.
        if self.session_lock.locked {
            self.popups.show(&[]);
        } else {
            self.popups.show(&state.popups);
        }
        self.center.update(&state);
        let update = self.notification_indicator();
        self.panel.update(&update);
        for (_, bar) in &self.bars {
            bar.emit(update.clone());
        }
    }

    fn notifications_request(&mut self, action: NotificationAction) -> Response {
        let notifications = &self.services.notifications;
        match action {
            // With the calendar over it, the list is still to come.
            NotificationAction::Toggle if self.center.lists() => self.center.hide(),
            NotificationAction::Toggle | NotificationAction::Show => self.show_center(true),
            NotificationAction::Hide => self.center.hide(),
            NotificationAction::List => {
                let state = notifications.state();
                return Response::Notifications {
                    available: state.available,
                    do_not_disturb: state.do_not_disturb,
                    notifications: state.entries(),
                };
            }
            NotificationAction::Clear => notifications.clear(),
            NotificationAction::Dismiss(id) => {
                if !notifications.dismiss(id) {
                    return Response::Error {
                        message: format!("there is no notification {id}"),
                    };
                }
            }
        }
        Response::Ok
    }

    /// Carries out what was asked for in a popup or in the list.
    fn notification_asked(&mut self, message: NotificationMsg) {
        let notifications = &self.services.notifications;
        match message {
            NotificationMsg::Activate(id) => {
                let shown = notifications.get(id);
                // First: a window it opens for this is then the one in front.
                notifications.activate(id, crate::token::activation_token().as_deref());
                self.center.hide();
                if let Some(shown) = shown {
                    self.go_to_sender(&shown);
                }
            }
            NotificationMsg::Invoke(id, key) => {
                notifications.invoke(id, &key, crate::token::activation_token().as_deref());
            }
            NotificationMsg::Dismiss(id) => {
                notifications.dismiss(id);
            }
            NotificationMsg::OpenLink(uri) => session::open_link(&self.niri, &uri),
            NotificationMsg::Hover(id, hovered) => notifications.hover(id, hovered),
            NotificationMsg::Clear => notifications.clear(),
            NotificationMsg::Fold(app) => self.center.fold(&app, &notifications.state()),
            // Whether the list is on screen is looked at after every message.
            NotificationMsg::Turned => {}
            NotificationMsg::DoNotDisturb(on) => notifications.set_do_not_disturb(on),
            NotificationMsg::Close => self.center.hide(),
            NotificationMsg::FocusLost => {
                if self.center.visible() {
                    self.center_click.focus_lost(Instant::now());
                    self.center.hide();
                }
            }
        }
    }

    /// Brings the application a notification came from to the front. Without a
    /// window it is started, unless it has been told of the click: then it
    /// knows what to open.
    fn go_to_sender(&self, shown: &notifications::Shown) {
        let n = &shown.notification;
        let entry = n.desktop_entry.as_deref().unwrap_or_default();
        let entry = entry.trim_end_matches(".desktop");
        // halfling's own has no window to go to.
        if entry == halfling_config::logo::ICON_NAME {
            return;
        }
        let app = self.apps.iter().flat_map(|apps| apps.iter()).find(|app| {
            let id = app.id.trim_end_matches(".desktop");
            if entry.is_empty() {
                app.name == n.app_name
            } else {
                id.eq_ignore_ascii_case(entry)
            }
        });
        let mut names = vec![entry.to_owned(), n.app_name.clone()];
        names.extend(app.map(|app| app.name.clone()));
        let told = shown.live && n.has_default();
        let start = app.map(|app| app.id.clone()).filter(|_| !told);
        let (niri, input) = (self.niri.clone(), self.input.clone());
        std::thread::spawn(move || match niri.focus_named(&names) {
            Ok(true) => {}
            Ok(false) => {
                if let Some(id) = start {
                    // Fails only during shutdown.
                    let _ = input.send(Msg::StartApp(id));
                }
            }
            Err(error) => log::warn!("cannot go to the application: {error}"),
        });
    }

    /// Writes the choice to the user's config and applies it at once. The
    /// error says why nothing changed.
    fn toggle_dark_style(&mut self) -> Result<(), String> {
        let showing_dark = adw::StyleManager::default().is_dark();
        let scheme = session::toggled_scheme(self.config.appearance.color_scheme, showing_dark);
        let value = if scheme == ColorScheme::Dark {
            "dark"
        } else {
            "light"
        };
        edit::set(&self.paths, "appearance.color_scheme", value)
            .map_err(|error| format!("Dark Style was not changed: {error}"))?;
        // The watcher would get there too, a moment later.
        self.reload(false)
            .map_err(|error| format!("The config was not read: {error}"))
    }

    /// The present state of every service.
    fn service_updates(&self) -> Vec<Update> {
        let services = &self.services;
        vec![
            Update::Audio(services.audio.state()),
            Update::Network(services.network.state()),
            Update::Bluetooth(services.bluetooth.state()),
            Update::Battery(services.battery.state()),
            Update::PowerProfile(services.power_profile.state()),
            Update::Brightness(services.brightness.state()),
            self.notification_indicator(),
        ]
    }

    fn refresh_panel(&mut self) {
        for update in self.service_updates() {
            self.panel.update(&update);
        }
        self.panel.show_dark_style();
        self.panel
            .show_keep_awake(self.session_lock.policy.keep_awake());
        self.show_radios();
    }

    /// Becomes the tray host if the bar is to have a tray.
    fn sync_tray(&self) {
        let bar = &self.config.bar;
        let mut modules = bar.start.iter().chain(&bar.center).chain(&bar.end);
        if modules.any(|module| *module == Module::Tray) {
            tray::start();
        }
    }

    fn volume(&self, action: VolumeAction) -> Result<(), Error> {
        let audio = &self.services.audio;
        let state = audio.state();
        let limits = &self.config.audio;
        let volume = match action {
            VolumeAction::Mute => return audio.set_muted(!state.muted),
            VolumeAction::Up => {
                // As in GNOME, turning it up is asking to hear it.
                if state.muted {
                    audio.set_muted(false)?;
                }
                step::volume_up(state.volume, limits.step, limits.max)
            }
            VolumeAction::Down => step::volume_down(state.volume, limits.step),
            VolumeAction::Set(percent) => step::volume_set(percent, limits.max),
        };
        audio.set_volume(volume)
    }

    /// Scrolling on the bar is its own feedback, so there is no popup.
    fn scroll_volume(&self, steps: i32) {
        let action = if steps > 0 {
            VolumeAction::Up
        } else {
            VolumeAction::Down
        };
        for _ in 0..steps.unsigned_abs().min(20) {
            if let Err(error) = self.volume(action) {
                log::debug!("cannot change the volume: {error}");
                break;
            }
        }
    }

    fn brightness(&mut self, action: BrightnessAction) -> Result<(), Error> {
        // A key pressed while dimmed goes on from the level the screen had.
        self.dim_backlight(false);
        let brightness = &self.services.brightness;
        let level = brightness.state().level;
        let limits = &self.config.brightness;
        brightness.set_level(match action {
            BrightnessAction::Up => step::brightness_up(level, limits.step, limits.min),
            BrightnessAction::Down => step::brightness_down(level, limits.step, limits.min),
            BrightnessAction::Set(percent) => step::brightness_set(percent, limits.min),
        })
    }

    fn power_profile(&self, action: ProfileAction) -> Result<Response, Error> {
        let profiles = &self.services.power_profile;
        let active = match action {
            ProfileAction::Get => profiles
                .state()
                .active
                .ok_or(Error::Unavailable("power-profiles-daemon is not available"))?,
            ProfileAction::Set(name) => {
                profiles.set(&name)?;
                name
            }
            ProfileAction::Cycle => profiles.cycle()?,
        };
        Ok(Response::PowerProfile { active })
    }

    fn swiped(&mut self, event: &halfling_niri::gestures::SwipeEvent) {
        if self.session_lock.is_locked() {
            return self.swipe.hide();
        }
        self.swipe.hear(
            event,
            &self.config.gestures,
            self.natural_scroll,
            self.config.appearance.accent.rgb(),
        );
    }

    fn popup(&mut self, content: &osd::Content) {
        if self.config.osd.enabled {
            let timeout = halfling_config::Osd::TIMEOUT;
            self.osd.show(content, timeout);
        }
    }

    fn user_kdl(&self) -> Option<PathBuf> {
        Some(self.paths.niri.as_ref()?.join(halfling_niri::USER))
    }

    /// Brings niri's files in line with the config, if `[niri]` or `user.kdl`
    /// is new or `force` asks for it regardless. Only files that differ are
    /// written, and niri notices those itself. `niri validate` is a program of
    /// its own, so this happens on another thread and [`Self::generated`] gets
    /// the result.
    fn sync_niri(&mut self, loaded: &Loaded, force: bool) {
        // Read before generating: a later edit then differs and is picked up.
        let user = self.user_kdl().and_then(|path| std::fs::read(path).ok());
        let dark = adw::StyleManager::default().is_dark();
        let current = (
            loaded.config.effective_niri_for(dark),
            loaded.config.capture.clone(),
            true,
            user,
            loaded.config.gestures.clone(),
        );
        if let Some(running) = &self.niri_running {
            let forced = force || self.niri_queued.as_ref().is_some_and(|(_, forced)| *forced);
            // Only the newest matters, and not at all if it is already on its
            // way.
            self.niri_queued = (forced || !loaded.errors.is_empty() || *running != current)
                .then(|| (loaded.clone(), forced));
            return;
        }
        if !force && loaded.errors.is_empty() && self.niri_applied.as_ref() == Some(&current) {
            return;
        }
        let (loaded, paths) = (loaded.clone(), self.paths.clone());
        let input = self.input.clone();
        let spawned = thread::Builder::new()
            .name("niri-config".into())
            .spawn(move || {
                let request = halfling_niri::Request {
                    system_light: !dark,
                    ..Default::default()
                };
                let report = halfling_niri::apply(&loaded, &paths, "halfling", request);
                // Fails only during shutdown.
                let _ = input.send(Msg::Generated(report.outcome));
            });
        match spawned {
            Ok(_) => self.niri_running = Some(current),
            Err(error) => log::error!("cannot write niri's config: {error}"),
        }
    }

    fn generated(&mut self, outcome: Outcome) {
        let current = self.niri_running.take();
        let repeated = match (&self.niri_outcome, &outcome) {
            // The same error, whatever was written along with it.
            (
                Some(Outcome::UserError { error: old, .. }),
                Outcome::UserError { error: new, .. },
            ) => old == new,
            (old, new) => old.as_ref() == Some(new),
        };
        match &outcome {
            Outcome::Installed { changed, validated } if !changed.is_empty() => {
                log::info!("niri config written: {}", changed.join(", "));
                if !validated {
                    log::warn!("niri is not on PATH, so its config was not checked");
                }
            }
            Outcome::Installed { .. } | Outcome::Disabled => {}
            _ if repeated => {}
            Outcome::UserError { error, .. } => log::error!(
                "user.kdl has an error, so niri's config leaves it out until it is fixed: {error}"
            ),
            Outcome::Failed { error, fallback } => {
                let kept = if *fallback {
                    "installed the built-in defaults instead"
                } else {
                    "niri's files are unchanged"
                };
                log::error!("cannot write niri's config, {kept}: {error}");
            }
            Outcome::Unmanaged => log::warn!(
                "niri's config.kdl is not halfling's; `halflingctl niri adopt` takes it over"
            ),
            Outcome::Kept { errors } => {
                log::error!("niri's files are unchanged while a config file is rejected: {errors}");
            }
            Outcome::RulesRejected {
                rejected,
                user_error,
                ..
            } => {
                for rule in rejected {
                    log::error!("window rule \"{}\" is left out: {}", rule.name, rule.error);
                }
                if let Some(error) = user_error {
                    log::error!("user.kdl has an error, so niri's config leaves it out: {error}");
                }
            }
        }
        self.niri_applied = match &outcome {
            Outcome::Installed { .. }
            | Outcome::UserError { .. }
            | Outcome::RulesRejected { .. }
            | Outcome::Disabled => current,
            _ => None,
        };
        self.niri_outcome = Some(outcome);

        if let Some((loaded, force)) = self.niri_queued.take() {
            self.sync_niri(&loaded, force);
        }
        if self.niri_running.is_none() {
            // What a reload was waiting to hear.
            let failure = match &self.niri_outcome {
                Some(Outcome::UserError { error, .. }) => {
                    Some(format!("user.kdl has an error: {error}"))
                }
                Some(Outcome::Failed { error, .. }) => {
                    Some(format!("cannot write niri's config: {error}"))
                }
                Some(Outcome::RulesRejected { rejected, .. }) => rejected
                    .first()
                    .map(|rule| format!("window rule \"{}\": {}", rule.name, rule.error)),
                _ => None,
            };
            for (reply, response) in self.niri_waiting.drain(..) {
                let response = match (&failure, response) {
                    (Some(message), Response::Ok) => Response::Error {
                        message: message.clone(),
                    },
                    (_, response) => response,
                };
                let _ = reply.send(response);
            }
            // Last, as it may start another generation.
            self.displays_generated();
        }
    }

    /// Re-reads the config and stylesheet. If a file is invalid the previous
    /// config stays and the reasons are returned. `force` also regenerates
    /// niri's files when `[niri]` has not changed.
    fn reload(&mut self, force: bool) -> Result<(), String> {
        self.styles.reload_user();

        let loaded = halfling_config::load(&self.paths);
        let problems = problems(&loaded);
        if problems != self.reported {
            let context = if loaded.errors.is_empty() {
                ""
            } else {
                "keeping the previous config: "
            };
            log_problems(&loaded, context);
            self.reported = problems;
        }
        // Before the early return: a rejected file is something to record.
        self.sync_niri(&loaded, force);
        if !loaded.errors.is_empty() {
            let errors: Vec<_> = loaded.errors.iter().map(ToString::to_string).collect();
            return Err(errors.join("\n"));
        }

        if loaded.config != self.config {
            let old = std::mem::replace(&mut self.config, loaded.config);
            log::info!("config reloaded");
            if !self.config.osd.enabled {
                self.osd.hide();
            }
            if old.appearance != self.config.appearance
                || old.niri.layout != self.config.niri.layout
            {
                self.apply_appearance();
            }
            // Placement and slider ranges. The panel stays open through this.
            self.panel.configure(&self.config);
            self.configure_notifications();
            self.configure_launcher();
            self.configure_clipboard();
            self.configure_idle();
            let on_battery = self.system_state.on_battery;
            if old.power.mode(on_battery) != self.config.power.mode(on_battery) {
                self.system_state.mode_pending = true;
                self.apply_power_mode();
            }
            self.sync_tray();
            self.sync_inhibitor();
            if old.wallpaper != self.config.wallpaper
                || old.appearance.accent != self.config.appearance.accent
            {
                self.sync_wallpaper();
            }
            if old.bar != self.config.bar {
                // Anchors, size and modules all change the surface; start over.
                self.remove_bars(|_| true);
                self.sync_bars();
            }
        }
        // user.kdl has a say in it too.
        self.configure_swipes();
        Ok(())
    }

    fn configure_swipes(&mut self) {
        self.natural_scroll =
            halfling_niri::gestures::natural_scroll(&self.config, self.paths.niri.as_deref());
        if !self.config.gestures.indicator {
            self.swipe.hide();
        }
    }

    fn apply_appearance(&mut self) {
        let appearance = &self.config.appearance;
        adw::StyleManager::default().set_color_scheme(match appearance.color_scheme {
            // `Default` follows the desktop's preference.
            ColorScheme::System => adw::ColorScheme::Default,
            ColorScheme::Light => adw::ColorScheme::ForceLight,
            ColorScheme::Dark => adw::ColorScheme::ForceDark,
        });
        self.styles.set_font(&appearance.font);
        self.styles.set_accent(appearance.accent);
        self.styles
            .set_outline(&self.config.effective_niri_for(true).layout);
        session::follow_color_scheme(&self.system, appearance.color_scheme);
        session::follow_accent(&self.system, appearance.accent);
        session::leave_accent_for_greeter(appearance.accent);
        session::follow_accent_in_icons(appearance.accent);
        session::follow_prompt(
            self.paths.state.as_deref(),
            appearance.accent,
            adw::StyleManager::default().is_dark(),
        );
        session::follow_fonts(&appearance.font, &self.config.terminal.font);
        session::follow_pointer(&session::Pointer {
            theme: &self.config.niri.cursor.theme,
            size: self.config.niri.cursor.size,
            animations: self.config.niri.animations.enabled,
        });
    }

    fn bar_visible(&self) -> bool {
        // The way to stop a recording is on it.
        self.record.indicator.is_some() || self.bar_override.unwrap_or(true)
    }

    fn remove_bars(&mut self, gone: impl Fn(&gdk::Monitor) -> bool) {
        self.bars.retain(|(monitor, bar)| {
            let remove = gone(monitor);
            if remove {
                bar.widget().destroy();
            }
            !remove
        });
    }

    /// Gives every bar the current state of its output.
    fn update_bars(&self) {
        for (monitor, bar) in &self.bars {
            bar.emit(Update::Niri(output_state(&self.snapshot, monitor)));
        }
    }

    /// Everything a new bar on this monitor starts from.
    fn current(&self, monitor: &gdk::Monitor) -> Vec<Update> {
        let mut current = self.service_updates();
        current.push(Update::Niri(output_state(&self.snapshot, monitor)));
        current.push(Update::Recording(self.record.indicator.clone()));
        current
    }

    /// Makes the bars match the monitors and whether bars are wanted.
    fn sync_bars(&mut self) {
        let monitors: Vec<gdk::Monitor> = match gdk::Display::default() {
            Some(display) if self.bar_visible() => display
                .monitors()
                .iter::<gdk::Monitor>()
                .filter_map(Result::ok)
                .collect(),
            _ => Vec::new(),
        };
        self.remove_bars(|monitor| !monitors.contains(monitor));
        for monitor in monitors {
            if self.bars.iter().any(|(known, _)| *known == monitor) {
                continue;
            }
            // GTK lists a new monitor before it knows its connector, and niri
            // may have nothing more to say once the name is there.
            if monitor.connector().is_none() {
                let input = self.input.clone();
                monitor.connect_connector_notify(move |_| {
                    let _ = input.send(Msg::MonitorNamed);
                });
            }
            let bar = BarWindow::builder()
                .launch(BarInit {
                    monitor: monitor.clone(),
                    config: self.config.bar.clone(),
                    niri: self.niri.clone(),
                    shell: self.input.clone(),
                    current: self.current(&monitor),
                })
                .detach();
            self.bars.push((monitor, bar));
        }
        // The generated wallpaper keeps its logo clear of the bar.
        self.sync_wallpaper();
    }
}

/// Sends the changes of the services to the shell.
fn subscribe(services: &Services, input: &relm4::Sender<Msg>) -> [Subscription; 11] {
    // A failed send happens only during shutdown.
    let send = |input: relm4::Sender<Msg>| {
        move |update| {
            let _ = input.send(Msg::Service(update));
        }
    };
    let [audio, network, bluetooth, battery, profile, backlight] =
        std::array::from_fn(|_| send(input.clone()));
    let notifications = input.clone();
    let clipboard = input.clone();
    let media = input.clone();
    let weather = input.clone();
    let location = input.clone();
    [
        services
            .audio
            .subscribe(move |state| audio(Update::Audio(state.clone()))),
        services
            .network
            .subscribe(move |state| network(Update::Network(state.clone()))),
        services
            .bluetooth
            .subscribe(move |state| bluetooth(Update::Bluetooth(state.clone()))),
        services
            .battery
            .subscribe(move |state| battery(Update::Battery(state.clone()))),
        services
            .power_profile
            .subscribe(move |state| profile(Update::PowerProfile(state.clone()))),
        services
            .brightness
            .subscribe(move |state| backlight(Update::Brightness(state.clone()))),
        // Read by the shell when told: the state cannot cross threads, and
        // messages have to be able to.
        services.notifications.subscribe(move |_| {
            let _ = notifications.send(Msg::NotificationsChanged);
        }),
        // As above; and contents stay out of messages, which may be logged.
        services.clipboard.subscribe(move |_| {
            let _ = clipboard.send(Msg::ClipboardChanged);
        }),
        services.media.subscribe(move |_| {
            let _ = media.send(Msg::MediaChanged);
        }),
        services.weather.subscribe(move |_| {
            let _ = weather.send(Msg::WeatherChanged);
        }),
        services.location.subscribe(move |_| {
            let _ = location.send(Msg::LocationChanged);
        }),
    ]
}

/// The response to a request on a service.
fn answer(result: Result<Response, Error>) -> Response {
    result.unwrap_or_else(|error| {
        let message = error.to_string();
        match error {
            Error::Unavailable(_) => Response::Unavailable { message },
            Error::Invalid(_) => Response::Error { message },
        }
    })
}

/// The size of the screen niri has focused, where a panel opens.
fn focused_screen(snapshot: &Snapshot) -> Option<(i32, i32)> {
    let monitors = gdk::Display::default()?.monitors();
    let monitors: Vec<gdk::Monitor> = monitors.iter().filter_map(Result::ok).collect();
    let focused = snapshot.focused().map(|(name, _)| name);
    let monitor = monitors
        .iter()
        .find(|monitor| monitor.connector().as_deref() == focused)
        .or(monitors.first())?;
    Some((monitor.geometry().width(), monitor.geometry().height()))
}

/// What niri says about the output shown on this monitor.
fn output_state(snapshot: &Snapshot, monitor: &gdk::Monitor) -> OutputState {
    monitor
        .connector()
        .and_then(|name| snapshot.outputs.get(name.as_str()).cloned())
        .unwrap_or_default()
}

/// Rejected files are errors and unknown keys warnings, at startup and after.
fn log_problems(loaded: &Loaded, context: &str) {
    for error in &loaded.errors {
        log::error!("{context}{error}");
    }
    for warning in &loaded.warnings {
        log::warn!("{warning}");
    }
}

fn problems(loaded: &Loaded) -> Vec<String> {
    let errors = loaded.errors.iter().map(ToString::to_string);
    let warnings = loaded.warnings.iter().map(ToString::to_string);
    errors.chain(warnings).collect()
}

#[cfg(test)]
mod tests {
    use halfling_ipc::VolumeAction;

    use super::*;

    #[test]
    fn early_volume_keys_wait_for_audio() {
        let none = audio::State::default();
        let ready = audio::State {
            available: true,
            input_present: true,
            ..Default::default()
        };
        let up = Request::Volume {
            action: VolumeAction::Up,
        };
        let early = Duration::from_millis(100);
        for request in [&up, &Request::MicMute] {
            assert!(awaits_audio(request, &none, early));
            assert!(!awaits_audio(request, &ready, early));
            assert!(!awaits_audio(request, &none, STARTUP_GRACE));
        }
        assert!(!awaits_audio(&Request::Status, &none, early));
    }

    #[test]
    fn the_shell_outwaits_niri_validate_on_reload() {
        let patience = halfling_ipc::server_patience(&Request::Reload);
        // One generation may be running when another is asked for.
        assert!(patience > 2 * halfling_niri::VALIDATE_PATIENCE);
    }
}
