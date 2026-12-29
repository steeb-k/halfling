//! Finds out when niri's region picker has gone, which niri does not say.
//!
//! While the picker is up it has the keyboard, over everything else. An empty
//! surface that asks for the keyboard therefore gets it at the moment the
//! picker goes, whatever ended it and even with no window open; it then leaves
//! at once. It is mapped after niri has taken its picture, so it is not in it.
//! The stylesheet gives it a trace of color: GTK draws nothing for an empty
//! window, and niri gives the keyboard to none that has not drawn.

use gtk::prelude::*;

use super::CaptureMsg;
use super::toolbar::send;
use crate::app::Msg;
use crate::layer::{self, Edge, KeyboardMode, Layer, Zone};

pub struct Sentinel(gtk::Window);

impl Sentinel {
    /// Builds it, hidden.
    pub fn new(shell: &relm4::Sender<Msg>) -> Self {
        let window = layer::window(
            "halfling-capture-sentinel",
            Layer::Overlay,
            KeyboardMode::Exclusive,
            Zone::Ignore,
        );
        window.add_css_class("halfling-sentinel");
        layer::anchor(&window, &[Edge::Top, Edge::Left]);
        window.set_hide_on_close(true);
        window.set_application(Some(&relm4::main_application()));
        let shell = shell.clone();
        window.connect_is_active_notify(move |window| {
            if window.is_active() {
                window.set_visible(false);
                send(&shell, CaptureMsg::PickerGone);
            }
        });
        Self(window)
    }

    /// To be called once niri has been told to show its picker.
    pub fn watch(&self) {
        self.0.present();
    }

    pub fn hide(&self) {
        self.0.set_visible(false);
    }
}
