//! The accent's style sheet, loaded again when the style turns dark or light:
//! a light accent is another shade where it stands on the window.

use std::cell::Cell;
use std::rc::Rc;

use halfling_config::Accent;

#[derive(Clone)]
pub struct AccentStyle {
    provider: gtk::CssProvider,
    accent: Rc<Cell<Option<Accent>>>,
}

impl AccentStyle {
    /// Fills `provider`, which the caller has added where it wants it. Needs
    /// GTK to be up.
    pub fn new(provider: gtk::CssProvider) -> Self {
        let style = Self {
            provider,
            accent: Rc::default(),
        };
        let follow = style.clone();
        adw::StyleManager::default().connect_dark_notify(move |_| follow.load());
        style
    }

    /// `None` leaves the accent to the sheets below this one.
    pub fn set(&self, accent: Option<Accent>) {
        self.accent.set(accent);
        self.load();
    }

    fn load(&self) {
        let dark = adw::StyleManager::default().is_dark();
        let css = self.accent.get().map(|accent| accent.css(dark));
        self.provider.load_from_string(&css.unwrap_or_default());
    }
}
