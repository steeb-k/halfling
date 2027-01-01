//! The top right of the lock and login screens: battery, session, power. On a
//! narrow screen it is drawn closer together, and the keyboard layout goes to
//! the bottom left, so that the row stays beside the clock.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;

/// From the screen's top edge.
pub const TOP: i32 = 24;
/// As large as a finger, also in `style.css`.
pub const TARGET: i32 = 44;

/// Below this width, the row at its usual size and what is in the middle would
/// meet.
pub fn is_narrow(width: i32) -> bool {
    width < 960
}

/// Between the row's parts.
pub fn spacing(narrow: bool) -> i32 {
    if narrow { 6 } else { 18 }
}

/// From the screen's right edge.
pub fn side(narrow: bool) -> i32 {
    if narrow { 12 } else { 24 }
}

#[derive(Clone)]
pub struct Corner {
    pub row: gtk::Box,
    /// The bottom left, for the keyboard layout on a narrow screen.
    pub other: gtk::Box,
    layout: gtk::Label,
    narrow: Rc<Cell<bool>>,
}

impl Corner {
    /// The keyboard layout, then `parts`.
    pub fn new(layout: &gtk::Label, parts: &[&gtk::Widget]) -> Self {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, spacing(false));
        row.add_css_class("halfling-corner");
        row.set_halign(gtk::Align::End);
        row.set_valign(gtk::Align::Start);
        row.set_margin_top(TOP);
        row.set_margin_end(side(false));
        row.append(layout);
        for part in parts {
            part.set_valign(gtk::Align::Center);
            row.append(*part);
        }
        // As high with no button in it.
        row.set_height_request(TARGET);
        let other = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        other.set_halign(gtk::Align::Start);
        other.set_valign(gtk::Align::End);
        other.set_margin_start(24);
        other.set_margin_bottom(32);
        Self {
            row,
            other,
            layout: layout.clone(),
            narrow: Rc::default(),
        }
    }

    /// For a screen `width` logical pixels wide.
    pub fn fit(&self, width: i32) {
        let narrow = is_narrow(width);
        if self.narrow.replace(narrow) == narrow {
            return;
        }
        self.row.set_spacing(spacing(narrow));
        self.row.set_margin_end(side(narrow));
        if narrow {
            self.row.remove(&self.layout);
            self.other.append(&self.layout);
        } else {
            self.other.remove(&self.layout);
            self.row.prepend(&self.layout);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::arrangement;

    use super::*;

    /// The clock at its widest and highest: "Wednesday, September 30" over
    /// the 96 px time, measured with the fonts by `screen_mockups`.
    const CLOCK: (i32, i32) = (270, 158);

    /// How wide the row is with these parts in it.
    fn row(width: i32, parts: &[i32]) -> f64 {
        let gaps = spacing(is_narrow(width)) * (parts.len() as i32 - 1);
        f64::from(parts.iter().sum::<i32>() + gaps + side(is_narrow(width)))
    }

    fn clear(one: (f64, f64, f64, f64), other: (f64, f64, f64, f64)) -> bool {
        one.0 + one.2 <= other.0
            || other.0 + other.2 <= one.0
            || one.1 + one.3 <= other.1
            || other.1 + other.3 <= one.1
    }

    #[test]
    fn the_row_keeps_clear_of_the_clock_and_the_login() {
        for screen in [(640, 400), (1280, 800), (1920, 1080)] {
            let narrow = is_narrow(screen.0);
            let battery = 64;
            // The lock screen's: layout, battery, Suspend. The login screen's:
            // layout, session (its name cut to 8 characters when narrow), Power.
            let lock: &[i32] = &[100, battery, TARGET];
            let login: &[i32] = &[100, 240, TARGET];
            let rows = if narrow {
                [row(screen.0, &lock[1..]), row(screen.0, &[112, TARGET])]
            } else {
                [row(screen.0, lock), row(screen.0, login)]
            };
            let at = arrangement(CLOCK, 260, screen);
            for wide in rows {
                let corner = (
                    f64::from(screen.0) - wide,
                    f64::from(TOP),
                    wide,
                    f64::from(TARGET),
                );
                assert!(clear(corner, at.rest), "{screen:?} rest {corner:?} {at:?}");
                assert!(clear(corner, at.open), "{screen:?} open {corner:?} {at:?}");
                // The login's column is 400 wide and starts under the clock.
                let column = (
                    f64::from(screen.0 - 400) / 2.0,
                    f64::from(at.below + 24),
                    400.0,
                    f64::from(screen.1),
                );
                assert!(clear(corner, column), "{screen:?} {corner:?} {column:?}");
            }
        }
    }
}
