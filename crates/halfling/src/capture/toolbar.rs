//! The toolbar: a layer surface at the bottom of the focused output with the
//! choice of screenshot or recording, the modes, the options and a close
//! button. While something is recorded it begins with Stop instead of that
//! choice. It only shows the options and sends what was asked for to the shell.
//!
//! Made for a touchpad first: everything is a button large enough to hit, a
//! drag or a two-finger swipe toward the person puts it away, and nothing needs
//! the pointer to rest on it or a key to be pressed.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::accessible::Property;
use gtk::prelude::*;
use gtk::{gdk, glib};
use halfling_ipc::capture::{CaptureMode, RecordMode, Sound};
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

/// The sounds and what their buttons say and are called.
const SOUNDS: [(Sound, &str, &str); 4] = [
    (Sound::None, "None", "No sound"),
    (Sound::Output, "System", "System sound"),
    (Sound::Mic, "Mic", "Microphone"),
    (Sound::Both, "Both", "System sound and microphone"),
];
const RATES: [u32; 2] = [30, 60];

/// An option's check button and what it changes.
type Check<'a> = (&'a gtk::CheckButton, fn(&mut Options, bool));

/// Fails only during shutdown.
pub(super) fn send(shell: &relm4::Sender<Msg>, message: CaptureMsg) {
    let _ = shell.send(Msg::Capture(message));
}

struct View {
    shell: relm4::Sender<Msg>,
    window: gtk::Window,
    /// Screenshot or recording.
    kinds: gtk::Box,
    record: gtk::ToggleButton,
    stop: gtk::Button,
    modes: [gtk::ToggleButton; 3],
    primary: gtk::Button,
    menu: Menu,
    options: Cell<Options>,
    /// A recording is chosen, not a screenshot.
    recording: Cell<bool>,
    /// The config's frame rate, shown when none was chosen.
    frame_rate: Cell<u32>,
    /// The widgets are being set; that is not the user.
    syncing: Cell<bool>,
    natural_scroll: Cell<bool>,
    /// Whether the config copies, where niri can be told not to.
    copy: Cell<bool>,
    /// How far two fingers have moved toward the person in this gesture.
    swiped: Cell<f64>,
    monitor: RefCell<Option<gdk::Monitor>>,
}

impl View {
    /// The mode that is marked.
    fn marked(&self) -> CaptureMode {
        let options = self.options.get();
        if !self.recording.get() {
            return options.mode;
        }
        match options.record_mode() {
            RecordMode::Region => CaptureMode::Region,
            RecordMode::Screen => CaptureMode::Screen,
        }
    }

