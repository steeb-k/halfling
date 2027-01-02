//! The built-in stylesheet and the user's.

use std::path::PathBuf;

use gtk::gdk;
use halfling_screen::accent::AccentStyle;

const BUILT_IN: &str = include_str!("style.css");

pub struct Styles {
    built_in: gtk::CssProvider,
    outline: gtk::CssProvider,
    user: gtk::CssProvider,
    accent: AccentStyle,
    user_path: Option<PathBuf>,
}

/// What fits in the margin around the panels' cards.
const WIDEST: u32 = 6;

/// With niri's ring, or else its border. With neither there is still one here.
fn outline(layout: &halfling_config::niri::Layout) -> String {
    let (ring, border) = (&layout.focus_ring, &layout.border);
    let (width, color) = if ring.enabled {
        (ring.width, layout.focused_color.as_str())
    } else if border.enabled {
        (border.width, layout.focused_color.as_str())
    } else {
        (2, "")
    };
    // niri and GTK do not write every color the same.
    let color = gdk::RGBA::parse(color).map_or("var(--accent-bg-color)".into(), |c| c.to_string());
    let width = width.min(WIDEST);
    format!(
        ".halfling-quick-settings .qs-card, .halfling-notification-center .nc-content, \
         .halfling-launcher .launcher-content {{ \
         box-shadow: 0 0 0 {width}px {color}, 0 1px 5px {width}px rgb(0 0 0 / 15%); }}\n"
    )
}

impl Styles {
    pub fn new(user_path: Option<PathBuf>) -> Self {
        let accent = gtk::CssProvider::new();
        let styles = Self {
            built_in: gtk::CssProvider::new(),
            outline: gtk::CssProvider::new(),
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
                &styles.outline,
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

    /// The control panel, the clock's and the launcher's get the focused window's outline, to
    /// stand out from windows of their own gray.
    pub fn set_outline(&self, layout: &halfling_config::niri::Layout) {
        self.outline.load_from_string(&outline(layout));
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

#[cfg(test)]
mod tests {
    use halfling_config::niri::Layout;

    use super::outline;

    #[test]
    fn panels_have_the_focused_windows_outline() {
        let mut layout = Layout {
            focused_color: "#102030".into(),
            ..Layout::default()
        };
        layout.focus_ring.width = 3;
        assert!(outline(&layout).contains("0 0 0 3px rgb(16,32,48),"));
        assert!(outline(&layout).contains(".halfling-launcher .launcher-content"));
        layout.focus_ring.enabled = false;
        layout.border.enabled = true;
        layout.border.width = 50;
        layout.focused_color = "red; }".into();
        assert!(outline(&layout).contains("0 0 0 6px var(--accent-bg-color),"));
    }
}
