//! The panel behind the clock: a layer surface with the time, the calendar and
//! what is playing on one side, and on the other the notifications by
//! application, with Do Not Disturb and Clear All. On a screen too narrow for
//! both it has one of them at a time.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use gtk::accessible::Property;
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;
use halfling_config::{Bar, WeatherUnits};
use halfling_services::notifications::{State, grouped};
use halfling_services::{media, weather};
use relm4::adw;

use super::card::Card;
use super::{NotificationMsg, send};
use crate::app::Msg;
use crate::clock_panel::{self, Side, TARGET};
use crate::layer::{self, KeyboardMode, Layer, Zone};
use crate::panels::clock_edges;

const NAMESPACE: &str = "halfling-notification-center";
const MARGIN: i32 = 4;
const WIDTH: i32 = 380;
/// Between the two sides, and the rows of one.
const GAP: i32 = 16;
const SPACING: i32 = 12;
/// Around the content, in the style: the card's margin and padding.
const AROUND: i32 = 8 + 16;
/// The least height of anything that scrolls.
const LEAST: i32 = 120;
/// Under the list: Do Not Disturb and Clear All.
const FOOTER: i32 = TARGET + SPACING;

/// How the panel is laid out on a screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Fit {
    /// Both sides at once.
    wide: bool,
    /// What a side may be tall at most.
    height: i32,
    /// The width of the list.
    list: i32,
}

/// For a screen of `size` logical pixels, of which the bar takes `bar` off
/// one direction.
fn fit((width, height): (i32, i32), bar: i32, vertical: bool) -> Fit {
    let around = 2 * (MARGIN + AROUND);
    let width = width - around - if vertical { bar } else { 0 };
    let height = height - around - if vertical { 0 } else { bar };
    let wide = width >= clock_panel::WIDTH + GAP + WIDTH;
    // The choice of the two is above them.
    let taken = if wide { 0 } else { TARGET + SPACING };
    Fit {
        wide,
        height: (height - taken).max(LEAST),
        list: if wide { WIDTH } else { WIDTH.min(width) },
    }
}

/// The notifications of one application.
struct Group {
    app: String,
    root: gtk::Box,
    entries: gtk::Box,
    /// Where there are more than the newest: how many, and shows them.
    more: gtk::Button,
    count: gtk::Label,
    arrow: gtk::Image,
}

impl Group {
    fn new(app: &str, shell: &relm4::Sender<Msg>) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 6);
        let heading = gtk::Label::new(Some(if app.is_empty() { "Other" } else { app }));
        heading.set_xalign(0.0);
        heading.add_css_class("heading");
        heading.set_ellipsize(gtk::pango::EllipsizeMode::End);
        heading.set_max_width_chars(30);
        let entries = gtk::Box::new(gtk::Orientation::Vertical, 8);
        heading.set_hexpand(true);
        let more = gtk::Button::new();
        more.add_css_class("flat");
        more.add_css_class("nc-more");
        more.set_size_request(TARGET, TARGET);
        let inside = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let (count, arrow) = (gtk::Label::new(None), gtk::Image::new());
        inside.append(&count);
        inside.append(&arrow);
        more.set_child(Some(&inside));
        let (to_shell, of) = (shell.clone(), app.to_owned());
        more.connect_clicked(move |_| send(&to_shell, NotificationMsg::Fold(of.clone())));
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        line.append(&heading);
        line.append(&more);
        root.append(&line);
        root.append(&entries);
        Self {
            app: app.to_owned(),
            root,
            entries,
            more,
            count,
            arrow,
        }
    }

    fn show(&self, count: usize, unfolded: bool) {
        self.more.set_visible(count > 1);
        self.count.set_text(&count.to_string());
        self.arrow.set_icon_name(Some(if unfolded {
            "pan-up-symbolic"
        } else {
            "pan-down-symbolic"
        }));
        let app = if self.app.is_empty() {
            "others"
        } else {
            &self.app
        };
        let words = if unfolded {
            format!("Show only the newest from {app}")
        } else {
            format!("Show all {count} from {app}")
        };
        self.more.set_tooltip_text(Some(&words));
        self.more.update_property(&[Property::Label(&words)]);
    }
}

/// Puts `child` after `before` in `parent`, moving it there if need be.
fn place(parent: &gtk::Box, child: &gtk::Box, before: Option<&gtk::Box>) {
    let here = child.parent();
    if here.as_ref() != Some(parent.upcast_ref()) {
        if let Some(other) = here.and_downcast::<gtk::Box>() {
            other.remove(child);
        }
        parent.append(child);
    }
    parent.reorder_child_after(child, before);
}

