//! How the clock reads, chosen with switches. The formats the bar needs are
//! built from the choices. A format written by hand in the config file that no
//! combination makes is left alone, and said to be custom.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use halfling_config::Clock;
use halfling_config::edit::{Edit, Scalar};

use crate::store::Store;

pub const KEYS: [&[&str]; 2] = [
    &["bar", "clock", "format"],
    &["bar", "clock", "format_vertical"],
];

/// What the clock shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Parts {
    pub hours24: bool,
    pub seconds: bool,
    pub date: bool,
    pub weekday: bool,
}

impl Parts {
    /// What a new config has.
    pub const DEFAULT: Self = Self {
        hours24: true,
        seconds: false,
        date: true,
        weekday: false,
    };

    /// The formats for a horizontal bar and for one on a side. A bar on a
    /// side is narrow, so it shows the time alone, a number to a line.
    pub fn formats(self) -> (String, String) {
        let mut time = String::from(if self.hours24 { "%H:%M" } else { "%-I:%M" });
        let mut lines = String::from(if self.hours24 { "%H%n%M" } else { "%-I%n%M" });
        if self.seconds {
            time.push_str(":%S");
            lines.push_str("%n%S");
        }
        if !self.hours24 {
            time.push_str(" %p");
            lines.push_str("%n%p");
        }
        let day = match (self.weekday, self.date) {
            (true, true) => "%a %b %-d",
            (true, false) => "%a",
            (false, true) => "%b %-d",
            (false, false) => "",
        };
        let horizontal = if day.is_empty() {
            time
        } else {
            format!("{day}  {time}")
        };
        (horizontal, lines)
    }

    /// The choices that make exactly these formats, if there are any.
    pub fn read(horizontal: &str, vertical: &str) -> Option<Self> {
        (0..16u8)
            .map(|bits| Self {
                hours24: bits & 1 != 0,
                seconds: bits & 2 != 0,
                date: bits & 4 != 0,
                weekday: bits & 8 != 0,
            })
            .find(|parts| parts.formats() == (horizontal.to_owned(), vertical.to_owned()))
    }
}

/// The rows: four switches, and where the formats are not from them, a row
/// that says so and puts them right.
pub struct ClockFormat {
    store: Rc<Store>,
    written: Rc<dyn Fn()>,
    group: adw::PreferencesGroup,
    hours24: adw::SwitchRow,
    seconds: adw::SwitchRow,
    date: adw::SwitchRow,
    weekday: adw::SwitchRow,
    custom: adw::ActionRow,
    /// What the group says when nothing is wrong.
    note: Option<gtk::glib::GString>,
    /// The rows are being brought up to date; that is not the user changing
    /// them.
    syncing: Cell<bool>,
}

impl ClockFormat {
    /// Adds its rows to `group`.
    pub fn new(
        store: &Rc<Store>,
        written: Rc<dyn Fn()>,
        group: &adw::PreferencesGroup,
    ) -> Rc<Self> {
        let switch = |title: &str| {
            let row = adw::SwitchRow::new();
            row.set_title(title);
            group.add(&row);
            row
        };
        let hours24 = switch("24-hour time");
        let seconds = switch("Show seconds");
        let date = switch("Show the date");
        let weekday = switch("Show the weekday");
        let custom = adw::ActionRow::new();
        custom.set_title("Custom format");
        custom.set_subtitle("Written in the config file");
        let reset = gtk::Button::with_label("Reset");
        reset.set_valign(gtk::Align::Center);
        crate::bind::named(&reset, "Reset the clock format");
        custom.add_suffix(&reset);
        group.add(&custom);
        let format = Rc::new(Self {
            store: store.clone(),
            written,
            group: group.clone(),
            hours24,
            seconds,
            date,
            weekday,
            custom,
            note: group.description(),
            syncing: Cell::new(true),
        });
        for row in format.switches() {
            let weak = Rc::downgrade(&format);
            row.connect_active_notify(move |_| {
                if let Some(format) = weak.upgrade()
                    && !format.syncing.get()
                {
                    format.choose(format.chosen());
                }
            });
        }
        let weak = Rc::downgrade(&format);
        reset.connect_clicked(move |_| {
            if let Some(format) = weak.upgrade() {
                format.choose(Parts::DEFAULT);
            }
        });
        format.show();
        format
    }

