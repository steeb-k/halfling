//! The left side of the panel behind the clock: the time, the month and what
//! is playing.

mod calendar;
mod forecast;
mod media;
mod units;
mod weather;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use chrono::Local;
use gtk::accessible::Property;
use gtk::prelude::*;
use halfling_config::{WeatherUnits, strftime};
use halfling_services::media::State;
use halfling_services::zone;

use crate::app::Msg;
use crate::bar::clock::Ticker;
use calendar::Calendar;
use forecast::ForecastPage;
use media::MediaCard;
use units::Units;
use weather::WeatherCard;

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

/// The names of the two pages.
const MAIN: &str = "main";
const FORECAST: &str = "forecast";

/// The time, the calendar and the weather, which follow the clock.
struct Now {
    card: gtk::Box,
    time: gtk::Label,
    /// Which half of the day, where hours are counted to twelve.
    half: gtk::Label,
    date: gtk::Label,
    /// Whose time it is, if it is not the system's.
    zone_name: gtk::Label,
    weather: WeatherCard,
    forecast: ForecastPage,
    calendar: Calendar,
    half_days: Cell<bool>,
    zone: RefCell<String>,
}

impl Now {
    fn show(&self) {
        let here = zone::here();
        // The bar has the system's.
        let other = zone::elsewhere(&self.zone.borrow());
        self.zone_name.set_visible(other.is_some());
        let shown = other.as_ref().unwrap_or(&here);
        self.zone_name.set_text(&shown.zone);
        let half_days = self.half_days.get();
        let text = |format| strftime::format_time(&shown.at, format).unwrap_or_default();
        self.time
            .set_text(&text(if half_days { "%-I:%M" } else { "%H:%M" }));
        self.half.set_text(&text("%p"));
        self.half.set_visible(half_days);
        self.date.set_text(&text("%a, %b %-d"));
        let hours = if half_days { "%-I:%M %p" } else { "%H:%M" };
        let mut words = text(&format!("{hours}, %A, %B %-d"));
        if other.is_some() {
            words = format!("{}: {words}", shown.zone);
        }
        self.card.update_property(&[Property::Label(&words)]);
        self.calendar.set_today(here.at.date_naive());
        self.weather.redraw();
        self.forecast.redraw();
    }
}

pub struct Side {
    /// The clock and what is under it, and the forecast.
    pub pages: gtk::Stack,
    /// Lets the first scroll on a low screen.
    pub scrolled: gtk::ScrolledWindow,
    now: Rc<Now>,
    media: MediaCard,
    /// Only while the panel is open.
    ticker: Option<Ticker>,
}

/// From the forecast to the clock. False where that is what there is.
pub fn go_back(pages: &gtk::Stack) -> bool {
    let away = pages.is_mapped() && pages.visible_child_name().as_deref() == Some(FORECAST);
    if away {
        pages.set_visible_child_name(MAIN);
    }
    away
}

impl Side {
    pub fn new(shell: &relm4::Sender<Msg>) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, SPACING);
        root.set_width_request(WIDTH);
        let top = gtk::Box::new(gtk::Orientation::Horizontal, SPACING);
        top.set_homogeneous(true);
        let clock = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .accessible_role(gtk::AccessibleRole::Group)
            .build();
        clock.add_css_class("card");
        clock.add_css_class("cp-clock");
        clock.set_hexpand(true);
        let time = gtk::Label::new(None);
        time.add_css_class("cp-time");
        let half = gtk::Label::new(None);
        half.set_valign(gtk::Align::Baseline);
        time.set_valign(gtk::Align::Baseline);
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        line.set_halign(gtk::Align::Center);
        line.append(&time);
        line.append(&half);
        let small = |class| {
            let label = gtk::Label::new(None);
            label.add_css_class(class);
            label.set_ellipsize(gtk::pango::EllipsizeMode::End);
            label
        };
        let (date, zone_name) = (small("dim-label"), small("cp-zone"));
        clock.set_valign(gtk::Align::Fill);
        // Together in the middle, whether there are two lines or three.
        let lines = gtk::Box::new(gtk::Orientation::Vertical, 0);
        lines.set_vexpand(true);
        lines.set_valign(gtk::Align::Center);
        lines.append(&zone_name);
        lines.append(&line);
        lines.append(&date);
        clock.append(&lines);
        let weather = WeatherCard::new();
        top.append(&clock);
        top.append(&weather.root);
        let to_shell = shell.clone();
        weather.root.connect_clicked(move |_| {
            // Fails only during shutdown.
            let _ = to_shell.send(Msg::WeatherClicked);
        });
        root.append(&top);

        let calendar = Calendar::new(Local::now().date_naive());
        root.append(&calendar.root);
        let media = MediaCard::new(shell);
        root.append(&media.root);

        let scrolled = gtk::ScrolledWindow::new();
        scrolled.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scrolled.set_propagate_natural_height(true);
        scrolled.set_child(Some(&root));
        let forecast = ForecastPage::new(shell);
        let pages = gtk::Stack::new();
        pages.set_hexpand(true);
        pages.set_transition_type(gtk::StackTransitionType::SlideLeftRight);
        pages.add_named(&scrolled, Some(MAIN));
        pages.add_named(&forecast.root, Some(FORECAST));
        let back = pages.downgrade();
        forecast.back.connect_clicked(move |_| {
            if let Some(pages) = back.upgrade() {
                go_back(&pages);
            }
        });
        // Back on the card, if the keyboard was on the other page.
        let card = weather.root.downgrade();
        pages.connect_visible_child_name_notify(move |pages| {
            if let Some(card) = card.upgrade()
                && pages.visible_child_name().as_deref() == Some(MAIN)
                && pages.is_mapped()
            {
                card.grab_focus();
            }
        });
        Self {
            pages,
            scrolled,
            now: Rc::new(Now {
                card: clock,
                time,
                half,
                date,
                zone_name,
                weather,
                forecast,
                calendar,
                half_days: Cell::new(false),
                zone: RefCell::default(),
            }),
            media,
            ticker: None,
        }
    }

    /// The hours are counted as on the bar's clock.
    pub fn configure(&self, clock: &halfling_config::Clock, units: WeatherUnits) {
        let (units, half_days) = (Units::of(units), strftime::has_half_days(&clock.format));
        self.now.weather.configure(units);
        self.now.forecast.configure(units, half_days);
        self.now.half_days.set(half_days);
        let old = self.now.zone.replace(clock.timezone.clone());
        if !clock.timezone.is_empty() && old != clock.timezone && !zone::exists(&clock.timezone) {
            log::warn!("there is no time zone {}", clock.timezone);
        }
        self.now.show();
    }

    /// The panel opens: at today, and the first page.
    pub fn open(&mut self, media: &State, weather: &halfling_services::weather::State) {
        self.pages
            .set_visible_child_full(MAIN, gtk::StackTransitionType::None);
        self.scrolled.vadjustment().set_value(0.0);
        self.now.weather.show(weather);
        self.now.forecast.show(weather);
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

    pub fn show_weather(&self, weather: &halfling_services::weather::State) {
        self.now.weather.show(weather);
        self.now.forecast.show(weather);
        if weather.place.is_none() {
            go_back(&self.pages);
        }
    }

    /// Turns to the forecast.
    pub fn show_forecast(&self) {
        self.now.forecast.to_top();
        self.pages.set_visible_child_name(FORECAST);
        self.now.forecast.back.grab_focus();
    }

    pub fn show_media(&self, media: &State) {
        self.media.show(media);
    }
}
