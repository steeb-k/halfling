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
use gtk::glib::translate::ToGlibPtr;
use gtk::{gdk, glib};

use halfling_lockinfo::user::User;

use crate::machine::{Factor, Indicator, Look, View};
use crate::secret::Secret;

/// The prompt goes away again after this long without input.
const PROMPT_PATIENCE: Duration = Duration::from_secs(30);
const AVATAR: i32 = 96;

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

/// Whether an indicator now answers something the person did.
fn speaks_up(before: &Option<Indicator>, now: &Option<Indicator>) -> bool {
    before.is_some()
        && before != now
        && now
            .as_ref()
            .is_some_and(|now| matches!(now.look, Look::Retry | Look::Failed))
}

struct IndicatorRow {
    row: gtk::Box,
    icon: gtk::Image,
    label: gtk::Label,
}

impl IndicatorRow {
    fn new(icon_name: &str) -> Self {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        row.set_halign(gtk::Align::Center);
        row.set_visible(false);
        let icon = gtk::Image::from_icon_name(icon_name);
        icon.set_accessible_role(gtk::AccessibleRole::Presentation);
        let label = gtk::Label::new(None);
        label.set_wrap(true);
        label.set_max_width_chars(40);
        row.append(&icon);
        row.append(&label);
        Self { row, icon, label }
    }

    fn show(&self, indicator: Option<&Indicator>) {
        self.row.set_visible(indicator.is_some());
        let Some(indicator) = indicator else { return };
        self.label.set_text(&indicator.text);
        for (class, on) in [
            ("dim-label", indicator.look == Look::Stopped),
            ("success", false),
            ("warning", indicator.look == Look::Retry),
            ("error", indicator.look == Look::Failed),
            ("accent", indicator.look == Look::Busy),
        ] {
            if on {
                self.icon.add_css_class(class);
            } else {
                self.icon.remove_css_class(class);
            }
        }
    }
}

struct Screen {
    window: gtk::Window,
    date: gtk::Label,
    time: gtk::Label,
    prompt: gtk::Box,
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
}

pub struct Ui {
    user: User,
    send: Box<dyn Fn(Input)>,
    screens: RefCell<Vec<Rc<Screen>>>,
    view: RefCell<View>,
    around: RefCell<Surroundings>,
    last_input: Cell<Instant>,
}

/// The entry's text, copied straight from GTK's buffer (which is wiped by GTK)
/// into one of ours, with no other copy made. `None` if it is too long.
fn take_secret(entry: &gtk::PasswordEntry) -> Option<Secret> {
    let editable: &gtk::Editable = entry.upcast_ref();
    let pointer: *mut gtk::ffi::GtkEditable = editable.to_glib_none().0;
    // SAFETY: the pointer is valid while `entry` is, and the string it returns
    // until the entry changes, which cannot happen in between.
    unsafe {
        let text = gtk::ffi::gtk_editable_get_text(pointer);
        if text.is_null() {
            return Some(Secret::new());
        }
        Secret::copy_of(std::ffi::CStr::from_ptr(text).to_bytes())
    }
}

/// Nobody has said who they are yet. Pasting into the entry and showing it
/// would let anybody read the session's clipboard, copying would leave a
/// password there, and GTK's inspector opens with a key.
fn seal(window: &gtk::Window, entry: &gtk::PasswordEntry) {
    window.connect_enable_debugging(|window, _| {
        glib::signal::signal_stop_emission_by_name(window, "enable-debugging");
        true
    });
    let Some(text) = entry.first_child().and_downcast::<gtk::Text>() else {
        log::error!("the password entry is not built as expected; pasting works in it");
        return;
    };
    text.connect_paste_clipboard(|text| {
        glib::signal::signal_stop_emission_by_name(text, "paste-clipboard");
    });
    text.connect_copy_clipboard(|text| {
        glib::signal::signal_stop_emission_by_name(text, "copy-clipboard");
    });
    text.connect_cut_clipboard(|text| {
        glib::signal::signal_stop_emission_by_name(text, "cut-clipboard");
    });
}

/// The picture AccountsService or the home directory has of the user.
fn picture(user: &User) -> Option<gdk::Texture> {
    let paths = [
        PathBuf::from("/var/lib/AccountsService/icons").join(&user.name),
        user.home.join(".face"),
    ];
    paths.iter().find_map(|path| {
        let small = std::fs::metadata(path)
            .is_ok_and(|found| found.is_file() && found.len() < 4 * 1024 * 1024);
        small
            .then(|| gdk::Texture::from_filename(path).ok())
            .flatten()
    })
}

impl Ui {
    pub fn new(user: User, send: impl Fn(Input) + 'static) -> Rc<Self> {
        Rc::new(Self {
            user,
            send: Box::new(send),
            screens: RefCell::default(),
            view: RefCell::default(),
            around: RefCell::default(),
            last_input: Cell::new(Instant::now()),
        })
    }

