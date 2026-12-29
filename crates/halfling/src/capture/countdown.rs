//! The seconds left before a delayed capture. A small surface that takes the
//! keyboard only until something else is clicked, so that the person can set
//! the picture up, with Cancel as a button as well as Escape.

use gtk::accessible::Property;
use gtk::prelude::*;
use gtk::{gdk, glib};

use super::CaptureMsg;
use super::toolbar::send;
use crate::app::Msg;
use crate::layer::{self, Edge, KeyboardMode, Layer, Zone};

const NAMESPACE: &str = "halfling-capture-countdown";
const MARGIN: i32 = 24;

pub struct Countdown {
    window: gtk::Window,
    label: gtk::Label,
    cancel: gtk::Button,
}

impl Countdown {
    pub fn new(shell: &relm4::Sender<Msg>) -> Self {
        let window = layer::window(
            NAMESPACE,
            Layer::Overlay,
            KeyboardMode::OnDemand,
            Zone::Clear,
        );
        window.add_css_class("halfling-capture");
        window.set_title(Some("halfling capture countdown"));
        window.update_property(&[Property::Label("Capture countdown")]);
        layer::anchor(&window, &[Edge::Bottom]);
        layer::margin(&window, &[Edge::Bottom], MARGIN);
        window.set_hide_on_close(true);

        let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        row.add_css_class("capture-bar");
        row.add_css_class("capture-countdown");
        let label = gtk::Label::builder()
            .accessible_role(gtk::AccessibleRole::Status)
            .build();
        label.add_css_class("title-1");
        label.add_css_class("numeric");
        label.set_width_chars(3);
        row.append(&label);
        let cancel = gtk::Button::with_label("Cancel");
        row.append(&cancel);
        window.set_child(Some(&row));
        window.set_application(Some(&relm4::main_application()));

        let to_shell = shell.clone();
        cancel.connect_clicked(move |_| send(&to_shell, CaptureMsg::CancelCountdown));
        let keys = gtk::EventControllerKey::new();
        let to_shell = shell.clone();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape {
                send(&to_shell, CaptureMsg::CancelCountdown);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        window.add_controller(keys);

        Self {
            window,
            label,
            cancel,
        }
    }

    pub fn show(&self, seconds: u32, monitor: Option<&gdk::Monitor>) {
        self.label.set_label(&seconds.to_string());
        self.label
            .update_property(&[Property::Label(&format!("Capture in {seconds} seconds"))]);
        if !self.window.is_visible() {
            layer::place(&self.window, monitor);
            self.window.present();
            self.cancel.grab_focus();
        }
    }

    pub fn hide(&self) {
        self.window.set_visible(false);
    }
}
