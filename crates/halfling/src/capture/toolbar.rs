//! The toolbar: a layer surface at the bottom of the focused output with the
//! three modes, the options and a close button. It only shows the options and
//! sends what was asked for to the shell.
//!
//! Made for a touchpad first: everything is a button large enough to hit, a
//! drag or a two-finger swipe toward the person puts it away, and nothing needs
//! the pointer to rest on it or a key to be pressed.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::accessible::Property;
use gtk::prelude::*;
use gtk::{gdk, glib};
use halfling_ipc::capture::CaptureMode;
use relm4::adw;

use super::CaptureMsg;
use super::options::{DELAYS, Options};
use crate::app::Msg;
use crate::layer::{self, Edge, KeyboardMode, Layer, Zone};

const NAMESPACE: &str = "halfling-capture";
/// Distance from the bottom of the output.
const MARGIN: i32 = 24;
/// How far a swipe or a drag down has to go.
const SWIPE: f64 = 48.0;

const MODES: [(CaptureMode, &str, &str); 3] = [
    (CaptureMode::Region, "Region", "edit-select-all-symbolic"),
    (CaptureMode::Window, "Window", "focus-windows-symbolic"),
    (CaptureMode::Screen, "Screen", "video-display-symbolic"),
];

/// An option's check button and what it changes.
type Check<'a> = (&'a gtk::CheckButton, fn(&mut Options, bool));

/// Fails only during shutdown.
pub(super) fn send(shell: &relm4::Sender<Msg>, message: CaptureMsg) {
    let _ = shell.send(Msg::Capture(message));
}

struct View {
    shell: relm4::Sender<Msg>,
    window: gtk::Window,
    modes: [gtk::ToggleButton; 3],
    popover: gtk::Popover,
    pointer: gtk::CheckButton,
    save: gtk::CheckButton,
    delays: [gtk::ToggleButton; 4],
    options: Cell<Options>,
    /// The widgets are being set; that is not the user.
    syncing: Cell<bool>,
    natural_scroll: Cell<bool>,
    /// How far two fingers have moved toward the person in this gesture.
    swiped: Cell<f64>,
    monitor: RefCell<Option<gdk::Monitor>>,
}

impl View {
    fn show_options(&self) {
        let options = self.options.get();
        self.syncing.set(true);
        for ((mode, ..), button) in MODES.iter().zip(&self.modes) {
            button.set_active(*mode == options.mode);
            // One stop for Tab; the arrows go between them.
            button.set_focusable(*mode == options.mode);
        }
        for (delay, button) in DELAYS.iter().zip(&self.delays) {
            button.set_active(*delay == options.delay);
        }
        self.pointer.set_active(options.pointer);
        self.save.set_active(options.save);
        self.syncing.set(false);
    }

    fn change(&self, change: impl FnOnce(&mut Options)) {
        if self.syncing.get() {
            return;
        }
        let mut options = self.options.get();
        change(&mut options);
        let options = options.checked();
        self.options.set(options);
        self.show_options();
        send(&self.shell, CaptureMsg::Options(options));
    }

    fn take(&self, mode: CaptureMode) {
        self.change(|options| options.mode = mode);
        send(&self.shell, CaptureMsg::Take(mode));
    }

    fn selected(&self) -> CaptureMode {
        self.options.get().mode
    }

    fn mode_button(&self, mode: CaptureMode) -> &gtk::ToggleButton {
        let at = MODES.iter().position(|(m, ..)| *m == mode).unwrap_or(0);
        &self.modes[at]
    }
}

pub struct Toolbar(Rc<View>);

fn options_popover() -> (gtk::Popover, [gtk::ToggleButton; 4], [gtk::CheckButton; 2]) {
    let column = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let heading = gtk::Label::new(Some("Delay in Seconds"));
    heading.set_xalign(0.0);
    heading.add_css_class("heading");
    column.append(&heading);
    // In one row: the menu has to fit above the toolbar on a small screen.
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    row.add_css_class("linked");
    row.set_homogeneous(true);
    let delays = DELAYS.map(|delay| {
        let (label, said) = match delay {
            0 => ("None".to_owned(), "No delay".to_owned()),
            seconds => (seconds.to_string(), format!("{seconds} seconds")),
        };
        let button = gtk::ToggleButton::with_label(&label);
        button.update_property(&[Property::Label(&said)]);
        button
    });
    for button in &delays[1..] {
        button.set_group(Some(&delays[0]));
    }
    for button in &delays {
        row.append(button);
    }
    column.append(&row);
    column.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    // Copying is not a choice: niri always does.
    let checks = ["Include Pointer", "Save to Disk"].map(gtk::CheckButton::with_label);
    for button in &checks {
        column.append(button);
    }
    let popover = gtk::Popover::new();
    popover.set_child(Some(&column));
    popover.set_position(gtk::PositionType::Top);
    popover.add_css_class("capture-options");
    (popover, delays, checks)
}

