//! A month, six weeks tall whatever the month, so that nothing moves.

use std::cell::Cell;
use std::rc::Rc;

use chrono::{Datelike, Days, Months, NaiveDate};
use gtk::accessible::Property;
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;

use super::TARGET;

const WEEK: u64 = 7;
const CELLS: u64 = 6 * WEEK;
const NAMES: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
/// The years gone to.
const YEARS: std::ops::RangeInclusive<i32> = 1..=9998;

/// The day weeks begin with where the user lives, as days after Sunday.
fn week_start() -> u32 {
    // glibc's, which its headers do not name for programs, and GTK's calendar
    // uses too.
    const FIRST_WEEKDAY: libc::nl_item = 0x2_0068;
    const WEEK_1STDAY: libc::nl_item = 0x2_0066;
    // SAFETY: both items are there in every glibc locale. The first points to a
    // byte; the second is a number in the place of the pointer, and is not
    // followed.
    let (first, origin) = unsafe {
        (
            *libc::nl_langinfo(FIRST_WEEKDAY) as u32,
            libc::nl_langinfo(WEEK_1STDAY) as usize as u32,
        )
    };
    first_day(first, origin)
}

/// The locale counts from 1, from the weekday of the date `origin`: a Sunday or
/// a Monday of 1997.
fn first_day(first: u32, origin: u32) -> u32 {
    let from = if origin == 19971201 { 1 } else { 0 };
    (from + first.clamp(1, 7) - 1) % 7
}

fn month_of(day: NaiveDate) -> NaiveDate {
    day.with_day(1).unwrap_or(day)
}

/// The first day on show for the month that begins on `month`.
fn first_cell(month: NaiveDate, start: u32) -> NaiveDate {
    let back = (7 + month.weekday().num_days_from_sunday() - start) % 7;
    month - Days::new(back.into())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Days(i64),
    Months(i32),
}

/// `day` moved on, or itself where there is nothing further.
fn moved(day: NaiveDate, step: Step) -> NaiveDate {
    let to = match step {
        Step::Days(n) if n < 0 => day.checked_sub_days(Days::new(n.unsigned_abs())),
        Step::Days(n) => day.checked_add_days(Days::new(n.unsigned_abs())),
        Step::Months(n) if n < 0 => day.checked_sub_months(Months::new(n.unsigned_abs())),
        Step::Months(n) => day.checked_add_months(Months::new(n.unsigned_abs())),
    };
    to.filter(|to| YEARS.contains(&to.year())).unwrap_or(day)
}

struct Inner {
    title: gtk::Label,
    back: gtk::Button,
    names: Vec<gtk::Label>,
    days: Vec<gtk::Button>,
    start: Cell<u32>,
    today: Cell<NaiveDate>,
    /// The day the keyboard is on, always in the month on show.
    chosen: Cell<NaiveDate>,
}

impl Inner {
    fn first(&self) -> NaiveDate {
        first_cell(month_of(self.chosen.get()), self.start.get())
    }

    fn show(&self) {
        let (today, chosen, first) = (self.today.get(), self.chosen.get(), self.first());
        self.title.set_text(&chosen.format("%B %Y").to_string());
        self.back.set_sensitive(chosen != today);
        for (at, name) in (0..).zip(&self.names) {
            name.set_text(NAMES[((self.start.get() + at) % 7) as usize]);
        }
        for (at, button) in (0..).zip(&self.days) {
            let day = first + Days::new(at);
            button.set_label(&day.day().to_string());
            for (class, on) in [
                ("today", day == today),
                ("chosen", day == chosen && day != today),
                ("other-month", month_of(day) != month_of(chosen)),
            ] {
                if on {
                    button.add_css_class(class);
                } else {
                    button.remove_css_class(class);
                }
            }
            // One stop for Tab; the arrows do the rest.
            button.set_focusable(day == chosen);
            let mut words = day.format("%A, %B %-d, %Y").to_string();
            if day == today {
                words.push_str(", today");
            }
            button.update_property(&[Property::Label(&words)]);
        }
    }

    fn go(&self, day: NaiveDate) {
        let held = self.days.iter().any(|button| button.has_focus());
        self.chosen.set(day);
        self.show();
        if held {
            let at = (day - self.first()).num_days();
            if let Some(button) = usize::try_from(at).ok().and_then(|at| self.days.get(at)) {
                button.grab_focus();
            }
        }
    }
}

pub struct Calendar {
    pub root: gtk::Box,
    inner: Rc<Inner>,
}

fn flat(icon: &str, name: &str) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon);
    button.add_css_class("flat");
    button.add_css_class("circular");
    button.set_size_request(TARGET, TARGET);
    button.set_tooltip_text(Some(name));
    button.update_property(&[Property::Label(name)]);
    button
}

