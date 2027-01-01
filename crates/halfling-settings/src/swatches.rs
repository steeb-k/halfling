//! The accent color as a row of swatches, one for each named accent and one for
//! a color of one's own: a radio group, and the read-only swatch other pages
//! show.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, glib};
use halfling_config::Accent;
use halfling_config::accent::NAMED;

use crate::bind::named;

/// The named accents, and the custom one after them.
pub const COUNT: usize = NAMED.len() + 1;
const CUSTOM: usize = NAMED.len();

/// Which swatch stands for `accent`.
pub fn selected(accent: Accent) -> usize {
    match accent {
        Accent::Named(at) => at.min(CUSTOM - 1),
        Accent::Custom(_) => CUSTOM,
    }
}

/// Where a key takes the keyboard from the swatch `at`, as in a radio group:
/// it goes round at both ends. `None` for a key that does not move it.
pub fn step(at: usize, key: gdk::Key) -> Option<usize> {
    Some(match key {
        gdk::Key::Left | gdk::Key::Up => (at + COUNT - 1) % COUNT,
        gdk::Key::Right | gdk::Key::Down => (at + 1) % COUNT,
        gdk::Key::Home => 0,
        gdk::Key::End => COUNT - 1,
        _ => return None,
    })
}

/// A color from the chooser, as the config writes it. Alpha is dropped.
pub fn custom_text(red: f32, green: f32, blue: f32) -> String {
    let byte = |part: f32| (part.clamp(0.0, 1.0) * 255.0).round() as u8;
    Accent::Custom([byte(red), byte(green), byte(blue)]).text()
}

/// What a swatch is called.
fn title(accent: Accent) -> String {
    match accent {
        Accent::Named(_) => {
            let name = accent.text();
            let mut letters = name.chars();
            letters
                .next()
                .map(|first| first.to_uppercase().chain(letters).collect())
                .unwrap_or_default()
        }
        Accent::Custom(_) => format!("Custom color {}", accent.hex()),
    }
}

fn fill(class: &str, accent: Accent) -> String {
    format!(
        ".accent-swatch.{class} {{ background: {}; color: {}; }}\n",
        accent.hex(),
        accent.foreground()
    )
}

/// The swatches' looks, for the window's style sheet. The ring of the chosen
/// one and that of the keyboard's are told apart by their distance.
pub fn css() -> String {
    let mut css = String::from(
        ".accent-swatch { min-width: 44px; min-height: 44px; padding: 0; \
         border-radius: 50%; box-shadow: inset 0 0 0 1px alpha(currentColor, 0.2); }\n\
         .accent-swatch.chosen { box-shadow: inset 0 0 0 3px var(--window-bg-color), \
         0 0 0 2px var(--window-fg-color); }\n\
         .accent-swatch:focus-visible { outline: 2px solid var(--accent-color); \
         outline-offset: 5px; }\n",
    );
    for (at, (name, _)) in NAMED.iter().enumerate() {
        css.push_str(&fill(&format!("accent-{name}"), Accent::Named(at)));
    }
    css
}

/// The fill of a swatch showing a color of one's own, kept in a style sheet of
/// that swatch's.
struct Own(gtk::CssProvider, &'static str);

impl Own {
    fn new(class: &'static str) -> Self {
        let provider = gtk::CssProvider::new();
        if let Some(display) = gdk::Display::default() {
            gtk::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
            );
        }
        Self(provider, class)
    }

    fn show(&self, accent: Option<Accent>) {
        self.0
            .load_from_string(&accent.map(|a| fill(self.1, a)).unwrap_or_default());
    }
}

/// A round swatch that only shows the accent, on another page.
pub struct Shown {
    pub widget: gtk::Box,
    own: Own,
    class: RefCell<String>,
}

impl Shown {
    pub fn new() -> Self {
        let widget = gtk::Box::builder()
            .accessible_role(gtk::AccessibleRole::Img)
            .valign(gtk::Align::Center)
            .css_classes(["accent-swatch"])
            .build();
        Self {
            widget,
            own: Own::new("accent-shown"),
            class: RefCell::default(),
        }
    }

