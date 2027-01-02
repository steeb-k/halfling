//! The surface, its tabs and everything that is asked of them.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use futures_channel::mpsc::UnboundedReceiver;
use futures_util::StreamExt as _;
use gtk::prelude::*;
use gtk::{cairo, gdk, gio, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use halfling_config::terminal::NAMESPACE;
use halfling_config::{ColorScheme, Config, Paths, watch};
use halfling_ipc::Response;
use halfling_ipc::terminal::TerminalRequest;
use halfling_lockinfo::marker::{Files, niri_instance};
use halfling_lockinfo::supervise::Status;
use halfling_niri::Niri;
use vte::prelude::*;

use crate::anim::{Motion, Phase, Screen, Style};
use crate::child::{self, Account};
use crate::hold::Held;
use crate::logic::{self, Do, Shortcut};
use crate::server::Call;
use crate::slider::{Slider, View};
use crate::tab::Tab;
use crate::theme;

/// How long a new shell is waited for before the slide starts without its
/// prompt.
const PROMPT: Duration = Duration::from_millis(250);
/// How often the lock is looked for while shown, should the watch miss it.
const LOCK_LOOK: Duration = Duration::from_millis(500);
/// The longest the slide waits for the surface's first frame.
const FIRST_FRAME: Duration = Duration::from_millis(500);
/// How long the slide waits for the keyboard, which comes a frame or two after
/// the surface: the cursor is drawn hollow without it, and would fill in when
/// the slide ends.
const KEYBOARD: Duration = Duration::from_millis(60);

/// What the strip above the tabs is showing.
#[derive(Default)]
enum Strip {
    #[default]
    Nothing,
    Find,
    Rename,
    /// A question, and what "Cancel" has to undo.
    Ask(Option<Box<dyn FnOnce()>>),
}

/// The frames of one slide, for the log.
#[derive(Default)]
struct Frames {
    count: u32,
    first: i64,
    last: i64,
    longest: i64,
    freeze: Duration,
    /// From the surface being asked for to the start of the motion.
    waited: Duration,
}

pub struct App {
    weak: Weak<App>,
    main_loop: glib::MainLoop,
    paths: Paths,
    config: RefCell<Config>,
    account: RefCell<Account>,
    niri: Niri,
    lock: Option<Files>,
    window: gtk::Window,
    slider: Slider,
    tab_view: adw::TabView,
    /// Over the tabs, for saying that something was copied.
    toasts: adw::ToastOverlay,
    /// The toast that says so, while it shows.
    toast: RefCell<Option<adw::Toast>>,
    tab_bar: adw::TabBar,
    strip: gtk::Box,
    shown_strip: RefCell<Strip>,
    css: gtk::CssProvider,
    /// The compositor blurs behind what asks it to.
    can_blur: bool,
    tabs: RefCell<Vec<Rc<Tab>>>,
    motion: RefCell<Motion>,
    frames: RefCell<Frames>,
    ticking: Cell<bool>,
    /// Programs made to wait while the terminal moves.
    held: RefCell<Vec<Held>>,
    /// The picture was taken before a new shell had said anything.
    silent: Cell<bool>,
    /// Bumped when hidden: a frame callback of an earlier showing ends itself.
    showing: Cell<u64>,
    /// Opening waits for the surface, and for a new shell's first words.
    waiting: Cell<Option<Instant>>,
    /// When the surface was last asked to appear.
    presented: Cell<Instant>,
    /// The screen is being captured; the keyboard is elsewhere for that.
    hold: RefCell<logic::Hold>,
    /// Bumped by each open and close, so that old timers do nothing.
    turn: Cell<u64>,
    lock_timer: RefCell<Option<glib::SourceId>>,
    lock_watch: RefCell<Option<gio::FileMonitor>>,
    link: RefCell<Option<String>>,
    actions: gio::SimpleActionGroup,
    /// A bell has been told of since it was last open.
    notified: Cell<bool>,
}

impl App {
    pub fn start(main_loop: &glib::MainLoop, requests: UnboundedReceiver<Call>) -> Rc<Self> {
        let paths = Paths::from_env();
        let config = load(&paths);
        let window = gtk::Window::new();
        window.init_layer_shell();
        window.set_namespace(Some(NAMESPACE));
        // Above fullscreen windows too.
        window.set_layer(Layer::Overlay);
        // Taken when it appears, and given up to a window that is clicked or
        // switched to.
        window.set_keyboard_mode(KeyboardMode::OnDemand);
        window.add_css_class(NAMESPACE);
        window.set_title(Some("Dropdown Terminal"));

        let tab_view = adw::TabView::new();
        tab_view.set_vexpand(true);
        // Its keys are the programs'.
        tab_view.set_shortcuts(adw::TabViewShortcuts::empty());
        let tab_bar = adw::TabBar::new();
        tab_bar.set_view(Some(&tab_view));
        tab_bar.set_autohide(true);
        tab_bar.set_expand_tabs(true);
        let add = gtk::Button::from_icon_name("tab-new-symbolic");
        add.add_css_class("flat");
        add.set_action_name(Some("term.new-tab"));
        add.update_property(&[gtk::accessible::Property::Label("New tab")]);
        tab_bar.set_end_action_widget(Some(&add));

        let strip = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        strip.add_css_class("terminal-bar");
        strip.set_visible(false);

        // Only draws a toast over the tabs: their size and background stay,
        // and a toast takes no focus.
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&tab_view));

        let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
        body.add_css_class("terminal-body");
        body.append(&toasts);
        body.append(&strip);
        body.append(&tab_bar);
        let slider = Slider::new(&body);
        let can_blur = halfling_niri::blur::offered();
        if !can_blur {
            log::info!("the compositor offers no blur; the background is transparent only");
        }
        window.set_child(Some(&slider));

        let css = gtk::CssProvider::new();
        if let Some(display) = gdk::Display::default() {
            gtk::style_context_add_provider_for_display(
                &display,
                &css,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }

        let app = Rc::new_cyclic(|weak| Self {
            weak: weak.clone(),
            main_loop: main_loop.clone(),
            paths,
            config: RefCell::new(config),
            account: RefCell::new(account()),
            niri: Niri::from_env(),
            lock: Files::from_env(),
            window,
            slider,
            tab_view,
            toasts,
            toast: RefCell::default(),
            tab_bar,
            strip,
            shown_strip: RefCell::default(),
            css,
            can_blur,
            tabs: RefCell::default(),
            motion: RefCell::default(),
            frames: RefCell::default(),
            ticking: Cell::default(),
            held: RefCell::default(),
            silent: Cell::default(),
            showing: Cell::default(),
            waiting: Cell::default(),
            presented: Cell::new(Instant::now()),
            hold: RefCell::default(),
            turn: Cell::default(),
            lock_timer: RefCell::default(),
            lock_watch: RefCell::default(),
            link: RefCell::default(),
            actions: gio::SimpleActionGroup::new(),
            notified: Cell::default(),
        });
        app.restyle();
        app.connect_tabs();
        app.connect_actions();
        app.connect_keys();
        app.connect_window();
        app.watch_lock();
        app.watch_config();
        app.serve(requests);
        app
    }

    /// A closure holding the application weakly, for a signal.
    fn with<F: Fn(&Rc<App>) + 'static>(&self, then: F) -> impl Fn() + 'static {
        let weak = self.weak.clone();
        move || {
            if let Some(app) = weak.upgrade() {
                then(&app);
            }
        }
    }

    fn later(&self, after: Duration, then: impl FnOnce(&Rc<App>) + 'static) {
        let weak = self.weak.clone();
        glib::timeout_add_local_once(after, move || {
            if let Some(app) = weak.upgrade() {
                then(&app);
            }
        });
    }

    fn serve(&self, mut requests: UnboundedReceiver<Call>) {
        let weak = self.weak.clone();
        glib::spawn_future_local(async move {
            while let Some((request, reply)) = requests.next().await {
                let Some(app) = weak.upgrade() else { break };
                // Whoever asked may have gone.
                let _ = reply.send(app.request(request));
            }
        });
    }

    fn request(&self, request: TerminalRequest) -> Response {
        let enabled = self.config.borrow().terminal.enabled;
        let opening = self.motion.borrow().opening();
        let todo = logic::decide(
            request,
            enabled,
            self.locked(),
            opening,
            self.window.is_active(),
        );
        log::debug!("{request:?}: {todo:?}");
        match todo {
            Do::Nothing => {}
            Do::Open { new_tab } => self.open(new_tab),
            Do::Close => self.close(),
            Do::Refocus { new_tab } => self.refocus(new_tab),
            Do::Preview => self.preview(),
            Do::Hold => self.hold.borrow_mut().hold(Instant::now()),
            Do::Release => self.hold.borrow_mut().release(),
            // After the answer is on its way.
            Do::Quit => self.later(Duration::from_millis(100), |app| app.main_loop.quit()),
            Do::Refuse(why) => {
                return Response::Error {
                    message: why.into(),
                };
            }
            Do::Unavailable(why) => {
                return Response::Unavailable {
                    message: why.into(),
                };
            }
        }
        Response::Ok
    }

    fn locked(&self) -> bool {
        self.lock
            .as_ref()
            .is_some_and(|files| files.status(&niri_instance()) != Status::Unlocked)
    }

    fn style(&self) -> Style {
        let animations =
            gtk::Settings::default().is_none_or(|settings| settings.is_gtk_enable_animations());
        logic::style(&self.config.borrow().terminal, animations)
    }

    fn open(&self, new_tab: bool) {
        self.turn.set(self.turn.get() + 1);
        let fresh = self.tabs.borrow().is_empty();
        if new_tab || fresh {
            self.new_tab();
        }
        let style = self.style();
        self.hold(style);
        if !self.window.is_visible() {
            self.place();
            self.motion.borrow_mut().snap_hidden();
            self.slider.thaw();
            self.head(true, style);
            if style == Style::None {
                self.slider.set_view(View::Live);
            } else {
                self.slider.set_view(View::Nothing);
                let patience = if fresh { PROMPT } else { Duration::ZERO };
                self.waiting.set(Some(Instant::now() + patience));
            }
            self.presented.set(Instant::now());
            self.slider.await_draw();
            self.window.present();
            self.start_lock_timer();
        } else {
            // Turned round on the way out, or a tab added.
            self.head(true, style);
        }
        self.notified.set(false);
        if let Some(page) = self.tab_view.selected_page() {
            page.set_needs_attention(false);
        }
        self.retitle();
        self.focus_terminal();
        self.start_ticking();
    }

    fn head(&self, open: bool, style: Style) {
        self.motion.borrow_mut().head(open, style);
        self.frames.replace(Frames::default());
    }

    /// Programs that are printing wait until the motion is over.
    fn hold(&self, style: Style) {
        if style == Style::None || !self.held.borrow().is_empty() {
            return;
        }
        let held: Vec<_> = self
            .tabs
            .borrow()
            .iter()
            .filter_map(|tab| tab.hold())
            .collect();
        if held.is_empty() {
            return;
        }
        self.held.replace(held);
        // Not for long, whatever becomes of the motion.
        let turn = self.turn.get();
        self.later(Duration::from_secs(1), move |app| {
            if app.turn.get() == turn {
                app.held.take();
            }
        });
    }

    fn close(&self) {
        if !self.window.is_visible() || !self.motion.borrow().opening() {
            return;
        }
        let turn = self.turn.get() + 1;
        self.turn.set(turn);
        let style = self.style();
        // Nothing has been seen of it yet.
        let unseen = self.waiting.take().is_some() || self.motion.borrow().position() == 0.0;
        self.head(false, style);
        if unseen || style == Style::None {
            self.motion.borrow_mut().snap_hidden();
            self.hidden();
            return;
        }
        self.hold(style);
        self.freeze();
        self.show_position(style);
        self.start_ticking();
        // Frames stop coming when the display is off.
        self.later(Duration::from_secs(1), move |app| {
            if app.turn.get() == turn && app.window.is_visible() {
                app.motion.borrow_mut().snap_hidden();
                app.hidden();
            }
        });
    }

    /// Unmapped: nothing drawn, no input, no keyboard. The programs go on.
    fn hidden(&self) {
        self.held.take();
        self.waiting.set(None);
        self.showing.set(self.showing.get() + 1);
        self.ticking.set(false);
        self.window.set_visible(false);
        // An open question is answered with "Cancel".
        self.dismiss();
        self.slider.set_view(View::Nothing);
        self.slider.thaw();
        if let Some(timer) = self.lock_timer.take() {
            timer.remove();
        }
    }

    fn lock_now(&self) {
        if self.window.is_visible() {
            log::info!("the session is locking; hiding");
            self.turn.set(self.turn.get() + 1);
            self.motion.borrow_mut().snap_hidden();
            self.hidden();
        }
    }

    /// An on-demand surface is given the keyboard when it appears, so a shown
    /// one that lost it appears again.
    fn refocus(&self, new_tab: bool) {
        if new_tab {
            self.new_tab();
        }
        self.window.set_visible(false);
        self.window.present();
        self.focus_terminal();
        self.start_ticking();
    }

    fn preview(&self) {
        if self.motion.borrow().opening() {
            self.close();
            let turn = self.turn.get();
            self.later(Duration::from_millis(900), move |app| {
                if app.turn.get() == turn && !app.locked() {
                    app.open(false);
                }
            });
        } else {
            self.open(false);
            let turn = self.turn.get();
            self.later(Duration::from_millis(1500), move |app| {
                if app.turn.get() == turn {
                    app.close();
                }
            });
        }
    }

    /// Takes the picture, unless something has changed that is not yet laid
    /// out; then the terminal itself is moved for a frame.
    fn freeze(&self) {
        let said = self.current().is_none_or(|tab| tab.spoke.get());
        // A slow shell's prompt gets into the picture when it comes.
        let old = self.slider.is_frozen() && !(self.silent.get() && said);
        if !old && self.slider.drawn() {
            let started = Instant::now();
            if self.slider.freeze() {
                self.silent.set(!said);
                self.frames.borrow_mut().freeze = started.elapsed();
            }
        }
    }

    fn show_position(&self, style: Style) {
        let (position, phase) = {
            let motion = self.motion.borrow();
            (motion.position(), motion.phase())
        };
        let view = match (phase, style) {
            (Phase::Open, _) => View::Live,
            (_, Style::Fade) => View::Faded(position),
            _ => View::Slid(position),
        };
        self.slider.set_view(view);
        // Input only where something is to be seen.
        if let Some(surface) = self.window.surface() {
            let (width, height) = (self.slider.width(), self.slider.height());
            // All of it once at rest, whatever size it gets.
            let region = match view {
                View::Slid(position) => {
                    let seen = (f64::from(height) * position).ceil() as i32;
                    Some(cairo::Region::create_rectangle(&cairo::RectangleInt::new(
                        0, 0, width, seen,
                    )))
                }
                _ => None,
            };
            surface.set_input_region(region.as_ref());
        }
    }

    fn start_ticking(&self) {
        if self.ticking.replace(true) {
            return;
        }
        let weak = self.weak.clone();
        let showing = self.showing.get();
        self.slider.add_tick_callback(move |_, clock| {
            let Some(app) = weak.upgrade().filter(|app| app.showing.get() == showing) else {
                return glib::ControlFlow::Break;
            };
            let now = clock.frame_time();
            let frame = clock.refresh_info(now).0;
            let more = app.tick(now, if frame > 0 { frame } else { 16_667 });
            app.ticking.set(more);
            if more {
                glib::ControlFlow::Continue
            } else {
                glib::ControlFlow::Break
            }
        });
    }

    /// The frame at `now`; the next is due `frame` later, in microseconds.
    /// False once at rest.
    fn tick(&self, now: i64, frame: i64) -> bool {
        // Not laid out until a first frame, which shows nothing.
        if self.slider.width() <= 1 || self.slider.height() <= 1 {
            return self.window.is_visible();
        }
        if let Some(deadline) = self.waiting.get() {
            // The surface must be there before the motion starts, or its
            // first frames are never seen.
            if !self.slider.drawn() && self.presented.get().elapsed() < FIRST_FRAME {
                return true;
            }
            if !self.window.is_active() && self.presented.get().elapsed() < KEYBOARD {
                return true;
            }
            let ready = self
                .current()
                .is_none_or(|tab| tab.spoke.get() || tab.dead.get());
            if !ready && Instant::now() < deadline {
                return true;
            }
            self.waiting.set(None);
            self.frames.borrow_mut().waited = self.presented.get().elapsed();
        }
        let style = self.style();
        let phase = self.motion.borrow().phase();
        if matches!(phase, Phase::Opening | Phase::Closing) {
            self.freeze();
            let mut frames = self.frames.borrow_mut();
            if frames.count == 0 {
                frames.first = now;
            } else {
                frames.longest = frames.longest.max(now - frames.last);
            }
            frames.last = now;
            frames.count += 1;
        }
        let screen = Screen {
            frame: frame as f64 / 1e6,
            pixel: 1.0 / (f64::from(self.slider.height()) * self.slider.scale()),
        };
        let more = self.motion.borrow_mut().step(now, style, screen);
        self.show_position(style);
        if !more {
            self.held.take();
            self.log_frames();
            if self.motion.borrow().phase() == Phase::Hidden {
                self.hidden();
            }
        }
        more
    }

    fn log_frames(&self) {
        let frames = self.frames.take();
        if frames.count < 2 {
            return;
        }
        let way = if self.motion.borrow().opening() {
            "open"
        } else {
            "close"
        };
        log::info!(
            "slide {way}: {} frames in {:.1} ms, longest gap {:.1} ms, picture taken in {:.1} ms, begun after {:.1} ms",
            frames.count,
            (frames.last - frames.first) as f64 / 1000.0,
            frames.longest as f64 / 1000.0,
            frames.freeze.as_secs_f64() * 1000.0,
            frames.waited.as_secs_f64() * 1000.0,
        );
    }

    /// Picks the display and sizes the surface for it.
    fn place(&self) {
        let Some(display) = gdk::Display::default() else {
            return;
        };
        let monitors: Vec<gdk::Monitor> = display
            .monitors()
            .iter::<gdk::Monitor>()
            .filter_map(Result::ok)
            .collect();
        let config = self.config.borrow();
        let named = |name: &str| {
            monitors
                .iter()
                .find(|monitor| monitor.connector().is_some_and(|known| known == name))
        };
        let monitor = match self.niri.focused_output() {
            Ok(name) => name.as_deref().and_then(named),
            Err(error) => {
                log::debug!("no focused output from niri: {error}");
                None
            }
        };
        // Left to niri if it is not known which.
        self.window.set_monitor(monitor);
        let Some(monitor) = monitor.or_else(|| monitors.first()) else {
            return;
        };
        let size = monitor.geometry();
        let bar = logic::Bar {
            position: config.bar.position,
            size: config.bar.size as i32,
        };
        let geometry = logic::geometry((size.width(), size.height()), &config.terminal, bar);
        let stretched = geometry.width.is_none();
        for (edge, on) in [
            (Edge::Top, true),
            (Edge::Left, stretched),
            (Edge::Right, stretched),
            (Edge::Bottom, false),
        ] {
            self.window.set_anchor(edge, on);
        }
        // Below what reserves room, or over it.
        self.window
            .set_exclusive_zone(if config.terminal.over_bar { -1 } else { 0 });
        let width = geometry.width.unwrap_or(-1);
        self.window.set_size_request(width, geometry.height);
        self.window.set_default_size(width, geometry.height);
    }

    fn connect_window(&self) {
        let weak = self.weak.clone();
        let had = Cell::new(false);
        self.window.connect_is_active_notify(move |window| {
            let active = window.is_active();
            if had.replace(active) && !active {
                let Some(app) = weak.upgrade() else { return };
                if app.config.borrow().terminal.hide_on_focus_loss {
                    // Not for a passing loss, nor while the screen is captured
                    // and the capture panel has the keyboard.
                    app.later(Duration::from_millis(150), |app| {
                        let held = app.hold.borrow().holds(Instant::now());
                        let setting = app.config.borrow().terminal.hide_on_focus_loss;
                        if logic::hides_on_focus_loss(setting, app.window.is_active(), held) {
                            app.close();
                        }
                    });
                }
            }
        });
        // A display changed or gone while shown.
        let Some(display) = gdk::Display::default() else {
            return;
        };
        let monitors = display.monitors();
        let resized = Rc::new(self.with(|app| {
            if app.window.is_visible() {
                app.place();
                app.slider.thaw();
            }
        }));
        let follow = {
            let resized = resized.clone();
            move |list: &gio::ListModel| {
                for monitor in list.iter::<gdk::Monitor>().filter_map(Result::ok) {
                    let resized = resized.clone();
                    monitor.connect_geometry_notify(move |_| resized());
                }
            }
        };
        follow(&monitors);
        monitors.connect_items_changed(move |list, at, _, added| {
            for index in at..at + added {
                if let Some(monitor) = list.item(index).and_downcast::<gdk::Monitor>() {
                    let resized = resized.clone();
                    monitor.connect_geometry_notify(move |_| resized());
                }
            }
            resized();
        });
    }

    fn watch_lock(&self) {
        let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR")
            .map(|dir| std::path::PathBuf::from(dir).join("halfling"))
        else {
            return;
        };
        // The locker leaves its note here before it asks for the lock.
        match gio::File::for_path(dir)
            .monitor_directory(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE)
        {
            Ok(monitor) => {
                let weak = self.weak.clone();
                monitor.connect_changed(move |_, _, _, _| {
                    if let Some(app) = weak.upgrade()
                        && app.window.is_visible()
                        && app.locked()
                    {
                        app.lock_now();
                    }
                });
                self.lock_watch.replace(Some(monitor));
            }
            Err(error) => log::warn!("the lock is looked for twice a second only: {error}"),
        }
    }

    fn start_lock_timer(&self) {
        if self.lock_timer.borrow().is_some() {
            return;
        }
        let weak = self.weak.clone();
        let timer = glib::timeout_add_local(LOCK_LOOK, move || {
            let Some(app) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if app.locked() {
                // Forgotten here, as this source ends itself.
                app.lock_timer.replace(None);
                app.lock_now();
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });
        self.lock_timer.replace(Some(timer));
    }

    fn watch_config(&self) {
        let (send, mut changes) = futures_channel::mpsc::unbounded();
        let files = self.paths.files().collect();
        if let Err(error) = watch::spawn(files, move || send.unbounded_send(()).is_ok()) {
            log::warn!("changes to the config will not be seen: {error}");
        }
        let weak = self.weak.clone();
        glib::spawn_future_local(async move {
            while changes.next().await.is_some() {
                let Some(app) = weak.upgrade() else { break };
                app.reload();
            }
        });
        let style = adw::StyleManager::default();
        let weak = self.weak.clone();
        style.connect_dark_notify(move |_| {
            if let Some(app) = weak.upgrade() {
                app.restyle();
            }
        });
        // Opaque with high contrast.
        let weak = self.weak.clone();
        style.connect_high_contrast_notify(move |_| {
            if let Some(app) = weak.upgrade() {
                app.restyle();
            }
        });
    }

    fn reload(&self) {
        let config = load(&self.paths);
        if *self.config.borrow() == config {
            return;
        }
        let moved = {
            let old = self.config.borrow();
            old.terminal != config.terminal || old.bar != config.bar
        };
        self.config.replace(config);
        self.restyle();
        if !self.config.borrow().terminal.enabled {
            self.close();
        } else if moved && self.window.is_visible() {
            self.place();
            self.slider.thaw();
        }
    }

    /// Colors, font and the rest, on the surface and every tab.
    fn restyle(&self) {
        let config = self.config.borrow().clone();
        let style = adw::StyleManager::default();
        let scheme = match config.appearance.color_scheme {
            ColorScheme::System => adw::ColorScheme::Default,
            ColorScheme::Light => adw::ColorScheme::ForceLight,
            ColorScheme::Dark => adw::ColorScheme::ForceDark,
        };
        if style.color_scheme() != scheme {
            style.set_color_scheme(scheme);
        }
        // A middle click would paste without the question.
        if let Some(settings) = gtk::Settings::default() {
            if config.terminal.confirm_multiline_paste {
                settings.set_gtk_enable_primary_paste(false);
            } else {
                settings.reset_property("gtk-enable-primary-paste");
            }
        }
        let accent = config.appearance.accent;
        let opacity = config.terminal.effective_opacity(style.is_high_contrast());
        self.slider
            .set_blur(self.can_blur && config.terminal.wants_blur(style.is_high_contrast()));
        self.css.load_from_string(&format!(
            "window.{NAMESPACE} {{ font-family: \"{}\"; }}\n{}",
            config.appearance.font,
            theme::css(&config.terminal, accent, style.is_dark(), opacity)
        ));
        for tab in self.tabs.borrow().iter() {
            tab.configure(&config.terminal);
            tab.color(&config.terminal, accent, style.is_dark(), opacity);
        }
        self.slider.thaw();
    }

    fn current(&self) -> Option<Rc<Tab>> {
        self.tab_of(&self.tab_view.selected_page()?)
    }

    fn tab_of(&self, page: &adw::TabPage) -> Option<Rc<Tab>> {
        let child = page.child();
        self.tabs
            .borrow()
            .iter()
            .find(|tab| tab.widget.upcast_ref::<gtk::Widget>() == &child)
            .cloned()
    }

    fn page_of(&self, tab: &Tab) -> adw::TabPage {
        self.tab_view.page(&tab.widget)
    }

    fn focus_terminal(&self) {
        if let Some(tab) = self.current() {
            tab.terminal.grab_focus();
        }
    }

    fn retitle(&self) {
        let home = child::home(&self.account.borrow());
        for index in 0..self.tab_view.n_pages() {
            let page = self.tab_view.nth_page(index);
            if let Some(tab) = self.tab_of(&page) {
                page.set_title(&tab.title(&home));
            }
        }
    }

    fn new_tab(&self) {
        if self.tabs.borrow().len() >= logic::MOST_TABS {
            log::warn!("no more than {} tabs", logic::MOST_TABS);
            return;
        }
        self.dismiss();
        // The shell may have been changed since the last one.
        let account = account();
        let home = child::home(&account);
        // A new tab is zoomed as the others are.
        let scale = self.current().map_or(1.0, |tab| tab.terminal.font_scale());
        let directory = self.current().map_or_else(
            || home.clone(),
            |tab| logic::start_directory(tab.reported_directory(), tab.process_directory(), &home),
        );
        let config = self.config.borrow().clone();
        let tab = Tab::new(&config.terminal);
        tab.terminal.set_font_scale(scale);
        let style = adw::StyleManager::default();
        tab.color(
            &config.terminal,
            config.appearance.accent,
            style.is_dark(),
            config.terminal.effective_opacity(style.is_high_contrast()),
        );
        self.connect_terminal(&tab);
        self.tabs.borrow_mut().push(tab.clone());
        let page = self.tab_view.append(&tab.widget);
        page.set_title("Terminal");
        self.tab_view.set_selected_page(&page);
        tab.start(&config.terminal.command, &account, &directory);
        self.account.replace(account);
        self.slider.thaw();
    }

    fn connect_terminal(&self, tab: &Rc<Tab>) {
        let weak = self.weak.clone();
        tab.on_copied(move || {
            if let Some(app) = weak.upgrade() {
                app.copied();
            }
        });
        let (weak, of) = (self.weak.clone(), Rc::downgrade(tab));
        let on = move || Some((weak.upgrade()?, of.upgrade()?));

        let found = on.clone();
        tab.terminal.connect_child_exited(move |_, status| {
            if let Some((app, tab)) = found()
                && !tab.ended(status)
            {
                // A question about this tab is moot.
                if matches!(*app.shown_strip.borrow(), Strip::Ask(_)) {
                    app.dismiss();
                }
                app.tab_view.close_page(&app.page_of(&tab));
            }
        });
        let found = on.clone();
        tab.terminal.connect_window_title_changed(move |_| {
            if let Some((app, _)) = found() {
                app.retitle();
            }
        });
        let found = on.clone();
        tab.terminal
            .connect_current_directory_uri_changed(move |_| {
                if let Some((app, _)) = found() {
                    app.retitle();
                }
            });
        let found = on.clone();
        tab.terminal.connect_bell(move |_| {
            if let Some((app, tab)) = found() {
                app.bell(&tab);
            }
        });

        // Ahead of VTE's own handling: the menu is made for the place pressed.
        let secondary = gtk::GestureClick::new();
        secondary.set_button(gdk::BUTTON_SECONDARY);
        secondary.set_propagation_phase(gtk::PropagationPhase::Capture);
        let found = on.clone();
        secondary.connect_pressed(move |_, _, x, y| {
            if let Some((app, tab)) = found() {
                app.prepare_menu(&tab, x, y);
            }
        });
        tab.terminal.add_controller(secondary);
        let long = gtk::GestureLongPress::new();
        long.set_propagation_phase(gtk::PropagationPhase::Capture);
        let found = on.clone();
        long.connect_pressed(move |_, x, y| {
            if let Some((app, tab)) = found() {
                app.prepare_menu(&tab, x, y);
            }
        });
        tab.terminal.add_controller(long);
        self.prepare_menu(tab, -1.0, -1.0);

        let click = gtk::GestureClick::new();
        click.set_button(gdk::BUTTON_PRIMARY);
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let found = on.clone();
        click.connect_pressed(move |gesture, _, x, y| {
            if gesture
                .current_event_state()
                .contains(gdk::ModifierType::CONTROL_MASK)
                && let Some((app, tab)) = found()
                && let Some(link) = tab.link_at(x, y)
            {
                gesture.set_state(gtk::EventSequenceState::Claimed);
                app.open_link(&link);
            }
        });
        tab.terminal.add_controller(click);
    }

    fn prepare_menu(&self, tab: &Rc<Tab>, x: f64, y: f64) {
        let link = (x >= 0.0)
            .then(|| tab.link_at(x, y))
            .flatten()
            .filter(|link| logic::openable(link));
        let menu = gio::Menu::new();
        let clipboard = gio::Menu::new();
        clipboard.append(Some("Copy"), Some("term.copy"));
        clipboard.append(Some("Paste"), Some("term.paste"));
        menu.append_section(None, &clipboard);
        if let Some(link) = &link {
            let links = gio::Menu::new();
            links.append(Some("Open Link"), Some("term.open-link"));
            links.append(Some("Copy Link"), Some("term.copy-link"));
            // Its text need not say where it goes.
            let mut short: String = logic::clean(link);
            if let Some((at, _)) = short.char_indices().nth(40) {
                short.truncate(at);
                short.push('…');
            }
            menu.append_section(Some(&short), &links);
        }
        let tabs = gio::Menu::new();
        tabs.append(Some("Find"), Some("term.find"));
        tabs.append(Some("New Tab"), Some("term.new-tab"));
        tabs.append(Some("Close Tab"), Some("term.close-tab"));
        menu.append_section(None, &tabs);
        self.link.replace(link);
        self.enable("copy", tab.terminal.has_selection());
        // The menu names the link; the tooltip would lie over it.
        tab.terminal.set_tooltip_text(None);
        tab.terminal.set_context_menu_model(Some(&menu));
    }

    fn enable(&self, name: &str, on: bool) {
        if let Some(action) = self
            .actions
            .lookup_action(name)
            .and_downcast::<gio::SimpleAction>()
        {
            action.set_enabled(on);
        }
    }

    fn open_link(&self, link: &str) {
        if !logic::openable(link) {
            return;
        }
        // niri starts it: a child of this program would end with it.
        if !self.niri.spawn(vec!["xdg-open".into(), link.into()])
            && let Err(error) =
                gio::AppInfo::launch_default_for_uri(link, gio::AppLaunchContext::NONE)
        {
            log::warn!("cannot open a link: {error}");
        }
    }

    fn bell(&self, tab: &Tab) {
        let page = self.page_of(tab);
        let shown = self.window.is_visible() && self.motion.borrow().opening();
        if shown && self.tab_view.selected_page().as_ref() == Some(&page) {
            return;
        }
        page.set_needs_attention(true);
        if self.config.borrow().terminal.bell_notification && !shown && !self.notified.replace(true)
        {
            notify(&page.title());
        }
    }

    fn copy(&self) {
        if let Some(tab) = self.current() {
            tab.copy();
        }
    }

    /// Says briefly that something was copied. Copies in a row show one toast:
    /// the one still showing is shown again, which restarts its time, rather
    /// than one more sliding in over it.
    fn copied(&self) {
        let shown = self.toast.borrow().clone();
        let toast = shown.unwrap_or_else(|| {
            let toast = adw::Toast::new("Copied");
            toast.set_timeout(1);
            let weak = self.weak.clone();
            toast.connect_dismissed(move |_| {
                if let Some(app) = weak.upgrade() {
                    app.toast.take();
                }
            });
            self.toast.replace(Some(toast.clone()));
            toast
        });
        self.toasts.add_toast(toast);
    }

    fn paste(&self) {
        let Some(tab) = self.current() else { return };
        let weak = self.weak.clone();
        let of = Rc::downgrade(&tab);
        tab.terminal
            .clipboard()
            .read_text_async(gio::Cancellable::NONE, move |text| {
                if let (Some(app), Some(tab), Ok(Some(text))) = (weak.upgrade(), of.upgrade(), text)
                {
                    app.paste_into(&tab, text.into());
                }
            });
    }

    fn paste_into(&self, tab: &Rc<Tab>, text: String) {
        if text.is_empty() {
            return;
        }
        let confirm = self.config.borrow().terminal.confirm_multiline_paste;
        if !logic::ask_before_paste(&text, confirm, false) {
            tab.terminal.paste_text(&text);
            tab.terminal.grab_focus();
            return;
        }
        // At the end of a frame VTE has shown all it has read.
        let Some(clock) = self.slider.frame_clock() else {
            return;
        };
        let (weak, of, clip) = (self.weak.clone(), Rc::downgrade(tab), Cell::new(Some(text)));
        let handler = Rc::new(Cell::new(None));
        let own = handler.clone();
        handler.set(Some(clock.connect_after_paint(move |clock| {
            if let Some(handler) = own.take() {
                clock.disconnect(handler);
            }
            if let (Some(app), Some(tab), Some(text)) = (weak.upgrade(), of.upgrade(), clip.take())
            {
                app.paste_lines(&tab, text);
            }
        })));
        clock.request_phase(gdk::FrameClockPhase::PAINT);
    }

    /// Several lines: at once if the program takes them as one paste.
    fn paste_lines(&self, tab: &Rc<Tab>, text: String) {
        if tab.bracketed_paste() {
            tab.terminal.paste_text(&text);
            tab.terminal.grab_focus();
            return;
        }
        let lines = text.lines().count();
        let question = if lines == 1 {
            "Paste a line that runs at once?".to_owned()
        } else {
            format!("Paste {lines} lines? They may run as commands.")
        };
        let of = Rc::downgrade(tab);
        self.ask(&question, "Paste", None, move |app| {
            app.dismiss();
            if let Some(tab) = of.upgrade() {
                tab.terminal.paste_text(&text);
            }
        });
    }

    /// Empties the strip, answering an open question with "Cancel".
    fn dismiss(&self) {
        let shown = self.shown_strip.take();
        match shown {
            Strip::Nothing => return,
            Strip::Find => {
                if let Some(tab) = self.current() {
                    tab.terminal.search_set_regex(None, 0);
                    tab.terminal.unselect_all();
                }
            }
            Strip::Rename => {}
            Strip::Ask(cancel) => {
                if let Some(cancel) = cancel {
                    cancel();
                }
            }
        }
        while let Some(child) = self.strip.first_child() {
            self.strip.remove(&child);
        }
        self.strip.set_visible(false);
        self.slider.thaw();
        self.focus_terminal();
    }

    fn button(&self, icon: &str, label: &str, then: impl Fn(&Rc<App>) + 'static) -> gtk::Button {
        let button = gtk::Button::from_icon_name(icon);
        button.add_css_class("flat");
        button.update_property(&[gtk::accessible::Property::Label(label)]);
        button.set_tooltip_text(Some(label));
        let then = self.with(then);
        button.connect_clicked(move |_| then());
        button
    }

    fn ask(
        &self,
        question: &str,
        yes: &str,
        cancel: Option<Box<dyn FnOnce()>>,
        then: impl FnOnce(&Rc<App>) + 'static,
    ) {
        self.dismiss();
        let label = gtk::Label::new(Some(question));
        label.set_hexpand(true);
        label.set_xalign(0.0);
        label.set_wrap(true);
        let no = gtk::Button::with_label("Cancel");
        let dismiss = self.with(|app| app.dismiss());
        no.connect_clicked(move |_| dismiss());
        let button = gtk::Button::with_label(yes);
        button.add_css_class("destructive-action");
        let weak = self.weak.clone();
        let then = RefCell::new(Some(then));
        button.connect_clicked(move |_| {
            let Some(app) = weak.upgrade() else { return };
            // Answered: nothing to undo. What follows clears the strip, or
            // lets it leave with the dropdown.
            app.shown_strip.replace(Strip::Ask(None));
            if let Some(then) = then.take() {
                then(&app);
            }
        });
        self.strip.append(&label);
        self.strip.append(&no);
        self.strip.append(&button);
        self.strip.set_visible(true);
        self.shown_strip.replace(Strip::Ask(cancel));
        self.slider.thaw();
        // Enter does the harmless thing.
        no.grab_focus();
    }

    fn find(&self) {
        self.dismiss();
        let entry = gtk::SearchEntry::new();
        entry.set_hexpand(true);
        entry.set_placeholder_text(Some("Find"));
        entry.update_property(&[gtk::accessible::Property::Label("Find in this tab")]);
        let weak = self.weak.clone();
        entry.connect_search_changed(move |entry| {
            if let Some(tab) = weak.upgrade().and_then(|app| app.current()) {
                tab.search(&entry.text());
            }
        });
        let previous = self.with(|app| {
            if let Some(tab) = app.current() {
                tab.terminal.search_find_previous();
            }
        });
        entry.connect_activate(move |_| previous());
        self.strip.append(&entry);
        self.strip
            .append(&self.button("go-up-symbolic", "Previous match", |app| {
                if let Some(tab) = app.current() {
                    tab.terminal.search_find_previous();
                }
            }));
        self.strip
            .append(&self.button("go-down-symbolic", "Next match", |app| {
                if let Some(tab) = app.current() {
                    tab.terminal.search_find_next();
                }
            }));
        self.strip.append(
            &self.button("window-close-symbolic", "Close search", |app| {
                app.dismiss();
            }),
        );
        self.strip.set_visible(true);
        self.shown_strip.replace(Strip::Find);
        self.slider.thaw();
        entry.grab_focus();
    }

    fn rename(&self, page: &adw::TabPage) {
        self.dismiss();
        let Some(tab) = self.tab_of(page) else { return };
        let entry = gtk::Entry::new();
        entry.set_hexpand(true);
        entry.set_text(&page.title());
        entry.set_placeholder_text(Some("Name; empty follows the program"));
        entry.update_property(&[gtk::accessible::Property::Label("Tab name")]);
        let weak = self.weak.clone();
        let of = Rc::downgrade(&tab);
        entry.connect_activate(move |entry| {
            let (Some(app), Some(tab)) = (weak.upgrade(), of.upgrade()) else {
                return;
            };
            let name = logic::clean(&entry.text());
            tab.given_name
                .replace((!name.trim().is_empty()).then_some(name));
            app.retitle();
            app.dismiss();
        });
        let apply = gtk::Button::with_label("Rename");
        let activate = entry.clone();
        apply.connect_clicked(move |_| {
            activate.emit_activate();
        });
        self.strip.append(&entry);
        self.strip.append(&apply);
        self.strip
            .append(&self.button("window-close-symbolic", "Cancel", |app| {
                app.dismiss();
            }));
        self.strip.set_visible(true);
        self.shown_strip.replace(Strip::Rename);
        self.slider.thaw();
        entry.grab_focus();
    }

    fn connect_tabs(&self) {
        let weak = self.weak.clone();
        self.tab_view.connect_close_page(move |view, page| {
            let Some(app) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            // Another question, or a name for a tab, is dropped.
            if matches!(*app.shown_strip.borrow(), Strip::Ask(_) | Strip::Rename) {
                app.dismiss();
            }
            match app.tab_of(page) {
                Some(tab) if tab.busy() => {
                    view.set_selected_page(page);
                    let (keep, kept) = (view.clone(), page.clone());
                    let close = page.clone();
                    app.ask(
                        "A program is still running in this tab.",
                        "Close Tab",
                        Some(Box::new(move || keep.close_page_finish(&kept, false))),
                        move |app| app.finish_close(&close),
                    );
                }
                _ => app.finish_close(page),
            }
            glib::Propagation::Stop
        });
        let weak = self.weak.clone();
        self.tab_view.connect_page_detached(move |view, page, _| {
            let Some(app) = weak.upgrade() else { return };
            let child = page.child();
            app.tabs
                .borrow_mut()
                .retain(|tab| tab.widget.upcast_ref::<gtk::Widget>() != &child);
            if view.n_pages() == 0 {
                app.close();
            }
        });
        let weak = self.weak.clone();
        self.tab_view.connect_selected_page_notify(move |view| {
            let Some(app) = weak.upgrade() else { return };
            if let Some(page) = view.selected_page() {
                page.set_needs_attention(false);
            }
            // With the last tab gone, the picture of it is what slides away.
            if view.n_pages() > 0 {
                app.slider.thaw();
                app.retitle();
                app.focus_terminal();
            }
        });

        let menu = gio::Menu::new();
        menu.append(Some("Rename"), Some("term.rename"));
        menu.append(Some("Move Left"), Some("term.move-left"));
        menu.append(Some("Move Right"), Some("term.move-right"));
        menu.append(Some("Close Tab"), Some("term.close-tab"));
        self.tab_view.set_menu_model(Some(&menu));
        // The menu's actions are about the selected tab.
        self.tab_view.connect_setup_menu(|view, page| {
            if let Some(page) = page {
                view.set_selected_page(page);
            }
        });
        // A click on a tab, or its menu closing, leaves the keyboard with the
        // tab or with what scrolls the terminal, where typing is lost.
        let weak = self.weak.clone();
        self.window.connect_focus_widget_notify(move |_| {
            let weak = weak.clone();
            glib::idle_add_local_once(move || {
                if let Some(app) = weak.upgrade()
                    && let Some(widget) = GtkWindowExt::focus(&app.window)
                    && (widget.is_ancestor(&app.tab_bar) || widget.is::<gtk::ScrolledWindow>())
                    && widget.ancestor(gtk::Popover::static_type()).is_none()
                {
                    app.focus_terminal();
                }
            });
        });
    }

    fn finish_close(&self, page: &adw::TabPage) {
        // The picture that slides away has the last tab still in it.
        if self.tab_view.n_pages() == 1 && self.window.is_visible() {
            self.freeze();
        }
        self.tab_view.close_page_finish(page, true);
        // With the last tab, the strip goes down with the dropdown.
        if self.tab_view.n_pages() > 0 {
            self.dismiss();
            self.focus_terminal();
        }
    }

    fn connect_actions(&self) {
        let add = |name: &str, then: fn(&Rc<App>)| {
            let action = gio::SimpleAction::new(name, None);
            let then = self.with(then);
            action.connect_activate(move |_, _| then());
            self.actions.add_action(&action);
        };
        add("copy", |app| app.copy());
        add("paste", |app| app.paste());
        add("open-link", |app| {
            let link = app.link.borrow().clone();
            if let Some(link) = link {
                app.open_link(&link);
            }
        });
        add("copy-link", |app| {
            if let Some(link) = app.link.borrow().as_deref() {
                app.window.clipboard().set_text(link);
                app.copied();
            }
        });
        add("find", |app| app.find());
        add("new-tab", |app| {
            app.new_tab();
            app.focus_terminal();
        });
        add("close-tab", |app| {
            if let Some(page) = app.tab_view.selected_page() {
                app.tab_view.close_page(&page);
            }
        });
        add("rename", |app| {
            if let Some(page) = app.tab_view.selected_page() {
                app.rename(&page);
            }
        });
        add("move-left", |app| {
            if let Some(page) = app.tab_view.selected_page() {
                app.tab_view.reorder_backward(&page);
            }
        });
        add("move-right", |app| {
            if let Some(page) = app.tab_view.selected_page() {
                app.tab_view.reorder_forward(&page);
            }
        });
        // On the window only: nothing outside this program can reach these.
        self.window.insert_action_group("term", Some(&self.actions));
    }

    fn connect_keys(&self) {
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = self.weak.clone();
        keys.connect_key_pressed(move |controller, key, keycode, state| {
            let Some(app) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if key == gdk::Key::Escape && !matches!(*app.shown_strip.borrow(), Strip::Nothing) {
                app.dismiss();
                return glib::Propagation::Stop;
            }
            // A layout without Latin letters is read by where the key is.
            let key = match key.to_unicode() {
                Some(c) if !c.is_ascii() => controller
                    .widget()
                    .and_then(|widget| {
                        widget
                            .display()
                            .translate_key(keycode, gdk::ModifierType::empty(), 0)
                    })
                    .map_or(key, |found| found.0),
                _ => key,
            };
            let held = |mask| state.contains(mask);
            let shortcut = logic::shortcut(
                key,
                held(gdk::ModifierType::CONTROL_MASK),
                held(gdk::ModifierType::SHIFT_MASK),
                held(gdk::ModifierType::ALT_MASK),
                held(gdk::ModifierType::SUPER_MASK),
            );
            // In the strip's entry, copy and paste are the entry's.
            let in_terminal =
                GtkWindowExt::focus(&app.window).is_some_and(|widget| widget.is::<vte::Terminal>());
            match shortcut {
                Some(Shortcut::Copy | Shortcut::Paste) if !in_terminal => {
                    glib::Propagation::Proceed
                }
                Some(shortcut) => {
                    app.shortcut(shortcut);
                    glib::Propagation::Stop
                }
                None => glib::Propagation::Proceed,
            }
        });
        self.window.add_controller(keys);
    }

    fn shortcut(&self, shortcut: Shortcut) {
        let zoom = |change: fn(f64) -> f64| {
            if let Some(tab) = self.current() {
                let scale = change(tab.terminal.font_scale()).clamp(0.5, 3.0);
                // Every tab alike.
                for tab in self.tabs.borrow().iter() {
                    tab.terminal.set_font_scale(scale);
                }
            }
        };
        let step = |forward| {
            let view = &self.tab_view;
            if let Some(page) = view.selected_page() {
                let next = logic::neighbor(view.page_position(&page), view.n_pages(), forward);
                view.set_selected_page(&view.nth_page(next));
            }
        };
        match shortcut {
            Shortcut::Copy => self.copy(),
            Shortcut::Paste => self.paste(),
            Shortcut::NewTab => {
                self.new_tab();
                self.focus_terminal();
            }
            Shortcut::CloseTab => {
                if let Some(page) = self.tab_view.selected_page() {
                    self.tab_view.close_page(&page);
                }
            }
            Shortcut::NextTab => step(true),
            Shortcut::PreviousTab => step(false),
            Shortcut::Find => self.find(),
            Shortcut::ZoomIn => zoom(|scale| scale * 1.1),
            Shortcut::ZoomOut => zoom(|scale| scale / 1.1),
            Shortcut::ZoomReset => zoom(|_| 1.0),
        }
    }
}

fn account() -> Account {
    match halfling_lockinfo::user::current() {
        Some(user) => Account {
            name: user.name,
            home: user.home,
            shell: user.shell,
        },
        None => {
            log::error!("no passwd entry; using {}", child::FALLBACK);
            Account {
                name: String::new(),
                home: "/".into(),
                shell: child::FALLBACK.into(),
            }
        }
    }
}

fn load(paths: &Paths) -> Config {
    let loaded = halfling_config::load(paths);
    for error in &loaded.errors {
        log::warn!("{error}");
    }
    loaded.config
}

/// A bell that could not be seen. The tab's name is all that is said of it.
fn notify(tab: &str) {
    let body = glib::markup_escape_text(&logic::clean(tab));
    let parameters = (
        "halfling Terminal",
        0u32,
        "utilities-terminal-symbolic",
        "Terminal bell",
        body.as_str(),
        Vec::<String>::new(),
        std::collections::HashMap::<String, glib::Variant>::new(),
        -1i32,
    )
        .to_variant();
    gio::bus_get(gio::BusType::Session, gio::Cancellable::NONE, move |bus| {
        let Ok(bus) = bus else { return };
        bus.call(
            Some("org.freedesktop.Notifications"),
            "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications",
            "Notify",
            Some(&parameters),
            None,
            gio::DBusCallFlags::NONE,
            5000,
            gio::Cancellable::NONE,
            |result| {
                if let Err(error) = result {
                    log::debug!("no notification: {error}");
                }
            },
        );
    });
}
