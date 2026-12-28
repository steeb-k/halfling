//! The popup over the bottom of the focused output that answers a volume or
//! brightness key.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use astal4::prelude::WindowExt as _;
use gtk::accessible::Property;
use gtk::glib;
use gtk::prelude::*;
use halfling_services::{audio, brightness};

use crate::bar::status::volume_icon;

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
}

/// `max` is `audio.max`: with room above 100% the bar covers that too.
pub fn volume(state: &audio::State, max: u32) -> Content {
    let percent = (state.volume * 100.0).round();
    let full = (f64::from(max) / 100.0).max(1.0);
    Content {
        icon: volume_icon(state.volume, state.muted),
        fraction: if state.muted {
            0.0
        } else {
            (state.volume / full).clamp(0.0, 1.0)
        },
        label: if state.muted {
            "Volume muted".into()
        } else {
            format!("Volume {percent}%")
        },
    }
}

pub fn brightness(state: &brightness::State) -> Content {
    Content {
        icon: "display-brightness-symbolic",
        fraction: state.level.clamp(0.0, 1.0),
        label: format!("Brightness {}%", (state.level * 100.0).round()),
    }
}

struct Surface {
    window: astal4::Window,
    icon: gtk::Image,
    level: gtk::ProgressBar,
}

impl Surface {
    fn new() -> Self {
        let window = astal4::Window::builder().namespace(NAMESPACE).build();
        window.add_css_class("halfling-osd");
        window.set_title(Some("halfling popup"));
        window.set_layer(astal4::Layer::Overlay);
        window.set_keymode(astal4::Keymode::None);
        // No zone of its own, and clear of other people's.
        window.set_exclusivity(astal4::Exclusivity::Normal);
        window.set_anchor(astal4::WindowAnchor::BOTTOM);
        // The layer surface's margin, not the widget's.
        astal4::prelude::WindowExt::set_margin_bottom(&window, MARGIN);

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
