//! The title of the output's focused window.

use gtk::pango::EllipsizeMode;
use gtk::prelude::*;
use halfling_niri::OutputState;

use super::BarModule;

/// Longer titles are cut off even if the bar has room.
const MAX_CHARS: i32 = 60;

pub struct WindowTitle {
    label: gtk::Label,
}

impl WindowTitle {
    pub fn new() -> Self {
        let label = gtk::Label::new(None);
        label.add_css_class("window-title");
        label.set_ellipsize(EllipsizeMode::End);
        label.set_max_width_chars(MAX_CHARS);
        label.set_single_line_mode(true);
        Self { label }
    }
}

impl BarModule for WindowTitle {
    fn widget(&self) -> gtk::Widget {
        self.label.clone().upcast()
    }

    fn update(&mut self, state: &OutputState) {
        let title = state.window_title.as_deref().unwrap_or_default();
        self.label.set_text(&title.replace(['\n', '\r'], " "));
    }
}
