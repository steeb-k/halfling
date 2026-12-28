//! The notification list: a layer surface placed like the quick settings
//! panel, with Do Not Disturb, Clear All and the history by application.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use astal4::prelude::WindowExt as _;
use gtk::accessible::Property;
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;
use halfling_config::Position;
use halfling_services::notifications::{State, grouped};
use relm4::adw;

use super::card::Card;
use super::{NotificationMsg, send};
use crate::app::Msg;
use crate::quick_settings::corner;

const NAMESPACE: &str = "halfling-notification-center";
const MARGIN: i32 = 4;
const WIDTH: i32 = 380;
/// The list scrolls beyond this height.
const HEIGHT: i32 = 560;

/// The notifications of one application.
struct Group {
    app: String,
    root: gtk::Box,
    entries: gtk::Box,
}

impl Group {
    fn new(app: &str) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 6);
        let heading = gtk::Label::new(Some(if app.is_empty() { "Other" } else { app }));
        heading.set_xalign(0.0);
        heading.add_css_class("heading");
        heading.set_ellipsize(gtk::pango::EllipsizeMode::End);
        heading.set_max_width_chars(30);
        let entries = gtk::Box::new(gtk::Orientation::Vertical, 8);
        root.append(&heading);
        root.append(&entries);
        Self {
            app: app.to_owned(),
            root,
            entries,
        }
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
    window: astal4::Window,
    dnd: gtk::Switch,
    clear: gtk::Button,
    unavailable: gtk::Label,
    scrolled: gtk::ScrolledWindow,
    list: gtk::Box,
    empty: adw::StatusPage,
    groups: Vec<Group>,
    /// In the order shown. Shared with the Delete key.
    cards: Rc<RefCell<Vec<Rc<Card>>>>,
    had_focus: Rc<Cell<bool>>,
    /// The switch is being set; that is not the user turning it.
    syncing: Rc<Cell<bool>>,
}

/// The position of the card that holds the keyboard.
fn focused(window: &astal4::Window, cards: &[Rc<Card>]) -> Option<usize> {
    let focus = gtk::prelude::GtkWindowExt::focus(window)?;
    cards.iter().position(|card| focus.is_ancestor(&card.root))
}

impl NotificationCenter {
    /// Builds the list, hidden.
    pub fn new(shell: &relm4::Sender<Msg>) -> Self {
        let window = astal4::Window::builder().namespace(NAMESPACE).build();
        window.add_css_class("halfling-notification-center");
        window.set_title(Some("halfling notification list"));
        window.update_property(&[Property::Label("Notifications")]);
        window.set_layer(astal4::Layer::Overlay);
        window.set_keymode(astal4::Keymode::OnDemand);
        window.set_exclusivity(astal4::Exclusivity::Normal);
        astal4::prelude::WindowExt::set_margin(&window, MARGIN);
        window.set_resizable(false);
        window.set_hide_on_close(true);

        let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
        content.add_css_class("nc-content");
        content.set_width_request(WIDTH);

        let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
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
        header.append(&title);
        header.append(&dnd);
        header.append(&clear);
        content.append(&header);

        let unavailable = gtk::Label::new(Some(
            "Another notification server is running, so halfling receives nothing.",
        ));
        unavailable.set_wrap(true);
        unavailable.set_xalign(0.0);
        unavailable.set_max_width_chars(30);
        unavailable.add_css_class("dim-label");
        unavailable.set_visible(false);
        content.append(&unavailable);

        let list = gtk::Box::new(gtk::Orientation::Vertical, 16);
        let scrolled = gtk::ScrolledWindow::new();
        scrolled.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scrolled.set_propagate_natural_height(true);
        scrolled.set_max_content_height(HEIGHT);
        scrolled.set_child(Some(&list));
        content.append(&scrolled);

        let empty = adw::StatusPage::new();
        empty.set_icon_name(Some("preferences-system-notifications-symbolic"));
        empty.set_title("No Notifications");
        empty.add_css_class("compact");
        content.append(&empty);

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
            cards,
            had_focus,
            syncing,
        }
    }

    /// Beside the end of the bar, as the quick settings panel is.
    pub fn set_bar(&self, bar: Position) {
        use astal4::WindowAnchor as Anchor;
        let corner = corner(bar);
        let vertical = if corner.top {
            Anchor::TOP
        } else {
            Anchor::BOTTOM
        };
        let horizontal = if corner.right {
            Anchor::RIGHT
        } else {
            Anchor::LEFT
        };
        self.window.set_anchor(vertical | horizontal);
    }

    pub fn visible(&self) -> bool {
        self.window.is_visible()
    }

    /// Opens the list, on the output niri has focused.
    pub fn show(&mut self, state: &State) {
        let was = self.visible();
        if !was {
            self.had_focus.set(false);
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
                None => Group::new(app),
            };
            place(&self.list, &group.root, group_before.as_ref());
            group_before = Some(group.root.clone());
            let mut before: Option<gtk::Box> = None;
            for shown in entries {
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