    fn show_options(&self) {
        let options = self.options.get();
        let recording = self.recording.get();
        let marked = self.marked();
        self.syncing.set(true);
        for ((mode, label, _), button) in MODES.iter().zip(&self.modes) {
            button.set_active(*mode == marked);
            // One stop for Tab; the arrows go between them.
            button.set_focusable(*mode == marked);
            // There is no window recording.
            button.set_visible(!recording || *mode != CaptureMode::Window);
            let what = if recording { "Record" } else { "Capture" };
            let hint = match mode {
                CaptureMode::Region => format!("{what} a region (R)"),
                CaptureMode::Window => format!("{what} the window (W)"),
                CaptureMode::Screen => format!("{what} the screen (S)"),
            };
            button.set_tooltip_text(Some(&hint));
            button.update_property(&[Property::Label(label)]);
        }
        self.record.set_active(recording);
        self.primary
            .set_label(if recording { "Record" } else { "Capture" });
        for (delay, button) in DELAYS.iter().zip(&self.menu.delays) {
            button.set_active(*delay == options.delay);
        }
        for ((sound, ..), button) in SOUNDS.iter().zip(&self.menu.sounds) {
            button.set_active(*sound == options.sound);
        }
        let fps = options.fps.unwrap_or(self.frame_rate.get());
        for (rate, button) in RATES.iter().zip(&self.menu.rates) {
            button.set_active(*rate == fps);
        }
        for row in &self.menu.recording_only {
            row.set_visible(recording);
        }
        self.menu.pointer.set_active(options.pointer);
        self.menu.save.set_active(options.save);
        self.menu.save.set_visible(!recording);
        self.menu
            .copy
            .set_active(options.copy.unwrap_or(self.copy.get()));
        self.menu.copy.set_visible(!recording);
        // A window keeps its size when what is in it gets smaller.
        self.window.set_default_size(-1, -1);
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

    /// Screenshot or recording.
    fn choose_kind(&self, recording: bool) {
        // One recording at a time.
        if self.syncing.get() || self.stop.is_visible() {
            return;
        }
        self.recording.set(recording);
        self.show_options();
    }

    fn select(&self, mode: CaptureMode) {
        let recording = self.recording.get();
        self.change(|options| {
            if recording {
                options.record_region = mode == CaptureMode::Region;
            } else {
                options.mode = mode;
            }
        });
    }

    fn take(&self, mode: CaptureMode) {
        if self.recording.get() && mode == CaptureMode::Window {
            return;
        }
        self.select(mode);
        send(
            &self.shell,
            if self.recording.get() {
                CaptureMsg::Record(match mode {
                    CaptureMode::Region => RecordMode::Region,
                    _ => RecordMode::Screen,
                })
            } else {
                CaptureMsg::Take(mode)
            },
        );
    }
}

pub struct Toolbar(Rc<View>);

/// What is in the options menu.
struct Menu {
    popover: gtk::Popover,
    delays: [gtk::ToggleButton; 4],
    sounds: [gtk::ToggleButton; 4],
    rates: [gtk::ToggleButton; 2],
    recording_only: [gtk::Widget; 2],
    pointer: gtk::CheckButton,
    save: gtk::CheckButton,
    copy: gtk::CheckButton,
}

/// A row of linked buttons of which one is down, after its name.
fn choice<const N: usize>(
    name: &str,
    said: [(String, String); N],
) -> (gtk::Box, [gtk::ToggleButton; N]) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let label = gtk::Label::new(Some(name));
    label.set_xalign(0.0);
    label.set_width_chars(6);
    label.add_css_class("heading");
    row.append(&label);
    let linked = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    linked.add_css_class("linked");
    linked.set_homogeneous(true);
    linked.set_hexpand(true);
    let buttons = said.map(|(label, said)| {
        let button = gtk::ToggleButton::with_label(&label);
        button.update_property(&[Property::Label(&said)]);
        button
    });
    for button in &buttons[1..] {
        button.set_group(Some(&buttons[0]));
    }
    for button in &buttons {
        linked.append(button);
    }
    row.append(&linked);
    (row, buttons)
}