    pub fn show(&self, accent: Accent) {
        let class = match accent {
            Accent::Named(_) => format!("accent-{}", accent.text()),
            Accent::Custom(_) => "accent-shown".into(),
        };
        self.own
            .show(matches!(accent, Accent::Custom(_)).then_some(accent));
        let before = self.class.replace(class.clone());
        if !before.is_empty() {
            self.widget.remove_css_class(&before);
        }
        self.widget.add_css_class(&class);
        let name = title(accent);
        self.widget.set_tooltip_text(Some(&name));
        named(&self.widget, &name);
    }
}

struct Swatch {
    button: gtk::Button,
    icon: gtk::Image,
}

struct Inner {
    swatches: Vec<Swatch>,
    accent: Cell<Accent>,
    own: Own,
}

impl Inner {
    fn show(&self, accent: Accent) {
        self.accent.set(accent);
        let chosen = selected(accent);
        let custom = matches!(accent, Accent::Custom(_));
        self.own.show(custom.then_some(accent));
        for (at, swatch) in self.swatches.iter().enumerate() {
            let is = at == chosen;
            if is {
                swatch.button.add_css_class("chosen");
            } else {
                swatch.button.remove_css_class("chosen");
            }
            swatch
                .button
                .update_state(&[gtk::accessible::State::Checked(if is {
                    gtk::AccessibleTristate::True
                } else {
                    gtk::AccessibleTristate::False
                })]);
            swatch.icon.set_visible(is || at == CUSTOM);
        }
        let own = &self.swatches[CUSTOM];
        own.icon.set_icon_name(Some(if custom {
            "object-select-symbolic"
        } else {
            "list-add-symbolic"
        }));
        let name = if custom {
            title(accent)
        } else {
            "Custom color".into()
        };
        own.button.set_tooltip_text(Some(&name));
        named(&own.button, &name);
        // One stop for Tab: the chosen swatch, unless the keyboard is inside.
        if !self.swatches.iter().any(|s| s.button.has_focus()) {
            self.stop_at(chosen);
        }
    }

    fn stop_at(&self, at: usize) {
        for (other, swatch) in self.swatches.iter().enumerate() {
            swatch.button.set_focusable(other == at);
        }
    }
}

/// The row of swatches. `chosen` gets the accent taken, as the config writes it.
#[derive(Clone)]
pub struct Swatches {
    pub widget: adw::WrapBox,
    inner: Rc<Inner>,
}