pub struct NotificationCenter {
    shell: relm4::Sender<Msg>,
    window: gtk::Window,
    dnd: gtk::Switch,
    clear: gtk::Button,
    unavailable: gtk::Label,
    scrolled: gtk::ScrolledWindow,
    list: gtk::Box,
    empty: adw::StatusPage,
    groups: Vec<Group>,
    /// The applications all of whose notifications are shown.
    unfolded: HashSet<String>,
    side: Side,
    /// Lets the left side scroll on a low screen.
    side_scrolled: gtk::ScrolledWindow,
    right: gtk::Box,
    /// The choice between the two on a narrow screen.
    choice: gtk::Box,
    choose_list: gtk::ToggleButton,
    choose_calendar: gtk::ToggleButton,
    wide: Rc<Cell<bool>>,
    /// The bar's thickness, and whether it is at a side.
    bar: (i32, bool),
    /// In the order shown. Shared with the Delete key.
    cards: Rc<RefCell<Vec<Rc<Card>>>>,
    had_focus: Rc<Cell<bool>>,
    /// The switch is being set; that is not the user turning it.
    syncing: Rc<Cell<bool>>,
}

/// The position of the card that holds the keyboard.
fn focused(window: &gtk::Window, cards: &[Rc<Card>]) -> Option<usize> {
    let focus = gtk::prelude::GtkWindowExt::focus(window)?;
    cards.iter().position(|card| focus.is_ancestor(&card.root))
}

impl NotificationCenter {
    /// Builds the list, hidden.
    pub fn new(shell: &relm4::Sender<Msg>) -> Self {
        let window = layer::window(
            NAMESPACE,
            Layer::Overlay,
            KeyboardMode::OnDemand,
            Zone::Clear,
        );
        window.add_css_class("halfling-notification-center");
        window.set_title(Some("halfling notification list"));
        window.update_property(&[Property::Label("Calendar and notifications")]);
        layer::margin(&window, &layer::ALL, MARGIN);
        window.set_resizable(false);
        window.set_hide_on_close(true);

        let content = gtk::Box::new(gtk::Orientation::Vertical, SPACING);
        content.add_css_class("nc-content");
        let sides = gtk::Box::new(gtk::Orientation::Horizontal, GAP);
        let side = Side::new(shell);
        let side_scrolled = gtk::ScrolledWindow::new();
        side_scrolled.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        side_scrolled.set_propagate_natural_height(true);
        side_scrolled.set_hexpand(true);
        side_scrolled.set_child(Some(&side.root));
        let right = gtk::Box::new(gtk::Orientation::Vertical, SPACING);

        let choice = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        choice.add_css_class("linked");
        choice.set_homogeneous(true);
        let choose = |name: &str| {
            let button = gtk::ToggleButton::with_label(name);
            button.set_height_request(TARGET);
            choice.append(&button);
            button
        };
        let choose_list = choose("Notifications");
        let choose_calendar = choose("Calendar");
        choose_calendar.set_group(Some(&choose_list));
        let wide = Rc::new(Cell::new(true));
        let to_shell = shell.clone();
        let (list_side, clock_side, both) = (right.clone(), side_scrolled.clone(), wide.clone());
        choose_list.connect_toggled(move |chosen| {
            if !both.get() {
                list_side.set_visible(chosen.is_active());
                clock_side.set_visible(!chosen.is_active());
                send(&to_shell, NotificationMsg::Turned);
            }
        });
        content.append(&choice);
        sides.append(&side_scrolled);
        sides.append(&right);
        content.append(&sides);

        let footer = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let title = gtk::Label::new(Some("Do Not Disturb"));
        title.set_xalign(0.0);
        title.set_hexpand(true);
        let dnd = gtk::Switch::new();
        dnd.set_valign(gtk::Align::Center);
        dnd.update_property(&[Property::Label("Do Not Disturb")]);
        let syncing = Rc::new(Cell::new(false));
        let guard = syncing.clone();
        let to_shell = shell.clone();
        dnd.connect_active_notify(move |dnd| {
            if !guard.get() {
                send(&to_shell, NotificationMsg::DoNotDisturb(dnd.is_active()));
            }
        });
        let clear = gtk::Button::with_label("Clear All");
        let to_shell = shell.clone();
        clear.connect_clicked(move |_| send(&to_shell, NotificationMsg::Clear));
        clear.set_height_request(TARGET);
        footer.append(&title);
        footer.append(&dnd);
        footer.append(&clear);

        let unavailable = gtk::Label::new(Some(
            "Another notification server is running, so halfling receives nothing.",
        ));
        unavailable.set_wrap(true);
        unavailable.set_xalign(0.0);
        unavailable.set_max_width_chars(30);
        unavailable.add_css_class("dim-label");
        unavailable.set_visible(false);
        right.append(&unavailable);

        let list = gtk::Box::new(gtk::Orientation::Vertical, 16);
        let scrolled = gtk::ScrolledWindow::new();
        scrolled.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scrolled.set_vexpand(true);
        scrolled.set_child(Some(&list));
        right.append(&scrolled);

        let empty = adw::StatusPage::new();
        empty.set_icon_name(Some("preferences-system-notifications-symbolic"));
        empty.set_title("No Notifications");
        empty.add_css_class("compact");
        empty.set_vexpand(true);
        right.append(&empty);
        right.append(&footer);

        window.set_child(Some(&content));
        window.set_application(Some(&relm4::main_application()));

        let cards: Rc<RefCell<Vec<Rc<Card>>>> = Rc::default();
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let to_shell = shell.clone();
        let shown = Rc::downgrade(&cards);
        let own = window.downgrade();
        keys.connect_key_pressed(move |_, key, _, _| match key {
            gdk::Key::Escape => {
                send(&to_shell, NotificationMsg::Close);
                glib::Propagation::Stop
            }
            gdk::Key::Delete | gdk::Key::KP_Delete => {
                let id = own
                    .upgrade()
                    .zip(shown.upgrade())
                    .and_then(|(window, cards)| {
                        let cards = cards.borrow();
                        Some(cards[focused(&window, &cards)?].id)
                    });
                match id {
                    Some(id) => {
                        send(&to_shell, NotificationMsg::Dismiss(id));
                        glib::Propagation::Stop
                    }
                    None => glib::Propagation::Proceed,
                }
            }
            _ => glib::Propagation::Proceed,
        });
        window.add_controller(keys);

        // As for the quick settings panel: losing the keyboard closes it.
        let had_focus = Rc::new(Cell::new(false));
        let had = had_focus.clone();
        let to_shell = shell.clone();
        window.connect_is_active_notify(move |window| {
            if window.is_active() {
                had.set(true);
            } else if had.replace(false) && window.is_visible() {
                send(&to_shell, NotificationMsg::FocusLost);
            }
        });

        Self {
            shell: shell.clone(),
            window,
            dnd,
            clear,
            unavailable,
            scrolled,
            list,
            empty,
            groups: Vec::new(),
            unfolded: HashSet::new(),
            side,
            side_scrolled,
            right,
            choice,
            choose_list,
            choose_calendar,
            wide,
            bar: (0, false),
            cards,
            had_focus,
            syncing,
        }
    }

