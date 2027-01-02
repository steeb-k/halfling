//! The popup over the bottom of the focused output that answers a volume or
//! brightness key.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gtk::accessible::Property;
use gtk::glib;
use gtk::prelude::*;
use halfling_services::{audio, brightness};

use crate::layer::{self, Edge, KeyboardMode, Layer, Zone};

const NAMESPACE: &str = "halfling-osd";
/// From the bottom of the screen, in logical pixels.
const MARGIN: i32 = 64;

/// What the popup shows.
#[derive(Debug, Clone, PartialEq)]
pub struct Content {
    pub icon: &'static str,
    /// 0 to 1.
    pub fraction: f64,
    /// For screen readers.
    pub label: String,
    /// Louder than the device means to be: shown in red.
    pub loud: bool,
}

/// `max` is `audio.max`.
pub fn volume(state: &audio::State, max: u32) -> Content {
    let (icon, fraction, label) = audio::popup(state, max);
    Content {
        icon,
        fraction,
        label,
        loud: audio::is_loud(state),
    }
}

pub fn brightness(state: &brightness::State) -> Content {
    Content {
        icon: "display-brightness-symbolic",
        fraction: state.level.clamp(0.0, 1.0),
        label: format!("Brightness {}%", (state.level * 100.0).round()),
        loud: false,
    }
}

struct Surface {
    window: gtk::Window,
    icon: gtk::Image,
    level: gtk::ProgressBar,
}

impl Surface {
    fn new() -> Self {
        // No zone of its own, and clear of other people's.
        let window = layer::window(NAMESPACE, Layer::Overlay, KeyboardMode::None, Zone::Clear);
        window.add_css_class("halfling-osd");
        window.set_title(Some("halfling popup"));
        layer::anchor(&window, &[Edge::Bottom]);
        // The layer surface's margin, not the widget's.
        layer::margin(&window, &[Edge::Bottom], MARGIN);

        let icon = gtk::Image::new();
        icon.set_pixel_size(24);
        let level = gtk::ProgressBar::new();
        level.set_valign(gtk::Align::Center);
        level.set_hexpand(true);

        let content = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        content.add_css_class("osd-content");
        content.set_width_request(260);
        content.append(&icon);
        content.append(&level);
        window.set_child(Some(&content));
        window.set_application(Some(&relm4::main_application()));

        Self {
            window,
            icon,
            level,
        }
    }
}

#[derive(Default)]
pub struct Osd {
    /// Made at the first use, then kept.
    surface: Option<Surface>,
    /// Hides the popup; restarted by every use.
    timer: Rc<RefCell<Option<glib::SourceId>>>,
}

impl Osd {
    pub fn show(&mut self, content: &Content, timeout: Duration) {
        self.stop_timer();
        let surface = self.surface.get_or_insert_with(Surface::new);
        surface.icon.set_icon_name(Some(content.icon));
        surface.level.set_fraction(content.fraction);
        if content.loud {
            surface.level.add_css_class("loud");
        } else {
            surface.level.remove_css_class("loud");
        }
        surface
            .level
            .update_property(&[Property::Label(&content.label)]);
        // No monitor is set, so niri puts a newly shown one on the focused
        // output.
        surface.window.present();

        let window = surface.window.clone();
        let timer = self.timer.clone();
        let source = glib::timeout_add_local_once(timeout, move || {
            // The source is gone once this runs, and must not be removed.
            timer.borrow_mut().take();
            window.set_visible(false);
        });
        self.timer.replace(Some(source));
    }

    pub fn hide(&mut self) {
        self.stop_timer();
        if let Some(surface) = &self.surface {
            surface.window.set_visible(false);
        }
    }

    fn stop_timer(&mut self) {
        if let Some(source) = self.timer.borrow_mut().take() {
            source.remove();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn muted_is_an_empty_bar() {
        let mut state = audio::State {
            available: true,
            volume: 0.5,
            ..Default::default()
        };
        assert_eq!(volume(&state, 100).fraction, 0.5);
        assert_eq!(volume(&state, 150).fraction, 0.5 / 1.5);
        state.muted = true;
        let shown = volume(&state, 100);
        assert_eq!(
            (shown.icon, shown.fraction),
            ("audio-volume-muted-symbolic", 0.0)
        );
    }

    #[test]
    fn brightness_is_its_level() {
        let state = brightness::State {
            available: true,
            level: 0.25,
            device: None,
        };
        let shown = brightness(&state);
        assert_eq!(shown.fraction, 0.25);
        assert_eq!(shown.label, "Brightness 25%");
    }
}
