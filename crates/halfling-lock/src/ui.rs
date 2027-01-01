//! What is drawn, one window per output. Every window has the clock and a
//! prompt; the prompt is shown on whichever one gets a key or a click, which is
//! the focused output.
//!
//! The entry is focused while the prompt is still invisible, so that the first
//! key typed at the clock is its first character.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use halfling_auth::secret::Secret;
use halfling_config::Accent;
use halfling_config::capture::Dirs;
use halfling_config::wallpaper::reserved;
use halfling_config::{Bar, Wallpaper};
use halfling_lockinfo::user::User;
use halfling_screen::backdrop::{self, Backdrop};
use halfling_screen::corner::{self, Corner};
use halfling_screen::generated;
use halfling_screen::picture::Canvas;
use halfling_screen::power::{Confirmable, PowerMenu};
use halfling_screen::{Clock, Confirmation, IndicatorRow, Stage, seal, speaks_up, take_secret};

use crate::machine::{Factor, View};

/// The prompt goes away again after this long without input.
const PROMPT_PATIENCE: Duration = Duration::from_secs(30);

const SUSPEND_QUESTION: &str = "Suspend the computer?";

/// The one power action of the lock screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Sleep;

impl Confirmable for Sleep {
    fn needs_confirmation(self) -> bool {
        true
    }
}

/// What a key means while the question about suspending is up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WhileAsking {
    /// Escape: not after all.
    Cancel,
    /// Somebody is typing a password: not after all, and it goes to the entry,
    /// so that the Enter at its end suspends nothing.
    Typing(char),
    /// Enter, Space and Tab are for the buttons.
    Button,
}

/// The character a key would put into the entry.
fn typed(key: gdk::Key, state: gdk::ModifierType) -> Option<char> {
    key.to_unicode().filter(|c| {
        !c.is_control()
            && *c != ' '
            && !state.intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK)
    })
}

fn while_asking(key: gdk::Key, state: gdk::ModifierType) -> WhileAsking {
    if key == gdk::Key::Escape {
        WhileAsking::Cancel
    } else {
        typed(key, state).map_or(WhileAsking::Button, WhileAsking::Typing)
    }
}

/// What the screen tells the rest.
pub enum Input {
    Activity,
    Submit(Secret),
    TooLong,
    Confirm,
    Suspend,
}

/// What the whole machine knows that is not about authentication.
#[derive(Debug, Clone, Default)]
pub struct Surroundings {
    pub caps_lock: bool,
    /// The keyboard layout, when there is more than one.
    pub layout: Option<String>,
    /// Percent and icon name, when there is a battery.
    pub battery: Option<(u32, String)>,
}

struct Screen {
    window: gtk::Window,
    clock: Clock,
    /// Open where the prompt shows.
    stage: Stage,
    entry: gtk::PasswordEntry,
    confirm: gtk::Button,
    status: gtk::Label,
    caps: gtk::Label,
    finger: IndicatorRow,
    face: IndicatorRow,
    layout: gtk::Label,
    battery: gtk::Box,
    battery_icon: gtk::Image,
    battery_label: gtk::Label,
    suspend: gtk::Button,
    question: gtk::Box,
    confirmation: Confirmation,
    volume: gtk::Box,
    volume_icon: gtk::Image,
    volume_level: gtk::ProgressBar,
    power: Cell<PowerMenu<Sleep>>,
}

impl Screen {
    fn asking(&self) -> bool {
        matches!(self.power.get(), PowerMenu::Confirming(..))
    }

    fn change_power<T>(&self, change: impl FnOnce(&mut PowerMenu<Sleep>) -> T) -> T {
        let mut state = self.power.get();
        let result = change(&mut state);
        self.power.set(state);
        self.question.set_visible(self.asking());
        result
    }

    /// The Suspend button: asks, and does nothing yet.
    fn ask_to_suspend(&self) {
        self.change_power(|menu| {
            *menu = PowerMenu::Open;
            menu.choose(Sleep, Instant::now())
        });
        self.confirmation.ask(SUSPEND_QUESTION, "Suspend");
        self.confirmation.confirm.grab_focus();
        self.window.announce(
            SUSPEND_QUESTION,
            gtk::AccessibleAnnouncementPriority::Medium,
        );
    }

