//! The logo on screen, in the accent and the style of the moment. It is drawn
//! from the supplied file at the screen's own pixels, and again only when the
//! accent, the style or the scale changes.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use adw::prelude::*;
use gtk::gdk::gdk_pixbuf::Pixbuf;
use halfling_config::Accent;
use halfling_config::logo::{self, Lockup, Scheme};

use crate::picture::{self, Limits};

const LIMITS: Limits = Limits {
    bytes: 1 << 20,
    side: 4096,
    pixels: 4096 * 4096,
};

/// `svg` drawn `width` pixels wide. Needs no display; `None` if there is no
/// SVG loader.
pub fn rasterize(svg: &str, width: u32) -> Option<Pixbuf> {
    let scale = Box::new(move |across: u32, _, _| f64::from(width) / f64::from(across.max(1)));
    picture::decode(svg.as_bytes(), true, LIMITS, scale)
        .ok()
        .map(|drawn| drawn.pixbuf)
}

/// The height that goes with `width`, in the same units.
pub fn height_for(lockup: Lockup, width: i32) -> i32 {
    let svg = logo::source(lockup, Scheme::OnDark);
    let (across, down) = logo::size(svg).unwrap_or((1.0, 1.0));
    (f64::from(width) * down / across).round() as i32
}

/// What one drawing was made from: the style, the color and the width.
type Key = (bool, [u8; 3], u32);

/// A logo `width` logical pixels wide.
#[derive(Clone)]
pub struct Logo {
    pub widget: gtk::DrawingArea,
    accent: Rc<Cell<Accent>>,
}

impl Logo {
    /// Needs GTK to be up. Named "halfling" to a screen reader.
    pub fn new(lockup: Lockup, width: i32, accent: Accent) -> Self {
        let height = height_for(lockup, width);
        let widget = gtk::DrawingArea::builder()
            .accessible_role(gtk::AccessibleRole::Img)
            .content_width(width)
            .content_height(height)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .build();
        widget.update_property(&[gtk::accessible::Property::Label("halfling")]);
        let accent = Rc::new(Cell::new(accent));
        let drawn: RefCell<HashMap<Key, Pixbuf>> = RefCell::default();
        let shown = accent.clone();
        widget.set_draw_func(move |area, cr, across, _| {
            let scheme = Scheme::of_style(adw::StyleManager::default().is_dark());
            let accent = shown.get();
            let scale = area.scale_factor().max(1);
            let pixels = (across.max(1) * scale) as u32;
            let key = (scheme == Scheme::OnDark, accent.rgb(), pixels);
            let mut drawn = drawn.borrow_mut();
            if !drawn.contains_key(&key) {
                let svg = logo::recolor(logo::source(lockup, scheme), scheme, accent);
                let Some(pixbuf) = svg.ok().and_then(|svg| rasterize(&svg, pixels)) else {
                    return;
                };
                // A few accents tried in settings, no more.
                if drawn.len() >= 8 {
                    drawn.clear();
                }
                drawn.insert(key, pixbuf);
            }
            let pixbuf = &drawn[&key];
            let back = f64::from(across) / f64::from(pixbuf.width().max(1));
            cr.scale(back, back);
            cr.set_source_pixbuf(pixbuf, 0.0, 0.0);
            // Fails only on a broken context, which GTK reports itself.
            let _ = cr.paint();
        });
        let area = widget.downgrade();
        adw::StyleManager::default().connect_dark_notify(move |_| {
            if let Some(area) = area.upgrade() {
                area.queue_draw();
            }
        });
        Self { widget, accent }
    }

    pub fn set_accent(&self, accent: Accent) {
        if self.accent.replace(accent) != accent {
            self.widget.queue_draw();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixels(svg: &str, width: u32) -> Vec<u8> {
        let pixbuf = rasterize(svg, width).expect("an SVG loader");
        pixbuf.read_pixel_bytes().to_vec()
    }

    /// Drawn, the default accent gives the owner's file, pixel for pixel; any
    /// other does not.
    #[test]
    fn the_default_accent_draws_the_owners_file() {
        for lockup in [Lockup::Horizontal, Lockup::Stacked] {
            for scheme in [Scheme::OnDark, Scheme::OnLight] {
                let owner = logo::source(lockup, scheme);
                let same = logo::recolor(owner, scheme, Accent::default()).unwrap();
                assert_eq!(pixels(&same, 484), pixels(owner, 484));
                let blue = Accent::parse("blue").unwrap();
                let other = logo::recolor(owner, scheme, blue).unwrap();
                assert_ne!(pixels(&other, 484), pixels(owner, 484));
            }
        }
    }

    #[test]
    fn it_is_drawn_at_the_width_asked_for() {
        let svg = logo::source(Lockup::Horizontal, Scheme::OnDark);
        let drawn = rasterize(svg, 600).expect("an SVG loader");
        assert_eq!(drawn.width(), 600);
        assert_eq!(height_for(Lockup::Horizontal, 484), 120);
        assert!(height_for(Lockup::Stacked, 96) > 96);
    }
}