    /// At the bar's clock.
    pub fn configure(&mut self, bar: &Bar, units: WeatherUnits) {
        layer::anchor(&self.window, &clock_edges(bar));
        self.bar = (
            i32::try_from(bar.size).unwrap_or(0),
            bar.position.is_vertical(),
        );
        self.side.configure(&bar.clock, units);
    }

    pub fn visible(&self) -> bool {
        self.window.is_visible()
    }

    /// Whether the notifications can be seen.
    pub fn lists(&self) -> bool {
        self.visible() && self.right.get_visible()
    }

    /// Arranges the panel for a screen; `list` is what it has first if it is
    /// narrow.
    fn arrange(&mut self, screen: (i32, i32), list: bool) {
        let fit = fit(screen, self.bar.0, self.bar.1);
        self.wide.set(fit.wide);
        self.choice.set_visible(!fit.wide);
        let side = if fit.wide {
            clock_panel::WIDTH
        } else {
            fit.list
        };
        self.side_scrolled.set_width_request(side);
        self.side_scrolled.set_max_content_height(fit.height);
        self.right.set_width_request(fit.list);
        // Beside the clock the list is as tall as that; alone, as it needs.
        self.scrolled.set_propagate_natural_height(!fit.wide);
        let least = if fit.wide { -1 } else { LEAST.min(fit.height) };
        self.scrolled.set_max_content_height(-1);
        self.scrolled.set_min_content_height(least);
        self.scrolled.set_max_content_height(if fit.wide {
            -1
        } else {
            (fit.height - FOOTER).max(LEAST)
        });
        self.choose(list);
    }

    fn choose(&self, list: bool) {
        if list {
            self.choose_list.set_active(true);
        } else {
            self.choose_calendar.set_active(true);
        }
        let wide = self.wide.get();
        self.right.set_visible(wide || list);
        self.side_scrolled.set_visible(wide || !list);
    }

    /// Opens the panel, on the output niri has focused, whose size is `screen`.
    pub fn show(
        &mut self,
        state: &State,
        media: &media::State,
        weather: &weather::State,
        screen: Option<(i32, i32)>,
        list: bool,
    ) {
        let was = self.visible();
        if was {
            self.choose(list);
        } else {
            self.had_focus.set(false);
            self.unfolded.clear();
            self.arrange(screen.unwrap_or((1280, 800)), list);
            self.side.open(media, weather);
            self.side_scrolled.vadjustment().set_value(0.0);
            self.scrolled.vadjustment().set_value(0.0);
        }
        self.fill(state);
        if !was {
            self.window.present();
            // Nothing is highlighted until Tab is pressed.
            gtk::prelude::GtkWindowExt::set_focus(&self.window, None::<&gtk::Widget>);
        }
    }