    fn switches(&self) -> [&adw::SwitchRow; 4] {
        [&self.hours24, &self.seconds, &self.date, &self.weekday]
    }

    fn chosen(&self) -> Parts {
        Parts {
            hours24: self.hours24.is_active(),
            seconds: self.seconds.is_active(),
            date: self.date.is_active(),
            weekday: self.weekday.is_active(),
        }
    }

    fn choose(&self, parts: Parts) {
        let (horizontal, vertical) = parts.formats();
        let edits = [horizontal, vertical]
            .into_iter()
            .zip(KEYS)
            .map(|(format, key)| Edit::set(key.iter().copied(), Scalar::Text(format)))
            .collect::<Vec<_>>();
        match self.store.change(&edits) {
            Ok(()) => {
                self.group.set_description(self.note.as_deref());
                (self.written)();
            }
            Err(error) => self.group.set_description(Some(&error)),
        }
        self.show();
    }

    pub fn show(&self) {
        let loaded = self.store.loaded();
        let Clock {
            format,
            format_vertical,
            ..
        } = &loaded.config.bar.clock;
        let parts = Parts::read(format, format_vertical);
        self.syncing.set(true);
        if let Some(parts) = parts {
            self.hours24.set_active(parts.hours24);
            self.seconds.set_active(parts.seconds);
            self.date.set_active(parts.date);
            self.weekday.set_active(parts.weekday);
        }
        // The switches would say what they do not know.
        for row in self.switches() {
            row.set_sensitive(parts.is_some());
        }
        self.custom.set_visible(parts.is_none());
        self.syncing.set(false);
    }
}

#[cfg(test)]
mod tests {
    use halfling_config::{Clock, strftime};

    use super::*;

    #[test]
    fn the_default_clock_is_the_default_choices() {
        let clock = Clock::default();
        assert_eq!(
            Parts::read(&clock.format, &clock.format_vertical),
            Some(Parts::DEFAULT)
        );
        assert_eq!(
            Parts::DEFAULT.formats(),
            (clock.format, clock.format_vertical)
        );
    }

    #[test]
    fn every_combination_reads_back_and_is_a_valid_format() {
        let mut seen = Vec::new();
        for bits in 0..16u8 {
            let parts = Parts {
                hours24: bits & 1 != 0,
                seconds: bits & 2 != 0,
                date: bits & 4 != 0,
                weekday: bits & 8 != 0,
            };
            let (horizontal, vertical) = parts.formats();
            assert!(strftime::is_valid(&horizontal), "{horizontal}");
            assert!(strftime::is_valid(&vertical), "{vertical}");
            assert_eq!(Parts::read(&horizontal, &vertical), Some(parts));
            assert_eq!(strftime::shows_seconds(&horizontal), parts.seconds);
            assert_eq!(strftime::has_half_days(&horizontal), !parts.hours24);
            assert!(!seen.contains(&(horizontal.clone(), vertical.clone())));
            seen.push((horizontal, vertical));
        }
    }

    #[test]
    fn some_formats_are_as_they_read() {
        let parts = Parts {
            hours24: false,
            seconds: true,
            date: true,
            weekday: true,
        };
        assert_eq!(parts.formats().0, "%a %b %-d  %-I:%M:%S %p");
        assert_eq!(parts.formats().1, "%-I%n%M%n%S%n%p");
        let plain = Parts {
            date: false,
            ..Parts::DEFAULT
        };
        assert_eq!(plain.formats().0, "%H:%M");
    }

    #[test]
    fn a_format_written_by_hand_is_custom() {
        assert_eq!(Parts::read("%A %H:%M", "%H%n%M"), None);
        // Half of a pair does not do.
        assert_eq!(Parts::read("%b %-d  %H:%M", "%H:%M"), None);
    }
}