impl Swatches {
    pub fn new(label: &str) -> Self {
        let widget = adw::WrapBox::builder()
            .accessible_role(gtk::AccessibleRole::RadioGroup)
            .child_spacing(12)
            .line_spacing(12)
            .build();
        named(&widget, label);
        let swatches: Vec<Swatch> = (0..COUNT)
            .map(|at| {
                let icon = gtk::Image::from_icon_name("object-select-symbolic");
                let button = gtk::Button::builder()
                    .accessible_role(gtk::AccessibleRole::Radio)
                    .child(&icon)
                    .focus_on_click(false)
                    .halign(gtk::Align::Center)
                    .valign(gtk::Align::Center)
                    .css_classes(["accent-swatch"])
                    .build();
                if at < CUSTOM {
                    let accent = Accent::Named(at);
                    button.add_css_class(&format!("accent-{}", accent.text()));
                    button.set_tooltip_text(Some(&title(accent)));
                    named(&button, &title(accent));
                } else {
                    button.add_css_class("accent-own");
                }
                widget.append(&button);
                Swatch { button, icon }
            })
            .collect();
        let inner = Rc::new(Inner {
            swatches,
            accent: Cell::default(),
            own: Own::new("accent-own"),
        });
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&inner);
        keys.connect_key_pressed(move |_, key, _, modifiers| {
            let modified = modifiers.intersects(
                gdk::ModifierType::CONTROL_MASK
                    | gdk::ModifierType::ALT_MASK
                    | gdk::ModifierType::SUPER_MASK,
            );
            let Some(inner) = weak.upgrade().filter(|_| !modified) else {
                return glib::Propagation::Proceed;
            };
            let Some(at) = inner.swatches.iter().position(|s| s.button.has_focus()) else {
                return glib::Propagation::Proceed;
            };
            let Some(to) = step(at, key) else {
                return glib::Propagation::Proceed;
            };
            // Made focusable before it is left, or there is nowhere to go.
            inner.swatches[to].button.set_focusable(true);
            inner.swatches[to].button.grab_focus();
            inner.stop_at(to);
            glib::Propagation::Stop
        });
        widget.add_controller(keys);
        Self { widget, inner }
    }

    pub fn show(&self, accent: Accent) {
        self.inner.show(accent);
    }

    pub fn connect_chosen(&self, chosen: impl Fn(&str) + 'static) {
        let chosen = Rc::new(chosen);
        for (at, swatch) in self.inner.swatches.iter().enumerate() {
            let chosen = chosen.clone();
            let inner = Rc::downgrade(&self.inner);
            swatch.button.connect_clicked(move |button| {
                let Some(inner) = inner.upgrade() else { return };
                if at < CUSTOM {
                    return chosen(&Accent::Named(at).text());
                }
                choose_own(button, inner.accent.get(), chosen.clone());
            });
        }
    }
}

/// GTK's own color chooser, without alpha. Canceling it changes nothing.
fn choose_own(from: &gtk::Button, current: Accent, chosen: Rc<impl Fn(&str) + 'static>) {
    let dialog = gtk::ColorDialog::builder()
        .title("Custom accent color")
        .modal(true)
        .with_alpha(false)
        .build();
    let initial = gdk::RGBA::parse(current.hex()).ok();
    let window = from.root().and_downcast::<gtk::Window>();
    dialog.choose_rgba(
        window.as_ref(),
        initial.as_ref(),
        gtk::gio::Cancellable::NONE,
        move |result| match result {
            Ok(color) => chosen(&custom_text(color.red(), color.green(), color.blue())),
            Err(error) => log::debug!("no color chosen: {error}"),
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_swatch_stands_for_each_accent() {
        assert_eq!(COUNT, 11);
        assert_eq!(selected(Accent::default()), 0);
        for (at, (name, _)) in NAMED.iter().enumerate() {
            assert_eq!(selected(Accent::parse(name).unwrap()), at);
        }
        assert_eq!(selected(Accent::Custom([1, 2, 3])), CUSTOM);
        assert_eq!(title(Accent::default()), "Amber");
        assert_eq!(title(Accent::Custom([1, 2, 3])), "Custom color #010203");
    }

    #[test]
    fn a_chosen_color_is_written_as_hex_and_read_back() {
        let text = custom_text(1.0, 128.0 / 255.0, 0.0);
        assert_eq!(text, "#ff8000");
        assert_eq!(Accent::parse(&text), Ok(Accent::Custom([255, 128, 0])));
        assert_eq!(custom_text(-1.0, 2.0, 0.5), "#00ff80");
    }

    #[test]
    fn arrows_go_round_the_row() {
        assert_eq!(step(0, gdk::Key::Right), Some(1));
        assert_eq!(step(0, gdk::Key::Left), Some(CUSTOM));
        assert_eq!(step(CUSTOM, gdk::Key::Down), Some(0));
        assert_eq!(step(3, gdk::Key::Up), Some(2));
        assert_eq!(step(3, gdk::Key::Home), Some(0));
        assert_eq!(step(3, gdk::Key::End), Some(CUSTOM));
        // Space and Enter are the button's own, Tab the window's.
        for key in [gdk::Key::space, gdk::Key::Return, gdk::Key::Tab] {
            assert_eq!(step(3, key), None);
        }
    }
}