/// In rows, each with its name beside it: the menu has to fit above the toolbar
/// on a small screen.
fn options_menu() -> Menu {
    let column = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let (row, delays) = choice(
        "Delay",
        DELAYS.map(|delay| match delay {
            0 => ("None".to_owned(), "No delay".to_owned()),
            seconds => (seconds.to_string(), format!("{seconds} seconds")),
        }),
    );
    column.append(&row);
    let (sound_row, sounds) = choice(
        "Sound",
        SOUNDS.map(|(_, label, said)| (label.to_owned(), said.to_owned())),
    );
    column.append(&sound_row);
    let (rate_row, rates) = choice(
        "Frames",
        RATES.map(|rate| (rate.to_string(), format!("{rate} frames per second"))),
    );
    column.append(&rate_row);
    let [pointer, save, copy] =
        ["Include Pointer", "Save to Disk", "Copy to Clipboard"].map(gtk::CheckButton::with_label);
    column.append(&pointer);
    column.append(&save);
    column.append(&copy);
    let popover = gtk::Popover::new();
    popover.set_child(Some(&column));
    popover.set_position(gtk::PositionType::Top);
    popover.add_css_class("capture-options");
    Menu {
        popover,
        delays,
        sounds,
        rates,
        recording_only: [sound_row.upcast(), rate_row.upcast()],
        pointer,
        save,
        copy,
    }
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

        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        bar.add_css_class("capture-bar");

        let stop = gtk::Button::new();
        let content = adw::ButtonContent::new();
        content.set_icon_name("media-playback-stop-symbolic");
        content.set_label("Stop");
        stop.set_child(Some(&content));
        stop.add_css_class("destructive-action");
        stop.set_tooltip_text(Some("Stop Recording"));
        stop.update_property(&[Property::Label("Stop Recording")]);
        bar.append(&stop);

        let kinds = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        kinds.add_css_class("linked");
        let [shot, record] = [
            ("camera-photo-symbolic", "Screenshot"),
            ("camera-video-symbolic", "Record Video"),
        ]
        .map(|(icon, said)| {
            let button = gtk::ToggleButton::new();
            button.set_icon_name(icon);
            button.set_tooltip_text(Some(&format!("{said} (V)")));
            button.update_property(&[Property::Label(said)]);
            kinds.append(&button);
            button
        });
        // A click must not take the focus from Capture.
        shot.set_focus_on_click(false);
        record.set_focus_on_click(false);
        record.set_group(Some(&shot));
        shot.set_active(true);
        bar.append(&kinds);

        let modes = MODES.map(|(_, label, icon)| {
            let content = adw::ButtonContent::new();
            content.set_icon_name(icon);
            content.set_label(label);
            let button = gtk::ToggleButton::new();
            button.set_child(Some(&content));
            button.add_css_class("flat");
            button.set_focus_on_click(false);
            button
        });
        for button in &modes[1..] {
            button.set_group(Some(&modes[0]));
        }
        for button in &modes {
            bar.append(button);
        }
        bar.append(&gtk::Separator::new(gtk::Orientation::Vertical));

        let options = options_menu();
        let menu = gtk::MenuButton::new();
        menu.set_icon_name("emblem-system-symbolic");
        menu.set_popover(Some(&options.popover));
        menu.set_direction(gtk::ArrowType::Up);
        menu.add_css_class("flat");
        menu.set_tooltip_text(Some("Options"));
        menu.update_property(&[Property::Label("Capture options")]);
        bar.append(&menu);

        let primary = gtk::Button::with_label("Capture");
        primary.add_css_class("suggested-action");
        // The default: Enter presses it wherever Enter has no meaning of its own.
        primary.set_receives_default(true);
        bar.append(&primary);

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
            kinds,
            record,
            stop,
            modes,
            primary,
            menu: options,
            options: Cell::default(),
            recording: Cell::default(),
            frame_rate: Cell::new(30),
            syncing: Cell::default(),
            natural_scroll: Cell::new(true),
            copy: Cell::new(true),
            swiped: Cell::default(),
            monitor: RefCell::default(),
        });

        let weak = Rc::downgrade(&view);
        for ((mode, ..), button) in MODES.iter().zip(&view.modes) {
            let (mode, weak) = (*mode, weak.clone());
            button.connect_toggled(move |button| {
                if let (true, Some(view)) = (button.is_active(), weak.upgrade()) {
                    view.select(mode);
                }
            });
        }
        for (delay, button) in DELAYS.iter().zip(&view.menu.delays) {
            let (delay, weak) = (*delay, weak.clone());
            button.connect_toggled(move |button| {
                if let (true, Some(view)) = (button.is_active(), weak.upgrade()) {
                    view.change(|options| options.delay = delay);
                }
            });
        }
        for ((sound, ..), button) in SOUNDS.iter().zip(&view.menu.sounds) {
            let (sound, weak) = (*sound, weak.clone());
            button.connect_toggled(move |button| {
                if let (true, Some(view)) = (button.is_active(), weak.upgrade()) {
                    view.change(|options| options.sound = sound);
                }
            });
        }
        for (rate, button) in RATES.iter().zip(&view.menu.rates) {
            let (rate, weak) = (*rate, weak.clone());
            button.connect_toggled(move |button| {
                if let (true, Some(view)) = (button.is_active(), weak.upgrade()) {
                    view.change(|options| options.fps = Some(rate));
                }
            });
        }
        let checks: [Check; 3] = [
            (&view.menu.pointer, |options, on| options.pointer = on),
            (&view.menu.save, |options, on| options.save = on),
            (&view.menu.copy, |options, on| options.copy = Some(on)),
        ];
        for (button, set) in checks {
            let weak = weak.clone();
            button.connect_toggled(move |button| {
                if let Some(view) = weak.upgrade() {
                    view.change(|options| set(options, button.is_active()));
                }
            });
        }
        // Back from the options, Capture is next.
        let weak = Rc::downgrade(&view);
        view.menu.popover.connect_closed(move |_| {
            if let Some(view) = weak.upgrade() {
                view.primary.grab_focus();
            }
        });
        let weak = Rc::downgrade(&view);
        view.record.connect_toggled(move |button| {
            if let Some(view) = weak.upgrade() {
                view.choose_kind(button.is_active());
            }
        });
        let weak = Rc::downgrade(&view);
        view.primary.connect_clicked(move |_| {
            if let Some(view) = weak.upgrade() {
                view.take(view.marked());
            }
        });
        let to_shell = shell.clone();
        view.stop
            .connect_clicked(move |_| send(&to_shell, CaptureMsg::StopRecording));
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
            let in_menu = view.menu.popover.is_visible();
            match key {
                gdk::Key::Escape if in_menu => view.menu.popover.popdown(),
                gdk::Key::Escape => send(&view.shell, CaptureMsg::Close),
                gdk::Key::r | gdk::Key::R if !in_menu => view.take(CaptureMode::Region),
                gdk::Key::w | gdk::Key::W if !in_menu => view.take(CaptureMode::Window),
                gdk::Key::s | gdk::Key::S if !in_menu => view.take(CaptureMode::Screen),
                gdk::Key::v | gdk::Key::V if !in_menu => {
                    view.choose_kind(!view.recording.get());
                    view.primary.grab_focus();
                }
                // On a mode, Enter takes it; on other buttons it presses them.
                gdk::Key::Return | gdk::Key::KP_Enter
                    if view.modes.iter().any(|button| button.has_focus()) =>
                {
                    view.take(view.marked());
                }
                // The arrows go from mode to mode, selecting each.
                gdk::Key::Left | gdk::Key::Right => {
                    let shown: Vec<usize> = (0..MODES.len())
                        .filter(|&at| view.modes[at].is_visible())
                        .collect();
                    let next = match shown.iter().position(|&at| view.modes[at].has_focus()) {
                        Some(at) if key == gdk::Key::Left => at.checked_sub(1),
                        Some(at) => Some(at + 1).filter(|&next| next < shown.len()),
                        None => None,
                    };
                    let Some(next) = next.map(|next| shown[next]) else {
                        return glib::Propagation::Proceed;
                    };
                    view.select(MODES[next].0);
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

    /// Opens on `monitor`, or wherever niri puts it: for a screenshot, with
    /// Capture focused and default, or with Stop focused while `recording`.
    pub fn show(
        &self,
        options: Options,
        monitor: Option<&gdk::Monitor>,
        natural_scroll: bool,
        frame_rate: u32,
        copy: bool,
        recording: bool,
    ) {
        let view = &self.0;
        view.copy.set(copy);
        view.options.set(options);
        view.natural_scroll.set(natural_scroll);
        view.frame_rate.set(frame_rate);
        view.swiped.set(0.0);
        view.recording.set(false);
        view.stop.set_visible(recording);
        view.kinds.set_visible(!recording);
        view.show_options();
        if view.monitor.borrow().as_ref() != monitor {
            layer::place(&view.window, monitor);
            view.monitor.replace(monitor.cloned());
        }
        view.window.present();
        // Enter or Space does the obvious thing at once.
        let first = if recording { &view.stop } else { &view.primary };
        view.window.set_default_widget(Some(first));
        first.grab_focus();
    }

    pub fn hide(&self) {
        self.0.menu.popover.popdown();
        self.0.window.set_visible(false);
    }
}
