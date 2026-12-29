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
use gtk::{gdk, glib};

use halfling_auth::secret::Secret;
use halfling_lockinfo::user::User;
use halfling_screen::{Clock, IndicatorRow, seal, speaks_up, take_secret};

use crate::machine::{Factor, View};

/// The prompt goes away again after this long without input.
const PROMPT_PATIENCE: Duration = Duration::from_secs(30);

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

/// The picture AccountsService or the home directory has of the user.
fn picture(user: &User) -> Option<gdk::Texture> {
    halfling_screen::picture(&[
        PathBuf::from("/var/lib/AccountsService/icons").join(&user.name),
        user.home.join(".face"),
    ])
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

        let clock = Clock::new();

        let avatar = halfling_screen::avatar(&self.user.real_name, picture(&self.user).as_ref());
        let name = gtk::Label::new(Some(&self.user.real_name));
        name.add_css_class("title-3");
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
        prompt.set_opacity(0.0);

        let middle = gtk::Box::new(gtk::Orientation::Vertical, 6);
        middle.set_valign(gtk::Align::Center);
        middle.set_halign(gtk::Align::Center);
        middle.set_margin_top(24);
        middle.set_margin_bottom(72);
        middle.append(&clock.date);
        middle.append(&clock.time);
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

        // A lock surface larger than its display is a protocol error: the lock
        // screen would end, each time, and leave the session locked for good.
        let page = gtk::ScrolledWindow::new();
        page.set_child(Some(&middle));
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&page));
        overlay.add_overlay(&corner);
        window.set_child(Some(&overlay));

        let screen = Rc::new(Screen {
            window: window.clone(),
            clock,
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