    /// Focusing the entry selects what is in it, and the next key would replace
    /// a password half typed.
    fn back_to_entry(&self) {
        self.entry.grab_focus();
        self.entry.set_position(-1);
    }

    /// Takes the question away, if it is up, and goes back to the entry.
    fn stop_asking(&self) {
        if self.asking() {
            self.change_power(|menu| *menu = PowerMenu::Closed);
            self.back_to_entry();
        }
    }
}

pub struct Ui {
    user: User,
    /// `None` if the wallpaper is not wanted here.
    wallpapers: Option<Wallpapers>,
    send: Box<dyn Fn(Input)>,
    screens: RefCell<Vec<Rc<Screen>>>,
    view: RefCell<View>,
    around: RefCell<Surroundings>,
    last_input: Cell<Instant>,
    /// Puts the volume away again.
    volume_timer: RefCell<Option<glib::SourceId>>,
}

/// What goes behind an output's screen. Both are blurred and dimmed.
#[derive(Debug, PartialEq)]
enum Behind {
    /// halfling's own, drawn here, with the logo sharp over it.
    Generated(generated::Spec),
    /// The blurred copy of the picture the shell left.
    Copy(Canvas),
    Nothing,
}

fn behind(own: Option<generated::Spec>, copy: impl FnOnce() -> Option<Canvas>) -> Behind {
    match own {
        Some(spec) => Behind::Generated(spec),
        None => copy().map_or(Behind::Nothing, Behind::Copy),
    }
}

/// What the lock screen needs to know of the wallpaper.
pub struct Wallpapers {
    /// Where the shell leaves the pictures' blurred copies.
    pub copies: Option<PathBuf>,
    pub config: Wallpaper,
    pub accent: Accent,
    pub bar: Bar,
    pub dark: bool,
}

impl Wallpapers {
    /// Whether halfling's own is on any output, which the whole screen takes
    /// the dark style for.
    pub fn any_generated(&self) -> bool {
        let dirs = Dirs::from_env();
        std::iter::once(None)
            .chain(self.config.outputs.keys().map(|name| Some(name.as_str())))
            .any(|output| {
                self.config
                    .choice(output, self.dark, &dirs)
                    .generated
                    .is_some()
            })
    }

    /// How halfling's own is drawn on `monitor`, if that is what it shows.
    fn spec(&self, monitor: &gdk::Monitor) -> Option<generated::Spec> {
        let connector = monitor.connector();
        let choice = self
            .config
            .choice(connector.as_deref(), self.dark, &Dirs::from_env());
        let geometry = monitor.geometry();
        let size = (geometry.width(), geometry.height());
        let size = generated::physical(size, monitor.scale());
        let spec = generated::Spec::new(size, monitor.scale(), choice.generated?, self.accent);
        // The logo where the desktop has it, beside its bar. The bars go to
        // the edges: there is no shell bar here.
        let [_, _, right, bottom] = reserved(&self.bar, self.bar.enabled);
        Some(spec.reserving((right, bottom)).clear_of_the_prompt())
    }
}

/// Draws off the main loop and puts it up, again when the output's size or
/// scale changes. `awaited` is what was asked for last: an older drawing that
/// is done later is dropped.
fn draw_generated(
    wallpapers: &Wallpapers,
    monitor: &gdk::Monitor,
    backdrop: &Backdrop,
    awaited: &Rc<Cell<Option<generated::Spec>>>,
) {
    let Some(spec) = wallpapers.spec(monitor) else {
        return;
    };
    awaited.set(Some(spec));
    let awaited = awaited.clone();
    let root = backdrop.root.downgrade();
    let backdrop = backdrop.clone();
    glib::spawn_future_local(async move {
        let drawn = gio::spawn_blocking(move || generated::render_blurred(&spec)).await;
        match drawn.ok().flatten() {
            Some(canvas) if root.upgrade().is_some() && awaited.get() == Some(spec) => {
                backdrop.show_generated(&canvas.texture());
            }
            Some(_) => {}
            None => log::warn!("cannot draw the wallpaper"),
        }
    });
}

/// The picture AccountsService or the home directory has of the user.
fn picture(user: &User) -> Option<gdk::Texture> {
    halfling_screen::picture(&halfling_screen::user_pictures(&user.name, &user.home))
}

