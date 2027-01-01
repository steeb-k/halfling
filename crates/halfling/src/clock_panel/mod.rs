//! The left side of the panel behind the clock: the time, the month and what
//! is playing.

mod calendar;
mod media;

use std::rc::Rc;

use chrono::Local;
use gtk::prelude::*;
use halfling_config::strftime;
use halfling_services::media::State;

use crate::app::Msg;
use crate::bar::clock::Ticker;
use calendar::Calendar;
use media::MediaCard;

/// What a finger can hit.
pub const TARGET: i32 = 44;
pub const SPACING: i32 = 12;
/// The padding of a card.
const PADDING: i32 = 8;
/// Seven days, and the card around them.
pub const WIDTH: i32 = 7 * TARGET + 2 * PADDING;

/// What the media card asks of the shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaMsg {
    Control(halfling_services::media::Control),
    NextPlayer,
}

/// The time and the calendar, which follow the clock.
struct Now {
    time: gtk::Label,
    date: gtk::Label,
    calendar: Calendar,
    format: std::cell::Cell<&'static str>,
}

impl Now {
    fn show(&self) {
        let now = Local::now();
        let text = |format| strftime::format_time(&now, format).unwrap_or_default();
        self.time.set_text(&text(self.format.get()));
        self.date.set_text(&text("%A, %B %-d"));
        self.calendar.set_today(now.date_naive());
    }
}

pub struct Side {
    pub root: gtk::Box,
    now: Rc<Now>,
    media: MediaCard,
    /// Only while the panel is open.
    ticker: Option<Ticker>,
}

impl Side {
    pub fn new(shell: &relm4::Sender<Msg>) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, SPACING);
        root.set_width_request(WIDTH);
        // What is to come beside the clock goes in this row.
        let top = gtk::Box::new(gtk::Orientation::Horizontal, SPACING);
        let clock = gtk::Box::new(gtk::Orientation::Vertical, 0);
        clock.add_css_class("card");
        clock.add_css_class("cp-clock");
        clock.set_hexpand(true);
        let time = gtk::Label::new(None);
        time.add_css_class("cp-time");
        let date = gtk::Label::new(None);
        date.add_css_class("dim-label");
        clock.append(&time);
        clock.append(&date);
        top.append(&clock);
        root.append(&top);

        let calendar = Calendar::new(Local::now().date_naive());
        root.append(&calendar.root);
        let media = MediaCard::new(shell);
        root.append(&media.root);
        Self {
            root,
            now: Rc::new(Now {
                time,
                date,
                calendar,
                format: std::cell::Cell::new("%H:%M"),
            }),
            media,
            ticker: None,
        }
    }

    /// The hours are counted as on the bar's clock.
    pub fn configure(&self, clock: &halfling_config::Clock) {
        self.now
            .format
            .set(if strftime::has_half_days(&clock.format) {
                "%-I:%M %p"
            } else {
                "%H:%M"
            });
        self.now.show();
    }

    /// The panel opens: at today.
    pub fn open(&mut self, media: &State) {
        self.now.show();
        self.now.calendar.go_to_today();
        self.media.show(media);
        let now = self.now.clone();
        self.ticker = Ticker::new(60, move || now.show())
            .inspect_err(|error| log::error!("the panel's clock will not advance: {error}"))
            .ok();
    }

    pub fn close(&mut self) {
        self.ticker = None;
    }

    pub fn show_media(&self, media: &State) {
        self.media.show(media);
    }
}
