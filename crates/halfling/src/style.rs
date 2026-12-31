//! The built-in stylesheet and the user's.

use std::path::PathBuf;

use gtk::gdk;
use halfling_screen::accent::AccentStyle;

const BUILT_IN: &str = include_str!("style.css");

pub struct Styles {
    built_in: gtk::CssProvider,
    user: gtk::CssProvider,
    accent: AccentStyle,
    user_path: Option<PathBuf>,
}

impl Styles {
    pub fn new(user_path: Option<PathBuf>) -> Self {
        let accent = gtk::CssProvider::new();
        let styles = Self {
            built_in: gtk::CssProvider::new(),
            user: gtk::CssProvider::new(),
            accent: AccentStyle::new(accent.clone()),
            user_path,
        };
        styles.user.connect_parsing_error(|_, section, error| {
            log::warn!("style.css {}: {error}", section.to_str());
        });
        if let Some(display) = gdk::Display::default() {
            gtk::style_context_add_provider_for_display(
                &display,
                &styles.built_in,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
            gtk::style_context_add_provider_for_display(
                &display,
                &accent,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
            gtk::style_context_add_provider_for_display(
                &display,
                &styles.user,
                gtk::STYLE_PROVIDER_PRIORITY_USER,
            );
        }
        styles.reload_user();
        styles
    }

    /// Regenerates the built-in stylesheet for a font. The name has already
    /// been checked to be safe inside quotes.
    pub fn set_font(&self, font: &str) {
        let css = format!(
            "{BUILT_IN}\nwindow.halfling-bar, window.halfling-osd, window.halfling-quick-settings, window.halfling-notifications, window.halfling-notification-center, window.halfling-launcher, window.halfling-clipboard, window.halfling-wallpapers, window.halfling-rule-pick, window.halfling-rule-windows, window.halfling-bar popover, tooltip {{ font-family: \"{font}\"; }}\n"
        );
        self.built_in.load_from_string(&css);
    }

    pub fn set_accent(&self, accent: halfling_config::Accent) {
        self.accent.set(Some(accent));
    }

    pub fn reload_user(&self) {
        match &self.user_path {
            Some(path) if path.is_file() => self.user.load_from_path(path),
            _ => self.user.load_from_string(""),
        }
    }
}