impl Toolbar {
    /// Builds the toolbar, hidden.
    pub fn new(shell: &relm4::Sender<Msg>) -> Self {
        let window = layer::window(
            NAMESPACE,
            Layer::Overlay,
            KeyboardMode::Exclusive,
            Zone::Clear,
        );
        window.add_css_class("halfling-capture");
        window.set_title(Some("halfling screen capture"));
        window.update_property(&[Property::Label("Screen capture")]);
        layer::anchor(&window, &[Edge::Bottom]);
        layer::margin(&window, &[Edge::Bottom], MARGIN);
        window.set_hide_on_close(true);

        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        bar.add_css_class("capture-bar");

        let modes = MODES.map(|(mode, label, icon)| {
            let content = adw::ButtonContent::new();
            content.set_icon_name(icon);
            content.set_label(label);
            let button = gtk::ToggleButton::new();
            button.set_child(Some(&content));
            button.add_css_class("flat");
            let hint = match mode {
                CaptureMode::Region => "Capture a region (R)",
                CaptureMode::Window => "Capture the window (W)",
                CaptureMode::Screen => "Capture the screen (S)",
            };
            button.set_tooltip_text(Some(hint));
            button.update_property(&[Property::Label(label)]);
            button
        });
        for button in &modes[1..] {
            button.set_group(Some(&modes[0]));
        }
        for button in &modes {
            bar.append(button);
        }
        bar.append(&gtk::Separator::new(gtk::Orientation::Vertical));

        let (popover, delays, [pointer, save]) = options_popover();
        let menu = gtk::MenuButton::new();
        menu.set_icon_name("emblem-system-symbolic");
        menu.set_popover(Some(&popover));
        menu.set_direction(gtk::ArrowType::Up);
        menu.add_css_class("flat");
        menu.set_tooltip_text(Some("Options"));
        menu.update_property(&[Property::Label("Capture options")]);
        bar.append(&menu);

        let capture = gtk::Button::with_label("Capture");
        capture.add_css_class("suggested-action");
        bar.append(&capture);

        let close = gtk::Button::from_icon_name("window-close-symbolic");
        close.add_css_class("flat");
        close.add_css_class("circular");
        close.set_tooltip_text(Some("Close (Escape)"));
        close.update_property(&[Property::Label("Close")]);
        bar.append(&close);

        window.set_child(Some(&bar));
        window.set_application(Some(&relm4::main_application()));

        let view = Rc::new(View {
            shell: shell.clone(),
            window,
            modes,
            popover,
            pointer,
            save,
            delays,
            options: Cell::default(),
            syncing: Cell::default(),
            natural_scroll: Cell::new(true),
            swiped: Cell::default(),
            monitor: RefCell::default(),
        });

        let weak = Rc::downgrade(&view);
        for ((mode, ..), button) in MODES.iter().zip(&view.modes) {
            let (mode, weak) = (*mode, weak.clone());
            button.connect_toggled(move |button| {
                if let (true, Some(view)) = (button.is_active(), weak.upgrade()) {
                    view.change(|options| options.mode = mode);
                }
            });
        }
        for (delay, button) in DELAYS.iter().zip(&view.delays) {
            let (delay, weak) = (*delay, weak.clone());
            button.connect_toggled(move |button| {
                if let (true, Some(view)) = (button.is_active(), weak.upgrade()) {
                    view.change(|options| options.delay = delay);
                }
            });
        }
        let checks: [Check; 2] = [
            (&view.pointer, |options, on| options.pointer = on),
            (&view.save, |options, on| options.save = on),
        ];
        for (button, set) in checks {
            let weak = weak.clone();
            button.connect_toggled(move |button| {
                if let Some(view) = weak.upgrade() {
                    view.change(|options| set(options, button.is_active()));
                }
            });
        }
        let weak = Rc::downgrade(&view);
        capture.connect_clicked(move |_| {
            if let Some(view) = weak.upgrade() {
                view.take(view.selected());
            }
        });
        let to_shell = shell.clone();
        close.connect_clicked(move |_| send(&to_shell, CaptureMsg::Close));

        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&view);
        keys.connect_key_pressed(move |_, key, _, modifiers| {
            let Some(view) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let held = gdk::ModifierType::CONTROL_MASK
                | gdk::ModifierType::ALT_MASK
                | gdk::ModifierType::SUPER_MASK;
            if modifiers.intersects(held) {
                return glib::Propagation::Proceed;
            }
            let in_menu = view.popover.is_visible();
            match key {
                gdk::Key::Escape if in_menu => view.popover.popdown(),
                gdk::Key::Escape => send(&view.shell, CaptureMsg::Close),
                gdk::Key::r | gdk::Key::R if !in_menu => view.take(CaptureMode::Region),
                gdk::Key::w | gdk::Key::W if !in_menu => view.take(CaptureMode::Window),
                gdk::Key::s | gdk::Key::S if !in_menu => view.take(CaptureMode::Screen),
                // On a mode, Enter captures; on other buttons it presses them.
                gdk::Key::Return | gdk::Key::KP_Enter
                    if view.modes.iter().any(|button| button.has_focus()) =>
                {
                    view.take(view.selected());
                }
                // The arrows go from mode to mode, selecting each.
                gdk::Key::Left | gdk::Key::Right => {
                    let next = match view.modes.iter().position(|button| button.has_focus()) {
                        Some(at) if key == gdk::Key::Left => at.checked_sub(1),
                        Some(at) => Some(at + 1).filter(|&next| next < MODES.len()),
                        None => None,
                    };
                    let Some(next) = next else {
                        return glib::Propagation::Proceed;
                    };
                    view.change(|options| options.mode = MODES[next].0);
                    view.modes[next].grab_focus();
                }
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        view.window.add_controller(keys);

        // A drag downwards, by click or by finger on a touch screen.
        let drag = gtk::GestureDrag::new();
        drag.set_propagation_phase(gtk::PropagationPhase::Capture);
        drag.connect_drag_update(|drag, x, y| {
            // Past a click's wobble: the button under it is not pressed.
            if y > SWIPE / 3.0 && y > x.abs() {
                drag.set_state(gtk::EventSequenceState::Claimed);
            }
        });
        let weak = Rc::downgrade(&view);
        drag.connect_drag_end(move |_, x, y| {
            if let Some(view) = weak.upgrade()
                && y > SWIPE
                && y > x.abs()
            {
                send(&view.shell, CaptureMsg::Close);
            }
        });
        bar.add_controller(drag);

        // Two fingers on a touchpad come as scrolling.
        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        let weak = Rc::downgrade(&view);
        scroll.connect_scroll_begin(move |_| {
            if let Some(view) = weak.upgrade() {
                view.swiped.set(0.0);
            }
        });
        let weak = Rc::downgrade(&view);
        scroll.connect_scroll(move |scroll, _, dy| {
            if let Some(view) = weak.upgrade()
                // Not a wheel's notches.
                && scroll.unit() == gdk::ScrollUnit::Surface
            {
                let toward = if view.natural_scroll.get() { -dy } else { dy };
                let before = view.swiped.get();
                view.swiped.set(before + toward);
                if before <= SWIPE && before + toward > SWIPE {
                    send(&view.shell, CaptureMsg::Close);
                }
            }
            glib::Propagation::Proceed
        });
        bar.add_controller(scroll);

        Self(view)
    }

    pub fn visible(&self) -> bool {
        self.0.window.is_visible()
    }

    /// Opens on `monitor`, or wherever niri puts it, with the last mode focused.
    pub fn show(&self, options: Options, monitor: Option<&gdk::Monitor>, natural_scroll: bool) {
        let view = &self.0;
        view.options.set(options);
        view.natural_scroll.set(natural_scroll);
        view.swiped.set(0.0);
        view.show_options();
        if view.monitor.borrow().as_ref() != monitor {
            layer::place(&view.window, monitor);
            view.monitor.replace(monitor.cloned());
        }
        view.window.present();
        view.mode_button(options.mode).grab_focus();
    }

    pub fn hide(&self) {
        self.0.popover.popdown();
        self.0.window.set_visible(false);
    }
}