    pub fn hide(&mut self) {
        // Before hiding, so that it does not count as losing the focus.
        self.had_focus.set(false);
        self.window.set_visible(false);
        self.side.close();
    }

    pub fn show_media(&self, media: &media::State) {
        if self.visible() {
            self.side.show_media(media);
        }
    }

    pub fn show_weather(&self, weather: &weather::State) {
        if self.visible() {
            self.side.show_weather(weather);
        }
    }

    /// Shows all of an application's notifications, or only the newest again.
    pub fn fold(&mut self, app: &str, state: &State) {
        if !self.unfolded.remove(app) {
            self.unfolded.insert(app.to_owned());
        }
        self.update(state);
    }

    /// Brings an open list up to the state.
    pub fn update(&mut self, state: &State) {
        if self.visible() {
            self.fill(state);
        }
    }

    fn fill(&mut self, state: &State) {
        self.syncing.set(true);
        self.dnd.set_active(state.do_not_disturb);
        self.syncing.set(false);
        self.unavailable.set_visible(!state.available);
        self.clear.set_sensitive(!state.history.is_empty());
        self.empty.set_visible(state.history.is_empty());
        self.scrolled.set_visible(!state.history.is_empty());

        // Which card has the keyboard, so that it can be given back.
        let old: Vec<_> = self.cards.borrow().clone();
        let held = focused(&self.window, &old).map(|at| (old[at].id, at));
        let holder = gtk::prelude::GtkWindowExt::focus(&self.window);

        let mut groups = Vec::new();
        let mut cards = Vec::new();
        let mut group_before: Option<gtk::Box> = None;
        for (app, entries) in grouped(&state.history) {
            let group = match self.groups.iter().position(|group| group.app == app) {
                Some(at) => self.groups.remove(at),
                None => Group::new(app, &self.shell),
            };
            place(&self.list, &group.root, group_before.as_ref());
            group_before = Some(group.root.clone());
            let unfolded = self.unfolded.contains(app);
            group.show(entries.len(), unfolded);
            let most = if unfolded { entries.len() } else { 1 };
            let mut before: Option<gtk::Box> = None;
            for shown in entries.into_iter().take(most) {
                let id = shown.notification.id;
                let card = old
                    .iter()
                    .find(|card| card.id == id)
                    .cloned()
                    .unwrap_or_else(|| Card::new(id, true, &self.shell));
                card.show(shown, &self.shell);
                place(&group.entries, &card.root, before.as_ref());
                before = Some(card.root.clone());
                cards.push(card);
            }
            groups.push(group);
        }
        for card in &old {
            if !cards.iter().any(|other| other.id == card.id)
                && let Some(parent) = card.root.parent().and_downcast::<gtk::Box>()
            {
                parent.remove(&card.root);
            }
        }
        for group in &self.groups {
            self.list.remove(&group.root);
        }
        self.groups = groups;
        self.cards.replace(cards);

        // The card had the keyboard, and it or what held it is gone.
        let lost = held.filter(|_| {
            holder.is_none_or(|holder| holder.root().is_none() || !holder.is_mapped())
                || gtk::prelude::GtkWindowExt::focus(&self.window).is_none()
        });
        if let Some((id, at)) = lost {
            let cards = self.cards.borrow();
            let next = cards
                .iter()
                .find(|card| card.id == id)
                .or_else(|| cards.get(at.min(cards.len().saturating_sub(1))));
            match next {
                Some(card) => card.focus(),
                None => {
                    self.dnd.grab_focus();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sides_are_beside_each_other_where_there_is_room() {
        let wide = fit((1280, 800), 32, false);
        assert!(wide.wide);
        assert_eq!((wide.height, wide.list), (712, WIDTH));
        // The smallest screen halfling is looked at on.
        let narrow = fit((640, 400), 32, false);
        assert_eq!(
            narrow,
            Fit {
                wide: false,
                height: 400 - 32 - 56 - 56,
                list: WIDTH,
            }
        );
        // A bar at a side takes of the width.
        let least = clock_panel::WIDTH + GAP + WIDTH + 2 * (MARGIN + AROUND);
        assert!(fit((least, 800), 32, false).wide);
        assert!(!fit((least, 800), 32, true).wide);
        assert!(fit((least + 32, 800), 32, true).wide);
        let tiny = fit((300, 100), 48, false);
        assert!(!tiny.wide && tiny.height == LEAST && tiny.list < 300);
    }
}