impl Ui {
    pub fn new(
        user: User,
        wallpapers: Option<Wallpapers>,
        send: impl Fn(Input) + 'static,
    ) -> Rc<Self> {
        Rc::new(Self {
            user,
            wallpapers,
            send: Box::new(send),
            screens: RefCell::default(),
            view: RefCell::default(),
            around: RefCell::default(),
            last_input: Cell::new(Instant::now()),
            volume_timer: RefCell::default(),
        })
    }

    /// The copy of the wallpaper for this output, or for all.
    fn wallpaper(&self, connector: Option<&str>) -> Option<Canvas> {
        let dir = self.wallpapers.as_ref()?.copies.as_ref()?;
        connector
            .and_then(backdrop::lock_file)
            .and_then(|name| backdrop::read(&dir.join(name), None))
            .or_else(|| backdrop::read(&dir.join(backdrop::LOCK_FILE), None))
    }

    /// A window for one output, not yet realized.
    pub fn window(self: &Rc<Self>, monitor: &gdk::Monitor) -> gtk::Window {
        let connector = monitor.connector();
        let window = gtk::Window::new();
        window.add_css_class("halfling-lock");
        window.set_title(Some("Screen locked"));

        let clock = Clock::new();

        let avatar = halfling_screen::avatar(&self.user.real_name, picture(&self.user).as_ref());
        let name = gtk::Label::new(Some(&self.user.real_name));
        name.add_css_class("title-3");
        name.set_halign(gtk::Align::Center);
        name.set_wrap(true);

        let entry = halfling_screen::password_entry();

        seal(&window, &entry);

        let confirm = gtk::Button::with_label("Confirm Face Unlock");
        confirm.add_css_class("pill");
        confirm.add_css_class("suggested-action");
        confirm.set_halign(gtk::Align::Center);
        confirm.set_visible(false);

        let status = halfling_screen::status_label();
        let caps = halfling_screen::caps_lock_warning();

        let finger = IndicatorRow::new("auth-fingerprint-symbolic");
        let face = IndicatorRow::new("camera-web-symbolic");

        let prompt = gtk::Box::new(gtk::Orientation::Vertical, 12);
        prompt.set_margin_top(24);
        prompt.set_halign(gtk::Align::Center);
        prompt.append(&avatar);
        prompt.append(&name);
        prompt.append(&entry);
        prompt.append(&caps);
        prompt.append(&status);
        prompt.append(&confirm);
        prompt.append(&finger.row);
        prompt.append(&face.row);

        let stage = Stage::new(&clock, &prompt);

        let layout = gtk::Label::new(None);
        layout.set_visible(false);
        let battery = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let battery_icon = gtk::Image::new();
        battery_icon.set_accessible_role(gtk::AccessibleRole::Presentation);
        let battery_label = gtk::Label::new(None);
        battery.append(&battery_icon);
        battery.append(&battery_label);
        battery.set_visible(false);
        let suspend = gtk::Button::from_icon_name("system-shutdown-symbolic");
        suspend.add_css_class("circular");
        suspend.set_tooltip_text(None);
        suspend.update_property(&[gtk::accessible::Property::Label("Suspend")]);

        // In the window itself: a session lock surface cannot have popups.
        let confirmation = Confirmation::new();
        confirmation.root.add_css_class("halfling-confirm");
        let question = gtk::Box::new(gtk::Orientation::Vertical, 0);
        question.add_css_class("background");
        question.add_css_class("card");
        question.append(&confirmation.root);
        question.set_halign(gtk::Align::End);
        question.set_valign(gtk::Align::Start);
        question.set_margin_end(24);
        // Under the corner's row, which asks.
        question.set_margin_top(corner::TOP + corner::TARGET + 8);
        question.set_visible(false);

        let corner = Corner::new(&layout, &[battery.upcast_ref(), suspend.upcast_ref()]);
        window.connect_realize({
            let (corner, question) = (corner.clone(), question.downgrade());
            move |window| {
                let (corner, question) = (corner.clone(), question.clone());
                if let Some(surface) = window.surface() {
                    surface.connect_layout(move |_, width, _| {
                        corner.fit(width);
                        if let Some(question) = question.upgrade() {
                            question.set_margin_end(corner::side(corner::is_narrow(width)));
                        }
                    });
                }
            }
        });

        // A lock surface larger than its display is a protocol error: the lock
        // screen would end, each time, and leave the session locked for good.
        let page = gtk::ScrolledWindow::new();
        page.set_child(Some(&stage));
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&page));
        overlay.add_overlay(&corner.row);
        overlay.add_overlay(&corner.other);
        overlay.add_overlay(&question);

        // Over the foot of the screen, and never in the way of a click.
        let volume_icon = gtk::Image::new();
        volume_icon.set_pixel_size(24);
        volume_icon.set_accessible_role(gtk::AccessibleRole::Presentation);
        let volume_level = gtk::ProgressBar::new();
        volume_level.set_valign(gtk::Align::Center);
        volume_level.set_hexpand(true);
        let volume = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        volume.add_css_class("halfling-lock-volume");
        volume.set_width_request(220);
        volume.set_halign(gtk::Align::Center);
        volume.set_valign(gtk::Align::End);
        volume.set_margin_bottom(64);
        volume.set_can_target(false);
        volume.set_visible(false);
        volume.append(&volume_icon);
        volume.append(&volume_level);
        overlay.add_overlay(&volume);
        // The copy is small, and read without a decoder: the lock does not
        // wait for it.
        let own = self
            .wallpapers
            .as_ref()
            .and_then(|wallpapers| wallpapers.spec(monitor));
        match behind(own, || self.wallpaper(connector.as_deref())) {
            Behind::Generated(_) => {
                let backdrop = Backdrop::new();
                window.add_css_class("halfling-generated");
                window.set_child(Some(&backdrop.behind(&overlay)));
                let awaited = Rc::default();
                if let Some(wallpapers) = &self.wallpapers {
                    draw_generated(wallpapers, monitor, &backdrop, &awaited);
                }
                for property in ["geometry", "scale"] {
                    let (ui, backdrop) = (Rc::downgrade(self), backdrop.clone());
                    let (window, awaited) = (window.downgrade(), Rc::clone(&awaited));
                    monitor.connect_notify_local(Some(property), move |monitor, _| {
                        if window.upgrade().is_some()
                            && let Some(ui) = ui.upgrade()
                            && let Some(wallpapers) = &ui.wallpapers
                        {
                            draw_generated(wallpapers, monitor, &backdrop, &awaited);
                        }
                    });
                }
            }
            Behind::Copy(canvas) => {
                let backdrop = Backdrop::new();
                backdrop.show(Some(&canvas));
                window.set_child(Some(&backdrop.behind(&overlay)));
            }
            Behind::Nothing => window.set_child(Some(&overlay)),
        }

        let screen = Rc::new(Screen {
            window: window.clone(),
            clock,
            stage,
            entry,
            confirm,
            status,
            caps,
            finger,
            face,
            layout,
            battery,
            battery_icon,
            battery_label,
            suspend,
            question,
            confirmation,
            volume,
            volume_icon,
            volume_level,
            power: Cell::default(),
        });
        self.connect(&screen);
        self.screens.borrow_mut().push(screen.clone());
        self.draw(&screen);
        window
    }

    fn connect(self: &Rc<Self>, screen: &Rc<Screen>) {
        let ui = Rc::downgrade(self);
        screen.window.connect_destroy(move |window| {
            if let Some(ui) = ui.upgrade() {
                ui.screens
                    .borrow_mut()
                    .retain(|screen| &screen.window != window);
            }
        });
        screen.window.connect_map({
            let entry = screen.entry.downgrade();
            move |_| {
                if let Some(entry) = entry.upgrade() {
                    entry.grab_focus();
                }
            }
        });

        let ui = Rc::downgrade(self);
        screen.entry.connect_activate(move |entry| {
            let Some(ui) = ui.upgrade() else { return };
            ui.stop_asking();
            if ui.view.borrow().password.checking {
                return;
            }
            let Some(secret) = take_secret(entry) else {
                (ui.send)(Input::TooLong);
                return;
            };
            if secret.bytes().is_empty() {
                (ui.send)(Input::Confirm);
            } else {
                (ui.send)(Input::Submit(secret));
            }
        });
        let ui = Rc::downgrade(self);
        screen.confirm.connect_clicked(move |_| {
            if let Some(ui) = ui.upgrade() {
                (ui.send)(Input::Confirm);
            }
        });
        let weak = Rc::downgrade(screen);
        screen.suspend.connect_clicked(move |_| {
            if let Some(screen) = weak.upgrade() {
                screen.ask_to_suspend();
            }
        });
        let weak = Rc::downgrade(screen);
        screen.confirmation.cancel.connect_clicked(move |_| {
            if let Some(screen) = weak.upgrade() {
                screen.stop_asking();
            }
        });
        let ui = Rc::downgrade(self);
        let weak = Rc::downgrade(screen);
        screen.confirmation.confirm.connect_clicked(move |_| {
            let (Some(ui), Some(screen)) = (ui.upgrade(), weak.upgrade()) else {
                return;
            };
            if screen
                .change_power(|menu| menu.confirm(Instant::now()))
                .is_some()
            {
                screen.back_to_entry();
                (ui.send)(Input::Suspend);
            }
        });

        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let ui = Rc::downgrade(self);
        let weak = Rc::downgrade(screen);
        keys.connect_key_pressed(move |_, key, _, state| {
            let (Some(ui), Some(screen)) = (ui.upgrade(), weak.upgrade()) else {
                return glib::Propagation::Proceed;
            };
            ui.input();
            if screen.asking() {
                match while_asking(key, state) {
                    WhileAsking::Cancel => {
                        screen.stop_asking();
                        return glib::Propagation::Stop;
                    }
                    // Not `stop_asking`: the key is already on its way to the
                    // button, so the entry must not have the focus yet, for the
                    // code below to put the character there.
                    WhileAsking::Typing(_) => {
                        screen.change_power(|menu| *menu = PowerMenu::Closed);
                    }
                    WhileAsking::Button => return glib::Propagation::Proceed,
                }
            }
            if key == gdk::Key::Escape {
                screen.entry.set_text("");
                ui.hide_prompt();
                screen.entry.grab_focus();
                return glib::Propagation::Stop;
            }
            let resting = !screen.stage.is_open();
            ui.show_prompt(&screen);
            if resting && halfling_screen::only_wakes(key) {
                screen.entry.grab_focus();
                return glib::Propagation::Stop;
            }
            // Typed while something else has the focus: into the entry.
            let typed = typed(key, state);
            let in_entry = gtk::prelude::GtkWindowExt::focus(&screen.window)
                .is_some_and(|focus| focus.is_ancestor(&screen.entry));
            if let Some(typed) = typed
                && !in_entry
                && screen.entry.is_editable()
            {
                screen.entry.grab_focus();
                let mut end = -1;
                screen
                    .entry
                    .insert_text(typed.encode_utf8(&mut [0; 4]), &mut end);
                screen.entry.set_position(-1);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        screen.window.add_controller(keys);

        let click = gtk::GestureClick::new();
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let ui = Rc::downgrade(self);
        let weak = Rc::downgrade(screen);
        click.connect_pressed(move |_, _, x, y| {
            if let (Some(ui), Some(screen)) = (ui.upgrade(), weak.upgrade()) {
                // A click anywhere else takes the question away.
                let inside = screen
                    .window
                    .pick(x, y, gtk::PickFlags::DEFAULT)
                    .is_some_and(|at| at == screen.question || at.is_ancestor(&screen.question));
                if !inside {
                    screen.stop_asking();
                }
                ui.input();
                ui.show_prompt(&screen);
            }
        });
        screen.window.add_controller(click);

        let motion = gtk::EventControllerMotion::new();
        let ui = Rc::downgrade(self);
        let from = Cell::new(None::<(f64, f64)>);
        motion.connect_motion(move |_, x, y| {
            // The first event only says where the pointer already was.
            let moved = from
                .replace(Some((x, y)))
                .is_some_and(|(a, b)| (a - x).abs() + (b - y).abs() > 1.0);
            if moved && let Some(ui) = ui.upgrade() {
                ui.input();
            }
        });
        screen.window.add_controller(motion);
    }

    fn input(&self) {
        self.last_input.set(Instant::now());
        (self.send)(Input::Activity);
    }

    fn show_prompt(&self, shown: &Rc<Screen>) {
        for screen in self.screens.borrow().iter() {
            let here = Rc::ptr_eq(screen, shown);
            if !here && screen.stage.is_open() {
                screen.entry.set_text("");
            }
            screen.stage.set_open(here);
        }
    }

    /// Shows the prompt where the keyboard is, if it is not shown already.
    fn reveal(&self) {
        self.last_input.set(Instant::now());
        let screens = self.screens.borrow();
        if screens.iter().any(|screen| screen.stage.is_open()) {
            return;
        }
        let screen = screens
            .iter()
            .find(|screen| screen.window.is_active())
            .or(screens.first())
            .cloned();
        drop(screens);
        if let Some(screen) = screen {
            self.show_prompt(&screen);
        }
    }

    /// Takes any question about suspending away.
    pub fn stop_asking(&self) {
        for screen in self.screens.borrow().iter() {
            screen.stop_asking();
        }
    }

    fn hide_prompt(&self) {
        self.stop_asking();
        for screen in self.screens.borrow().iter() {
            screen.stage.set_open(false);
        }
    }

    /// Shows the volume on every display for `timeout`.
    pub fn show_volume(
        self: &Rc<Self>,
        (icon, fraction, label): (&str, f64, String),
        timeout: Duration,
    ) {
        for screen in self.screens.borrow().iter() {
            screen.volume_icon.set_icon_name(Some(icon));
            screen.volume_level.set_fraction(fraction);
            screen
                .volume_level
                .update_property(&[gtk::accessible::Property::Label(&label)]);
            screen.volume.set_visible(true);
        }
        if let Some(source) = self.volume_timer.take() {
            source.remove();
        }
        let ui = Rc::downgrade(self);
        let source = glib::timeout_add_local_once(timeout, move || {
            if let Some(ui) = ui.upgrade() {
                // It has run: not to be removed.
                ui.volume_timer.take();
                for screen in ui.screens.borrow().iter() {
                    screen.volume.set_visible(false);
                }
            }
        });
        self.volume_timer.replace(Some(source));
    }

    pub fn clear_entry(&self) {
        for screen in self.screens.borrow().iter() {
            screen.entry.set_text("");
        }
    }

    pub fn shake(&self, factor: Factor) {
        for screen in self.screens.borrow().iter() {
            match factor {
                Factor::Password => halfling_screen::shake(&screen.entry),
                Factor::Fingerprint => halfling_screen::shake(&screen.finger.row),
                Factor::Face => halfling_screen::shake(&screen.face.row),
            }
        }
    }

    pub fn show(&self, view: View) {
        if *self.view.borrow() == view {
            return;
        }
        let old = self.view.replace(view.clone());
        for screen in self.screens.borrow().iter() {
            self.draw(screen);
        }
        // Somebody at the reader or the camera has touched no key yet.
        if speaks_up(&old.fingerprint, &view.fingerprint)
            || speaks_up(&old.face, &view.face)
            || (view.confirm && !old.confirm)
        {
            self.reveal();
        }
        self.announce(&old, &view);
    }

    fn announce(&self, old: &View, new: &View) {
        let mut said = Vec::new();
        if new.password.checking && !old.password.checking {
            said.push("Checking password".to_owned());
        }
        for (before, now) in [
            (&old.password.message, &new.password.message),
            (
                &old.password.prompt.as_ref().map(|p| p.0.clone()),
                &new.password.prompt.as_ref().map(|p| p.0.clone()),
            ),
        ] {
            if let Some(now) = now
                && before.as_ref() != Some(now)
            {
                said.push(now.clone());
            }
        }
        for (before, now) in [(&old.fingerprint, &new.fingerprint), (&old.face, &new.face)] {
            if let (Some(before), Some(now)) = (before, now)
                && before != now
            {
                said.push(now.text.clone());
            }
        }
        if said.is_empty() {
            return;
        }
        // Once: from the screen with the prompt.
        let screens = self.screens.borrow();
        if let Some(screen) = screens
            .iter()
            .find(|screen| screen.stage.is_open())
            .or(screens.first())
        {
            screen.window.announce(
                &said.join(". "),
                gtk::AccessibleAnnouncementPriority::Medium,
            );
        }
    }

    pub fn set_surroundings(&self, around: Surroundings) {
        let was_caps = self.around.borrow().caps_lock;
        let caps = around.caps_lock;
        self.around.replace(around);
        for screen in self.screens.borrow().iter() {
            self.draw(screen);
        }
        if caps
            && !was_caps
            && let Some(screen) = self.screens.borrow().first()
        {
            screen.window.announce(
                "Caps Lock is on",
                gtk::AccessibleAnnouncementPriority::Medium,
            );
        }
    }

    /// Once a second: the clock, and putting an unused prompt away.
    pub fn tick(&self) {
        let view = self.view.borrow();
        let unused = self.last_input.get().elapsed() > PROMPT_PATIENCE
            && !view.password.checking
            && view.password.prompt.is_none()
            && !view.confirm;
        drop(view);
        if unused {
            self.clear_entry();
            self.hide_prompt();
        }
        for screen in self.screens.borrow().iter() {
            screen.clock.tick("%H:%M");
        }
    }

    fn draw(&self, screen: &Screen) {
        let view = self.view.borrow();
        let around = self.around.borrow();

        screen.entry.set_editable(!view.password.checking);
        // Whatever is asked for stays hidden unless the peek icon is used.
        let placeholder = match &view.password.prompt {
            Some((prompt, _)) => prompt.as_str(),
            None => "Password",
        };
        screen.entry.set_placeholder_text(Some(placeholder));
        screen
            .entry
            .update_property(&[gtk::accessible::Property::Label(placeholder)]);

        let status = match (&view.password.message, view.password.checking) {
            (Some(message), _) => message.as_str(),
            (None, true) => "Checking…",
            (None, false) => "",
        };
        halfling_screen::show_status(&screen.status, status);
        if view.password.message.is_some() {
            screen.status.add_css_class("error");
        } else {
            screen.status.remove_css_class("error");
        }
        screen.confirm.set_visible(view.confirm);
        screen.finger.show(view.fingerprint.as_ref());
        screen.face.show(view.face.as_ref());

        screen.caps.set_visible(around.caps_lock);
        screen.layout.set_visible(around.layout.is_some());
        if let Some(layout) = &around.layout {
            screen.layout.set_text(layout);
            screen
                .layout
                .update_property(&[gtk::accessible::Property::Label(&format!(
                    "Keyboard layout: {layout}"
                ))]);
        }
        screen.battery.set_visible(around.battery.is_some());
        if let Some((percent, icon)) = &around.battery {
            screen.battery_icon.set_icon_name(Some(icon));
            screen.battery_label.set_text(&format!("{percent}%"));
            screen
                .battery_label
                .update_property(&[gtk::accessible::Property::Label(&format!(
                    "Battery {percent}%"
                ))]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: gdk::ModifierType = gdk::ModifierType::empty();

    #[test]
    fn escape_cancels_and_typing_goes_to_the_entry() {
        assert_eq!(while_asking(gdk::Key::Escape, NONE), WhileAsking::Cancel);
        assert_eq!(while_asking(gdk::Key::a, NONE), WhileAsking::Typing('a'));
        assert_eq!(
            while_asking(gdk::Key::_7, gdk::ModifierType::SHIFT_MASK),
            WhileAsking::Typing('7')
        );
        for key in [
            gdk::Key::Return,
            gdk::Key::KP_Enter,
            gdk::Key::space,
            gdk::Key::Tab,
            gdk::Key::Shift_L,
        ] {
            assert_eq!(while_asking(key, NONE), WhileAsking::Button, "{key:?}");
        }
    }

    #[test]
    fn a_picture_by_its_copy_and_halflings_own_drawn() {
        let spec = generated::Spec::new((640, 400), 1.0, 7, Accent::default());
        let copy = || Some(Canvas::plain(2, 2, [1; 3]));
        // halfling's own is drawn whatever copy is left from a picture before.
        assert_eq!(behind(Some(spec), copy), Behind::Generated(spec));
        assert_eq!(
            behind(None, copy),
            Behind::Copy(Canvas::plain(2, 2, [1; 3]))
        );
        assert_eq!(behind(None, || None), Behind::Nothing);
    }

    #[test]
    fn suspending_takes_the_button_and_then_the_question() {
        let start = Instant::now();
        let mut menu = PowerMenu::Open;
        assert_eq!(menu.choose(Sleep, start), None);
        // A second Enter right after the one that asked.
        assert_eq!(menu.confirm(start), None);
        let later = start + halfling_screen::power::ARMING;
        assert_eq!(menu.confirm(later), Some(Sleep));
        assert_eq!(menu.confirm(later), None);
    }
}
