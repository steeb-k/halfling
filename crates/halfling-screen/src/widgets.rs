//! The smaller pieces.

use std::path::{Path, PathBuf};
use std::time::Duration;

use adw::prelude::*;
use gtk::{gdk, glib};
use halfling_config::{ColorScheme, Config};

use crate::accent::AccentStyle;

const AVATAR: i32 = 96;

/// Follows the configured color scheme and font. `window` is the CSS class of
/// the screen's windows.
pub fn style(config: &Config, window: &str) {
    let scheme = match config.appearance.color_scheme {
        ColorScheme::System => adw::ColorScheme::Default,
        ColorScheme::Light => adw::ColorScheme::ForceLight,
        ColorScheme::Dark => adw::ColorScheme::ForceDark,
    };
    adw::StyleManager::default().set_color_scheme(scheme);
    let Some(display) = gdk::Display::default() else {
        return;
    };
    // The config check keeps quotes and backslashes out of the name.
    let font = &config.appearance.font;
    let css = format!(
        "window.{window} {{ font-family: \"{font}\"; }}\n{}",
        include_str!("style.css"),
    );
    let provider = gtk::CssProvider::new();
    provider.load_from_string(&css);
    gtk::style_context_add_provider_for_display(
        &display,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    let accent = gtk::CssProvider::new();
    gtk::style_context_add_provider_for_display(
        &display,
        &accent,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    AccentStyle::new(accent).set(Some(config.appearance.accent));
}

/// The date and the large time.
pub struct Clock {
    pub date: gtk::Label,
    pub time: gtk::Label,
}

impl Clock {
    pub fn new() -> Self {
        let date = gtk::Label::new(None);
        date.add_css_class("title-2");
        let time = gtk::Label::new(None);
        time.add_css_class("halfling-clock-time");
        Self { date, time }
    }

    /// Shows the time now; `time_format` is strftime's.
    pub fn tick(&self, time_format: &str) {
        let now = chrono::Local::now();
        let date = now.format("%A, %B %-d").to_string();
        let time = now.format(time_format).to_string();
        if self.date.text() != date {
            self.date.set_text(&date);
        }
        if self.time.text() != time {
            self.time.set_text(&time);
        }
    }
}

impl Default for Clock {
    fn default() -> Self {
        Self::new()
    }
}

/// Where AccountsService or the home directory has a picture of the user.
pub fn user_pictures(name: &str, home: &Path) -> Vec<PathBuf> {
    vec![
        Path::new("/var/lib/AccountsService/icons").join(name),
        home.join(".face"),
    ]
}

/// The first of `paths` that is a picture of a reasonable size.
pub fn picture(paths: &[PathBuf]) -> Option<gdk::Texture> {
    paths.iter().find_map(|path| {
        let small = std::fs::metadata(path)
            .is_ok_and(|found| found.is_file() && found.len() < 4 * 1024 * 1024);
        small
            .then(|| gdk::Texture::from_filename(path).ok())
            .flatten()
    })
}

/// The picture, or initials. Its name is beside it, so a screen reader skips it.
pub fn avatar(name: &str, picture: Option<&gdk::Texture>) -> adw::Avatar {
    let avatar = adw::Avatar::new(AVATAR, Some(name), true);
    avatar.set_custom_image(picture);
    avatar.set_accessible_role(gtk::AccessibleRole::Presentation);
    avatar
}

/// Whether a key pressed while only the clock shows does no more than bring up
/// the rest: one that people tap to wake a screen. Any other is typed.
pub fn only_wakes(key: gdk::Key) -> bool {
    use gdk::Key;
    matches!(
        key,
        Key::space | Key::Return | Key::KP_Enter | Key::ISO_Enter | Key::Tab | Key::Escape
    )
}

pub fn status_label() -> gtk::Label {
    gtk::Label::builder()
        .halign(gtk::Align::Center)
        .wrap(true)
        .max_width_chars(48)
        .justify(gtk::Justification::Center)
        .accessible_role(gtk::AccessibleRole::Status)
        .build()
}

/// Says `text` in a [`status_label`]. A low screen scrolls, and the line may be
/// below its edge: something new there is brought into view.
pub fn show_status(label: &gtk::Label, text: &str) {
    if label.text() == text {
        return;
    }
    label.set_text(text);
    if text.is_empty() {
        return;
    }
    let label = label.downgrade();
    // Once the new text has its place.
    glib::idle_add_local_once(move || {
        if let Some(label) = label.upgrade()
            && let Some(page) = label.ancestor(gtk::Viewport::static_type())
            && let Ok(page) = page.downcast::<gtk::Viewport>()
        {
            page.scroll_to(&label, None);
        }
    });
}

pub fn caps_lock_warning() -> gtk::Label {
    let caps = gtk::Label::new(Some("Caps Lock is on"));
    caps.add_css_class("warning");
    caps.set_visible(false);
    caps
}

pub fn shake(widget: &impl IsA<gtk::Widget>) {
    let widget: gtk::Widget = widget.clone().upcast();
    widget.remove_css_class("shake");
    // Added again on a later turn, so that the animation restarts.
    glib::idle_add_local_once({
        let widget = widget.clone();
        move || widget.add_css_class("shake")
    });
    glib::timeout_add_local_once(Duration::from_millis(600), move || {
        widget.remove_css_class("shake");
    });
}

/// Calls `on_change` now and whenever Caps Lock or the layout changes, with the
/// layout's name only when there is more than one.
pub fn watch_keyboard(on_change: impl Fn(bool, Option<String>) + Clone + 'static) {
    let Some(keyboard) = gdk::Display::default()
        .and_then(|display| display.default_seat())
        .and_then(|seat| seat.keyboard())
    else {
        return;
    };
    let read = move |keyboard: &gdk::Device| {
        let names = keyboard.layout_names();
        let layout = (names.len() > 1)
            .then(|| usize::try_from(keyboard.active_layout_index()).ok())
            .flatten()
            .and_then(|at| names.get(at))
            .map(|name| name.to_string());
        on_change(keyboard.is_caps_locked(), layout);
    };
    read(&keyboard);
    for property in ["caps-lock-state", "active-layout-index", "layout-names"] {
        let read = read.clone();
        keyboard.connect_notify_local(Some(property), move |keyboard, _| read(keyboard));
    }
}