    /// A window for one output, not yet realized.
    pub fn window(self: &Rc<Self>) -> gtk::Window {
        let window = gtk::Window::new();
        window.add_css_class("halfling-lock");
        window.set_title(Some("Screen locked"));

        let date = gtk::Label::new(None);
        date.add_css_class("title-2");
        let time = gtk::Label::new(None);
        time.add_css_class("halfling-lock-time");

        let avatar = adw::Avatar::new(AVATAR, Some(&self.user.real_name), true);
        avatar.set_custom_image(picture(&self.user).as_ref());
        avatar.set_accessible_role(gtk::AccessibleRole::Presentation);
        let name = gtk::Label::new(Some(&self.user.real_name));
        name.add_css_class("title-3");
        name.set_wrap(true);

        let entry = gtk::PasswordEntry::new();
        entry.set_show_peek_icon(true);
        entry.set_width_request(320);
        entry.set_halign(gtk::Align::Center);
        entry.set_placeholder_text(Some("Password"));
        entry.update_property(&[gtk::accessible::Property::Label("Password")]);

        seal(&window, &entry);

        let confirm = gtk::Button::with_label("Confirm Face Unlock");
        confirm.add_css_class("pill");
        confirm.add_css_class("suggested-action");
        confirm.set_halign(gtk::Align::Center);
        confirm.set_visible(false);

        let status = gtk::Label::builder()
            .wrap(true)
            .max_width_chars(48)
            .justify(gtk::Justification::Center)
            .accessible_role(gtk::AccessibleRole::Status)
            .build();
        let caps = gtk::Label::new(Some("Caps Lock is on"));
        caps.add_css_class("warning");
        caps.set_visible(false);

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
        prompt.set_opacity(0.0);

        let middle = gtk::Box::new(gtk::Orientation::Vertical, 6);
        middle.set_valign(gtk::Align::Center);
        middle.set_halign(gtk::Align::Center);
        middle.set_margin_top(24);
        middle.set_margin_bottom(72);
        middle.append(&date);
        middle.append(&time);
        middle.append(&prompt);

        let layout = gtk::Label::new(None);
        layout.set_visible(false);
        let battery = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let battery_icon = gtk::Image::new();
        battery_icon.set_accessible_role(gtk::AccessibleRole::Presentation);
        let battery_label = gtk::Label::new(None);
        battery.append(&battery_icon);
        battery.append(&battery_label);
        battery.set_visible(false);
        let suspend = gtk::Button::from_icon_name("weather-clear-night-symbolic");
        suspend.add_css_class("circular");
        suspend.set_tooltip_text(None);
        suspend.update_property(&[gtk::accessible::Property::Label("Suspend")]);

        let corner = gtk::Box::new(gtk::Orientation::Horizontal, 18);
        corner.set_halign(gtk::Align::End);
        corner.set_valign(gtk::Align::End);
        corner.set_margin_end(24);
        corner.set_margin_bottom(24);
        corner.append(&layout);
        corner.append(&battery);
        corner.append(&suspend);

        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&middle));
        overlay.add_overlay(&corner);
        window.set_child(Some(&overlay));

        let screen = Rc::new(Screen {
            window: window.clone(),
            date,
            time,
            prompt,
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
        });
        self.connect(&screen, &suspend);
        self.screens.borrow_mut().push(screen.clone());
        self.draw(&screen);
        window
    }

    fn connect(self: &Rc<Self>, screen: &Rc<Screen>, suspend: &gtk::Button) {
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
        let ui = Rc::downgrade(self);
        suspend.connect_clicked(move |_| {
            if let Some(ui) = ui.upgrade() {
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
            if key == gdk::Key::Escape {
                screen.entry.set_text("");
                ui.hide_prompt();
                screen.entry.grab_focus();
                return glib::Propagation::Stop;
            }
            ui.show_prompt(&screen);
            // Typed while something else has the focus: into the entry.
            let typed = key.to_unicode().filter(|c| {
                !c.is_control()
                    && *c != ' '
                    && !state
                        .intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK)
            });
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
        click.connect_pressed(move |_, _, _, _| {
            if let (Some(ui), Some(screen)) = (ui.upgrade(), weak.upgrade()) {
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
            if !here && screen.prompt.opacity() > 0.0 {
                screen.entry.set_text("");
            }
            screen.prompt.set_opacity(if here { 1.0 } else { 0.0 });
        }
    }

    /// Shows the prompt where the keyboard is, if it is not shown already.
    fn reveal(&self) {
        self.last_input.set(Instant::now());
        let screens = self.screens.borrow();
        if screens.iter().any(|screen| screen.prompt.opacity() > 0.0) {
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

    fn hide_prompt(&self) {
        for screen in self.screens.borrow().iter() {
            screen.prompt.set_opacity(0.0);
        }
    }

    pub fn clear_entry(&self) {
        for screen in self.screens.borrow().iter() {
            screen.entry.set_text("");
        }
    }

    pub fn shake(&self, factor: Factor) {
        for screen in self.screens.borrow().iter() {
            let widget: gtk::Widget = match factor {
                Factor::Password => screen.entry.clone().upcast(),
                Factor::Fingerprint => screen.finger.row.clone().upcast(),
                Factor::Face => screen.face.row.clone().upcast(),
            };
            widget.remove_css_class("shake");
            // Added again on a later turn, so that the animation restarts.
            glib::idle_add_local_once({
                let widget = widget.clone();
                move || widget.add_css_class("shake")
            });
            glib::timeout_add_local_once(Duration::from_millis(600), move || {
                widget.remove_css_class("shake");
            });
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
            .find(|screen| screen.prompt.opacity() > 0.0)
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
        let now = chrono::Local::now();
        let date = now.format("%A, %B %-d").to_string();
        let time = now.format("%H:%M").to_string();
        for screen in self.screens.borrow().iter() {
            if screen.date.text() != date {
                screen.date.set_text(&date);
            }
            if screen.time.text() != time {
                screen.time.set_text(&time);
            }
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
        screen.status.set_text(status);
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