impl Calendar {
    pub fn new(today: NaiveDate) -> Self {
        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .accessible_role(gtk::AccessibleRole::Group)
            .build();
        root.add_css_class("card");
        root.add_css_class("cp-calendar");
        root.update_property(&[Property::Label("Calendar")]);

        let header = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let previous = flat("go-previous-symbolic", "Previous month");
        let next = flat("go-next-symbolic", "Next month");
        let back = flat("x-office-calendar-symbolic", "Today");
        let title = gtk::Label::new(None);
        title.add_css_class("heading");
        title.set_hexpand(true);
        title.set_xalign(0.0);
        title.set_margin_start(12);
        header.append(&title);
        header.append(&back);
        header.append(&previous);
        header.append(&next);
        root.append(&header);

        let grid = gtk::Grid::new();
        grid.set_column_homogeneous(true);
        let names: Vec<_> = (0..WEEK as i32)
            .map(|at| {
                let name = gtk::Label::new(None);
                name.add_css_class("caption");
                name.add_css_class("dim-label");
                name.set_margin_bottom(4);
                grid.attach(&name, at, 0, 1, 1);
                name
            })
            .collect();
        let days: Vec<_> = (0..CELLS as i32)
            .map(|at| {
                let day = gtk::Button::new();
                day.add_css_class("flat");
                day.add_css_class("circular");
                day.add_css_class("cp-day");
                day.set_size_request(TARGET, TARGET);
                // Round where the columns are wider.
                day.set_halign(gtk::Align::Center);
                grid.attach(&day, at % 7, 1 + at / 7, 1, 1);
                day
            })
            .collect();
        root.append(&grid);

        let inner = Rc::new(Inner {
            title,
            back: back.clone(),
            names,
            days,
            start: Cell::new(week_start()),
            today: Cell::new(today),
            chosen: Cell::new(today),
        });
        inner.show();
        for (button, months) in [(&previous, -1), (&next, 1)] {
            let weak = Rc::downgrade(&inner);
            button.connect_clicked(move |_| {
                if let Some(inner) = weak.upgrade() {
                    inner.go(moved(inner.chosen.get(), Step::Months(months)));
                }
            });
        }
        let weak = Rc::downgrade(&inner);
        back.connect_clicked(move |_| {
            if let Some(inner) = weak.upgrade() {
                inner.go(inner.today.get());
            }
        });
        for (at, button) in (0..).zip(&inner.days) {
            let weak = Rc::downgrade(&inner);
            button.connect_clicked(move |_| {
                if let Some(inner) = weak.upgrade() {
                    inner.go(inner.first() + Days::new(at));
                }
            });
        }
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&inner);
        keys.connect_key_pressed(move |_, key, _, held| {
            let Some(inner) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if held.intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK) {
                return glib::Propagation::Proceed;
            }
            let day = inner.chosen.get();
            let to = match key {
                gdk::Key::Left | gdk::Key::KP_Left => moved(day, Step::Days(-1)),
                gdk::Key::Right | gdk::Key::KP_Right => moved(day, Step::Days(1)),
                gdk::Key::Up | gdk::Key::KP_Up => moved(day, Step::Days(-7)),
                gdk::Key::Down | gdk::Key::KP_Down => moved(day, Step::Days(7)),
                gdk::Key::Page_Up | gdk::Key::KP_Page_Up => moved(day, Step::Months(-1)),
                gdk::Key::Page_Down | gdk::Key::KP_Page_Down => moved(day, Step::Months(1)),
                gdk::Key::Home | gdk::Key::KP_Home => inner.today.get(),
                _ => return glib::Propagation::Proceed,
            };
            inner.go(to);
            glib::Propagation::Stop
        });
        grid.add_controller(keys);
        Self { root, inner }
    }

    /// It is this day now. Where today was on show, it still is.
    pub fn set_today(&self, today: NaiveDate) {
        let before = self.inner.today.replace(today);
        if before == today {
            return;
        }
        if self.inner.chosen.get() == before {
            self.inner.go(today);
        } else {
            self.inner.show();
        }
    }

    pub fn go_to_today(&self) {
        self.inner.start.set(week_start());
        self.inner.go(self.inner.today.get());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(text: &str) -> NaiveDate {
        text.parse().unwrap()
    }

    #[test]
    fn weeks_begin_as_the_locale_has_it() {
        // en_US, de_DE and ar_EG, in the two ways locales count.
        assert_eq!(first_day(1, 19971130), 0);
        assert_eq!(first_day(2, 19971130), 1);
        assert_eq!(first_day(1, 19971201), 1);
        assert_eq!(first_day(7, 19971130), 6);
        // Whatever a broken one says.
        assert!(first_day(0, 0) < 7 && first_day(255, 7) < 7);
        assert!(week_start() < 7);
    }

    #[test]
    fn a_month_is_on_show_whole() {
        // January 2027 begins on a Friday.
        assert_eq!(first_cell(day("2027-01-01"), 0), day("2026-12-27"));
        assert_eq!(first_cell(day("2027-01-01"), 1), day("2026-12-28"));
        assert_eq!(first_cell(day("2027-01-01"), 5), day("2027-01-01"));
        for start in 0..7 {
            for months in 0..48 {
                let month = day("2024-01-01") + Months::new(months);
                let first = first_cell(month, start);
                let last = month + Months::new(1) - Days::new(1);
                assert!(first <= month && last < first + Days::new(CELLS));
                assert_eq!(first.weekday().num_days_from_sunday(), start);
            }
        }
    }

    #[test]
    fn steps_stay_within_the_calendar() {
        // The last day of a shorter month.
        assert_eq!(moved(day("2027-01-31"), Step::Months(1)), day("2027-02-28"));
        assert_eq!(moved(day("2027-01-01"), Step::Days(-1)), day("2026-12-31"));
        assert_eq!(moved(day("2028-02-28"), Step::Days(7)), day("2028-03-06"));
        let (first, last) = (day("0001-01-01"), day("9998-12-31"));
        assert_eq!(moved(first, Step::Days(-1)), first);
        assert_eq!(moved(last, Step::Months(1)), last);
    }
}
