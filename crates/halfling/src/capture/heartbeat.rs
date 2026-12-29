//! One pixel that changes a few times a second for as long as something is
//! recorded, in a corner of what is recorded.
//!
//! The recorder is given a frame only when the picture changes. Without this a
//! still screen would give a video that ends at its last change, and a recorder
//! waiting for a frame does not act on being told to stop. The pixel is black
//! at one or two parts in a hundred and takes no clicks.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{cairo, gdk, glib};

use crate::layer::{self, Edge, KeyboardMode, Layer, Zone};

/// Often enough that the end of a video is where it was stopped.
const EVERY: Duration = Duration::from_millis(250);

pub struct Heartbeat {
    window: gtk::Window,
    timer: RefCell<Option<glib::SourceId>>,
}

fn beat(window: &gtk::Window) {
    if window.has_css_class("beat") {
        window.remove_css_class("beat");
    } else {
        window.add_css_class("beat");
    }
}

impl Heartbeat {
    pub fn new() -> Rc<Self> {
        let window = layer::window(
            "halfling-recording-heartbeat",
            Layer::Overlay,
            KeyboardMode::None,
            Zone::Ignore,
        );
        window.add_css_class("halfling-heartbeat");
        window.set_accessible_role(gtk::AccessibleRole::Presentation);
        layer::anchor(&window, &[Edge::Top, Edge::Left]);
        window.set_hide_on_close(true);
        window.set_application(Some(&relm4::main_application()));
        window.connect_map(|window| {
            if let Some(surface) = window.surface() {
                surface.set_input_region(Some(&cairo::Region::create()));
            }
        });
        Rc::new(Self {
            window,
            timer: RefCell::default(),
        })
    }

    /// At `(x, y)` of `monitor`.
    pub fn start(&self, monitor: Option<&gdk::Monitor>, (x, y): (i32, i32)) {
        self.stop();
        layer::place(&self.window, monitor);
        layer::margin(&self.window, &[Edge::Left], x);
        layer::margin(&self.window, &[Edge::Top], y);
        self.window.present();
        let window = self.window.clone();
        let timer = glib::timeout_add_local(EVERY, move || {
            beat(&window);
            glib::ControlFlow::Continue
        });
        self.timer.replace(Some(timer));
    }

    /// Changes the picture now.
    pub fn beat(&self) {
        beat(&self.window);
    }

    /// Taking it away changes the picture once more.
    pub fn stop(&self) {
        if let Some(timer) = self.timer.take() {
            timer.remove();
        }
        self.window.set_visible(false);
    }
}
