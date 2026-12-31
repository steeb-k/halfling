//! The application launcher: a layer surface covering the focused output, with
//! a card holding a search field and the results. It is built once and kept.
//! It only shows applications and sends what was asked for to the shell.
//!
//! The surface covers the output so that a click outside the card, which closes
//! it, can be seen: with the keyboard held exclusively there is no other sign.

pub mod arm;
pub mod icons;
pub mod keys;
pub mod rows;

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use gtk::accessible::Property;
use gtk::prelude::*;
use gtk::{cairo, gdk, gio, glib};
use gtk4_layer_shell::LayerShell;
use halfling_services::apps::{self, App, Usage};

use crate::app::Msg;
use crate::layer::{self, KeyboardMode, Layer, Zone};
use icons::Icons;
use keys::{Act, Context, Key, Standby};
use rows::Row;

const NAMESPACE: &str = "halfling-launcher";
/// The style class of the window while it stands by.
const STANDBY: &str = "standby";

/// What the launcher asks of the shell.
#[derive(Debug, Clone)]
pub enum LauncherMsg {
    Launch {
        id: String,
        action: Option<String>,
    },
    Close,
    /// The keyboard focus went elsewhere.
    FocusLost,
    /// Typing in the overview opened it.
    Typed,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Mode {
    #[default]
    Closed,
    /// Mapped, unseen and clicked through, for niri to hand the keyboard to at
    /// the first character typed in the overview. Being the surface that is
    /// then shown, nothing typed has to be passed on.
    Standby,
    Open {
        from_overview: bool,
    },
}

/// Fails only during shutdown.
fn send(shell: &relm4::Sender<Msg>, message: LauncherMsg) {
    let _ = shell.send(Msg::Launcher(message));
}

/// What the rows are made from.
struct Content {
    /// By name; `None` until the first scan is in.
    apps: Option<Rc<Vec<App>>>,
    usage: Rc<RefCell<Usage>>,
    max_results: usize,
    show_actions: bool,
    /// The application whose actions are out.
    expanded: Option<String>,
    rows: Vec<Row>,
}

struct View {
    shell: relm4::Sender<Msg>,
    window: gtk::Window,
    card: gtk::Box,
    entry: gtk::SearchEntry,
    message: gtk::Label,
    status: gtk::Label,
    scrolled: gtk::ScrolledWindow,
    list: gtk::ListView,
    store: gio::ListStore,
    selection: gtk::SingleSelection,
    icons: Icons,
    content: RefCell<Content>,
    /// The entry is being emptied; that is not the user typing.
    resetting: Cell<bool>,
    had_focus: Cell<bool>,
    mode: Cell<Mode>,
    /// The wait for a frame after which the standing-by surface takes the
    /// keyboard when niri offers it.
    arming: RefCell<Option<(gdk::FrameClock, glib::SignalHandlerId)>>,
    /// Standing by for one frame only; see [`Launcher::warm_up`].
    warming: Cell<bool>,
}

pub struct Launcher(Rc<View>);

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// Whether `widget` has its context menu open.
fn has_open_menu(widget: &gtk::Widget) -> bool {
    let mut child = widget.first_child();
    while let Some(widget) = child {
        if (widget.is::<gtk::Popover>() && widget.is_visible()) || has_open_menu(&widget) {
            return true;
        }
        child = widget.next_sibling();
    }
    false
}

/// Whether the key only changes what other keys mean.
fn is_modifier(key: gdk::Key) -> bool {
    use gdk::Key as K;
    matches!(
        key,
        K::Shift_L
            | K::Shift_R
            | K::Control_L
            | K::Control_R
            | K::Alt_L
            | K::Alt_R
            | K::Meta_L
            | K::Meta_R
            | K::Super_L
            | K::Super_R
            | K::Hyper_L
            | K::Hyper_R
            | K::Caps_Lock
            | K::Shift_Lock
            | K::Num_Lock
            | K::ISO_Level3_Shift
            | K::ISO_Level5_Shift
            | K::ISO_Next_Group
            | K::Mode_switch
    )
}

/// The widgets of one row, which is used again for others.
#[derive(Clone)]
struct RowWidgets {
    root: gtk::Box,
    icon: gtk::Image,
    title: gtk::Label,
    subtitle: gtk::Label,
    more: gtk::Button,
}

impl RowWidgets {
    fn new() -> Self {
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        root.add_css_class("launcher-row");
        let icon = gtk::Image::new();
        icon.set_pixel_size(icons::SIZE);
        let text = gtk::Box::new(gtk::Orientation::Vertical, 0);
        text.set_hexpand(true);
        text.set_valign(gtk::Align::Center);
        let label = || {
            let label = gtk::Label::new(None);
            label.set_xalign(0.0);
            label.set_ellipsize(gtk::pango::EllipsizeMode::End);
            label.set_single_line_mode(true);
            label
        };
        let title = label();
        let subtitle = label();
        subtitle.add_css_class("dim-label");
        subtitle.add_css_class("caption");
        text.append(&title);
        text.append(&subtitle);
        let more = gtk::Button::from_icon_name("view-more-symbolic");
        more.add_css_class("flat");
        more.add_css_class("circular");
        more.set_valign(gtk::Align::Center);
        more.set_focusable(false);
        more.set_tooltip_text(Some("Actions"));
        root.append(&icon);
        root.append(&text);
        root.append(&more);
        Self {
            root,
            icon,
            title,
            subtitle,
            more,
        }
    }
}

/// The widgets made for each list item, which GTK makes and keeps.
type Made = Rc<RefCell<Vec<(glib::WeakRef<gtk::ListItem>, RowWidgets)>>>;

/// Makes the rows of the list as they come into view.
fn factory(view: Weak<View>) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    let made = Made::default();
    let widgets = made.clone();
    let owner = view.clone();
    factory.connect_setup(move |_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let row = RowWidgets::new();
        item.set_child(Some(&row.root));
        item.set_focusable(false);

        let position = |item: &glib::WeakRef<gtk::ListItem>| {
            item.upgrade()
                .map(|item| item.position())
                .filter(|&at| at != gtk::INVALID_LIST_POSITION)
        };
        let click = gtk::GestureClick::new();
        let (view, weak) = (owner.clone(), item.downgrade());
        click.connect_released(move |click, _, x, y| {
            // Not if the pointer was dragged off the row.
            let inside = click.widget().is_some_and(|row| row.contains(x, y));
            if let (true, Some(view), Some(at)) = (inside, view.upgrade(), position(&weak)) {
                view.launch(at);
            }
        });
        row.root.add_controller(click);
        let (view, weak) = (owner.clone(), item.downgrade());
        row.more.connect_clicked(move |_| {
            if let (Some(view), Some(at)) = (view.upgrade(), position(&weak)) {
                view.selection.set_selected(at);
                view.expand();
            }
        });
        let mut made = widgets.borrow_mut();
        made.retain(|(item, _)| item.upgrade().is_some());
        made.push((item.downgrade(), row));
    });
    factory.connect_bind(move |_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let (Some(view), Some(data)) = (
            view.upgrade(),
            item.item().and_downcast::<glib::BoxedAnyObject>(),
        ) else {
            return;
        };
        let Some(row) = made
            .borrow()
            .iter()
            .find(|(known, _)| known.upgrade().as_ref() == Some(item))
            .map(|(_, row)| row.clone())
        else {
            return;
        };
        let data = data.borrow::<Row>();
        row.title.set_label(&data.title);
        row.subtitle
            .set_label(data.subtitle.as_deref().unwrap_or_default());
        row.subtitle.set_visible(data.subtitle.is_some());
        row.more.set_visible(data.can_expand);
        row.more
            .update_property(&[Property::Label(&format!("Actions for {}", data.title))]);
        if data.action.is_some() {
            row.root.add_css_class("launcher-action");
        } else {
            row.root.remove_css_class("launcher-action");
        }
        // An action without an icon of its own stands under its application's.
        let blank = data.action.is_some() && data.icon.is_none();
        row.icon.set_opacity(if blank { 0.0 } else { 1.0 });
        view.icons.show(&row.icon, data.icon.as_deref());
        item.set_accessible_label(&data.label());
    });
    factory
}

impl Launcher {
    /// Builds the launcher, hidden.
    pub fn new(shell: &relm4::Sender<Msg>, usage: Rc<RefCell<Usage>>) -> Self {
        // Exclusive: `on-demand` would get no keyboard while another surface
        // holds it. Over the bar too: a click there closes it.
        let window = layer::window(
            NAMESPACE,
            Layer::Overlay,
            KeyboardMode::Exclusive,
            Zone::Ignore,
        );
        window.add_css_class("halfling-launcher");
        window.set_title(Some("halfling launcher"));
        window.update_property(&[Property::Label("Application launcher")]);
        layer::anchor(&window, &layer::ALL);
        window.set_hide_on_close(true);

        let card = gtk::Box::new(gtk::Orientation::Vertical, 8);
        card.add_css_class("launcher-content");
        let entry = gtk::SearchEntry::new();
        entry.set_placeholder_text(Some("Search applications"));
        entry.update_property(&[Property::Label("Search applications")]);
        card.append(&entry);
        // What was typed is not to come back, by undo or from what an input
        // method learned: it may have been meant for somewhere else.
        if let Some(text) = entry.delegate().and_downcast::<gtk::Text>() {
            text.set_enable_undo(false);
            text.set_input_hints(gtk::InputHints::PRIVATE);
        }

        let message = gtk::Label::new(None);
        message.add_css_class("error");
        message.set_wrap(true);
        message.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        message.set_xalign(0.0);
        message.set_max_width_chars(40);
        message.set_lines(3);
        message.set_ellipsize(gtk::pango::EllipsizeMode::End);
        message.set_visible(false);
        card.append(&message);

        let status = gtk::Label::new(None);
        status.add_css_class("dim-label");
        status.set_vexpand(true);
        card.append(&status);

        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let selection = gtk::SingleSelection::new(Some(store.clone()));
        let list = gtk::ListView::new(Some(selection.clone()), None::<gtk::SignalListItemFactory>);
        list.add_css_class("navigation-sidebar");
        list.update_property(&[Property::Label("Applications")]);
        // The search field keeps the keyboard.
        list.set_can_focus(false);
        let scrolled = gtk::ScrolledWindow::new();
        scrolled.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scrolled.set_vexpand(true);
        scrolled.set_child(Some(&list));
        card.append(&scrolled);

        let surface = gtk::Overlay::new();
        let backdrop = gtk::Box::new(gtk::Orientation::Vertical, 0);
        surface.set_child(Some(&backdrop));
        surface.add_overlay(&card);
        surface.connect_get_child_position(|surface, card| {
            let (x, y, width, height) = rows::place(surface.width(), surface.height());
            // GTK wants a widget asked for its size before it is given one, and
            // it is not to be given less than it needs.
            let (least_width, ..) = card.measure(gtk::Orientation::Horizontal, -1);
            let width = width.max(least_width);
            let (least_height, ..) = card.measure(gtk::Orientation::Vertical, width);
            Some(gdk::Rectangle::new(x, y, width, height.max(least_height)))
        });
        window.set_child(Some(&surface));
        window.set_application(Some(&relm4::main_application()));

        let view = Rc::new(View {
            shell: shell.clone(),
            window,
            card: card.clone(),
            entry,
            message,
            status,
            scrolled,
            list,
            store,
            selection,
            icons: Icons::default(),
            content: RefCell::new(Content {
                apps: None,
                usage,
                max_results: 50,
                show_actions: true,
                expanded: None,
                rows: Vec::new(),
            }),
            resetting: Cell::new(false),
            had_focus: Cell::new(false),
            mode: Cell::default(),
            arming: RefCell::default(),
            warming: Cell::default(),
        });
        view.list.set_factory(Some(&factory(Rc::downgrade(&view))));

        let weak = Rc::downgrade(&view);
        view.entry.connect_changed(move |_| {
            if let Some(view) = weak.upgrade()
                && !view.resetting.get()
            {
                // An input method may type without a key.
                if view.mode.get() == Mode::Standby && !view.entry.text().trim().is_empty() {
                    view.open_from_overview();
                }
                view.message.set_visible(false);
                view.content.borrow_mut().expanded = None;
                view.fill(0);
                view.announce_count();
            }
        });

        let press = gtk::GestureClick::new();
        press.set_button(0);
        let to_shell = shell.clone();
        let (outer, inner) = (surface.downgrade(), card.downgrade());
        // On release, so that the rest of the click does not reach what is
        // behind.
        press.connect_released(move |_, _, x, y| {
            let (Some(surface), Some(card)) = (outer.upgrade(), inner.upgrade()) else {
                return;
            };
            let on_card = card.compute_bounds(&surface).is_some_and(|bounds| {
                bounds.contains_point(&gtk::graphene::Point::new(x as f32, y as f32))
            });
            if !on_card {
                send(&to_shell, LauncherMsg::Close);
            }
        });
        surface.add_controller(press);

        let controller = gtk::EventControllerKey::new();
        controller.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&view);
        controller.connect_key_pressed(move |_, key, _, modifiers| {
            let Some(view) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if view.mode.get() == Mode::Standby {
                return view.standby_key(key, modifiers);
            }
            if view.key(key, modifiers) {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        view.window.add_controller(controller);

        let weak = Rc::downgrade(&view);
        view.window.connect_is_active_notify(move |window| {
            let Some(view) = weak.upgrade() else { return };
            if !matches!(view.mode.get(), Mode::Open { .. }) {
                // Waiting for text: the keyboard comes and goes.
            } else if window.is_active() {
                view.had_focus.set(true);
            } else if has_open_menu(view.entry.upcast_ref()) {
                // The field's own menu has the keyboard, and gives it back.
            } else if view.had_focus.replace(false) && window.is_visible() {
                send(&view.shell, LauncherMsg::FocusLost);
            }
        });

        view.fill(0);
        Self(view)
    }

    pub fn configure(&self, max_results: usize, show_actions: bool) {
        {
            let mut content = self.0.content.borrow_mut();
            if content.max_results == max_results && content.show_actions == show_actions {
                return;
            }
            content.max_results = max_results;
            content.show_actions = show_actions;
        }
        self.0.fill(0);
    }

    /// The applications as last read.
    pub fn set_apps(&self, apps: Rc<Vec<App>>) {
        self.0.content.borrow_mut().apps = Some(apps);
        // An open launcher keeps its selection where it can.
        let selected = self.0.selected().map(|row| (row.id, row.action));
        self.0.fill(0);
        if let Some((id, action)) = selected
            && self.visible()
        {
            let at = self
                .0
                .content
                .borrow()
                .rows
                .iter()
                .position(|row| row.id == id && row.action == action);
            if let Some(at) = at {
                self.0.select(at as u32);
            }
        }
    }

    /// Whether it is open; standing by is not.
    pub fn visible(&self) -> bool {
        matches!(self.0.mode.get(), Mode::Open { .. })
    }

    /// Whether it is open because of typing in the overview.
    pub fn opened_by_typing(&self) -> bool {
        self.0.mode.get()
            == Mode::Open {
                from_overview: true,
            }
    }

    /// Opens it, on the output niri has focused, with nothing typed.
    pub fn show(&self) {
        if self.visible() {
            return;
        }
        let view = &self.0;
        view.had_focus.set(false);
        if view.mode.get() == Mode::Standby {
            view.uncover(false);
        } else {
            view.reset();
            view.mode.set(Mode::Open {
                from_overview: false,
            });
            view.window.present();
        }
        view.entry.grab_focus();
        view.announce_count();
    }

    pub fn hide(&self) {
        // Before hiding, so that it does not count as losing the focus.
        self.0.had_focus.set(false);
        if self.visible() {
            self.0.mode.set(Mode::Closed);
            self.0.window.set_visible(false);
            self.prepare();
        }
    }

    /// Waits, unseen, for something to be typed in the overview. Does nothing
    /// while it is open.
    pub fn stand_by(&self) {
        let view = &self.0;
        if view.warming.replace(false) {
            // It is there already, and stays.
            view.arm();
        }
        if view.mode.get() != Mode::Closed {
            return;
        }
        view.reset();
        view.mode.set(Mode::Standby);
        // GTK draws nothing, and so maps nothing, for what is wholly clear.
        // The card is, and the style sheet gives the window a trace to draw.
        view.card.set_opacity(0.0);
        view.window.add_css_class(STANDBY);
        // niri focuses a surface that is mapped with `on-demand`; one that
        // turns to it later only when typed to.
        view.window.set_keyboard_mode(KeyboardMode::None);
        WidgetExt::realize(&view.window);
        if let Some(surface) = view.window.surface() {
            surface.set_input_region(Some(&cairo::Region::create()));
        }
        view.window.present();
        view.entry.grab_focus();
        view.arm();
    }

    /// Puts a closed launcher on screen, unseen, for one frame. The first time
    /// takes much longer than any later one, and what is typed in the overview
    /// meanwhile is lost.
    pub fn warm_up(&self) {
        if self.0.mode.get() == Mode::Closed {
            self.stand_by();
            self.0.warming.set(true);
        }
    }

    pub fn warming(&self) -> bool {
        self.0.warming.get()
    }

    /// Stops waiting. Leaves an open launcher alone.
    pub fn stand_down(&self) {
        let view = &self.0;
        if view.mode.get() != Mode::Standby {
            return;
        }
        view.stand_down();
    }

    /// Soon makes a closed launcher ready to open as it is then, so that opening
    /// need not wait for a long list: until it is open, what is typed goes to
    /// the window behind.
    pub fn prepare(&self) {
        let weak = Rc::downgrade(&self.0);
        glib::idle_add_local_once(move || {
            if let Some(view) = weak.upgrade()
                && view.mode.get() == Mode::Closed
            {
                view.reset();
            }
        });
    }

    /// Says why something was not started, until something is typed.
    pub fn show_message(&self, message: &str) {
        self.0.message.set_label(message);
        self.0.message.set_tooltip_text(Some(message));
        self.0.message.set_visible(true);
        self.0
            .window
            .announce(message, gtk::AccessibleAnnouncementPriority::High);
    }
}

impl View {
    fn stand_down(&self) {
        self.disarm();
        self.warming.set(false);
        self.mode.set(Mode::Closed);
        self.window.set_visible(false);
        self.restore_surface();
    }

    /// As it is when open: seen, clickable, holding the keyboard.
    fn restore_surface(&self) {
        self.card.set_opacity(1.0);
        self.window.remove_css_class(STANDBY);
        if let Some(surface) = self.window.surface() {
            surface.set_input_region(None);
        }
        self.window.set_keyboard_mode(KeyboardMode::Exclusive);
        // The input region goes with the next frame.
        self.window.queue_draw();
    }

    /// Lets niri hand the standing-by surface the keyboard, once the surface is
    /// mapped without.
    fn arm(self: &Rc<Self>) {
        self.disarm();
        let Some(clock) = self.window.frame_clock() else {
            return;
        };
        let weak = Rc::downgrade(self);
        let handler = clock.connect_after_paint(move |_| {
            if let Some(view) = weak.upgrade() {
                view.disarm();
                if view.warming.get() {
                    // Not from within the frame.
                    let weak = Rc::downgrade(&view);
                    glib::idle_add_local_once(move || {
                        if let Some(view) = weak.upgrade()
                            && view.warming.get()
                        {
                            view.stand_down();
                        }
                    });
                } else if view.mode.get() == Mode::Standby {
                    view.window.set_keyboard_mode(KeyboardMode::OnDemand);
                    view.window.queue_draw();
                }
            }
        });
        *self.arming.borrow_mut() = Some((clock, handler));
        self.window.queue_draw();
    }

    fn disarm(&self) {
        let armed = self.arming.borrow_mut().take();
        if let Some((clock, handler)) = armed {
            clock.disconnect(handler);
        }
    }

    /// Turns the standing-by surface into the open launcher.
    fn uncover(&self, from_overview: bool) {
        self.disarm();
        self.warming.set(false);
        self.mode.set(Mode::Open { from_overview });
        self.restore_surface();
        self.had_focus.set(self.window.is_active());
    }

    fn open_from_overview(&self) {
        self.uncover(true);
        send(&self.shell, LauncherMsg::Typed);
    }

    /// A key reached the standing-by surface.
    fn standby_key(
        self: &Rc<Self>,
        key: gdk::Key,
        modifiers: gdk::ModifierType,
    ) -> glib::Propagation {
        use gdk::ModifierType as M;
        let chord = modifiers.intersects(M::CONTROL_MASK | M::ALT_MASK | M::SUPER_MASK);
        match keys::standby(key.to_unicode(), chord, is_modifier(key)) {
            Standby::Open => {
                self.open_from_overview();
                // The field's to type.
                glib::Propagation::Proceed
            }
            Standby::Wait => glib::Propagation::Proceed,
            Standby::GiveBack => {
                // Dropping the interactivity gives the keyboard back to niri.
                self.window.set_keyboard_mode(KeyboardMode::None);
                self.arm();
                glib::Propagation::Stop
            }
        }
    }

    /// Nothing typed, no message, everything listed.
    fn reset(&self) {
        self.message.set_visible(false);
        self.resetting.set(true);
        self.entry.set_text("");
        self.resetting.set(false);
        self.content.borrow_mut().expanded = None;
        self.fill(0);
    }

    /// Makes the rows anew and selects the one at `select`.
    fn fill(&self, select: u32) {
        let (items, loading) = {
            let mut content = self.content.borrow_mut();
            let rows = match &content.apps {
                Some(apps) => {
                    let results = apps::search::results(
                        apps,
                        &content.usage.borrow(),
                        &self.entry.text(),
                        content.max_results,
                        now(),
                    );
                    rows::rows(
                        apps,
                        &results,
                        content.expanded.as_deref(),
                        content.show_actions,
                    )
                }
                None => Vec::new(),
            };
            // Making the widgets of a long list takes a while; not for nothing.
            let items: Option<Vec<_>> = (rows != content.rows).then(|| {
                rows.iter()
                    .cloned()
                    .map(glib::BoxedAnyObject::new)
                    .collect()
            });
            content.rows = rows;
            (items, content.apps.is_none())
        };
        if let Some(items) = items {
            self.store.splice(0, self.store.n_items(), &items);
        }
        let empty = self.store.n_items() == 0;
        self.status.set_label(if loading {
            "Looking for applications…"
        } else {
            "No Results"
        });
        self.status.set_visible(empty);
        self.scrolled.set_visible(!empty);
        if !empty {
            if select == 0 {
                self.scrolled.vadjustment().set_value(0.0);
            }
            self.select(select);
        }
    }

    fn select(&self, at: u32) {
        let count = self.store.n_items();
        if count == 0 {
            return;
        }
        let at = at.min(count - 1);
        self.selection.set_selected(at);
        self.list.scroll_to(at, gtk::ListScrollFlags::NONE, None);
    }

    fn selected(&self) -> Option<Row> {
        let at = usize::try_from(self.selection.selected()).ok()?;
        self.content.borrow().rows.get(at).cloned()
    }

    fn announce(&self, message: &str) {
        if self.window.is_visible() {
            self.window
                .announce(message, gtk::AccessibleAnnouncementPriority::Medium);
        }
    }

    fn announce_count(&self) {
        let content = self.content.borrow();
        if content.apps.is_none() {
            return;
        }
        let count = content
            .rows
            .iter()
            .filter(|row| row.action.is_none())
            .count();
        drop(content);
        self.announce(&match count {
            0 => "No results".to_owned(),
            1 => "1 result".to_owned(),
            n => format!("{n} results"),
        });
    }

    fn move_by(&self, step: i64) {
        let at = i64::from(self.selection.selected()) + step;
        let Ok(at) = u32::try_from(at) else { return };
        if at < self.store.n_items() {
            self.select(at);
            // The focus stays in the field, so the row has to be said.
            if let Some(row) = self.selected() {
                self.announce(&row.label());
            }
        }
    }

    /// Brings out the actions of the selected application.
    fn expand(&self) {
        let Some(row) = self.selected().filter(|row| row.can_expand) else {
            return;
        };
        self.content.borrow_mut().expanded = Some(row.id.clone());
        // Another one's actions may have gone from above it.
        self.fill_keeping(&row.id);
        self.move_by(1);
    }

    fn collapse(&self) {
        let Some(id) = self.content.borrow_mut().expanded.take() else {
            return;
        };
        self.fill_keeping(&id);
    }

    /// Fills the list anew with the application `id` selected.
    fn fill_keeping(&self, id: &str) {
        self.fill(0);
        let at = self
            .content
            .borrow()
            .rows
            .iter()
            .position(|row| row.id == id && row.action.is_none());
        if let Some(at) = at {
            self.select(at as u32);
        }
    }

    fn launch(&self, at: u32) {
        let row = usize::try_from(at)
            .ok()
            .and_then(|at| self.content.borrow().rows.get(at).cloned());
        if let Some(row) = row {
            send(
                &self.shell,
                LauncherMsg::Launch {
                    id: row.id,
                    action: row.action,
                },
            );
        }
    }

    /// Whether the key was taken.
    fn key(&self, key: gdk::Key, modifiers: gdk::ModifierType) -> bool {
        use gdk::Key as K;
        if has_open_menu(self.entry.upcast_ref()) {
            return false;
        }
        let shift = modifiers.contains(gdk::ModifierType::SHIFT_MASK);
        let control = modifiers.contains(gdk::ModifierType::CONTROL_MASK);
        let key = match key {
            K::Up | K::KP_Up => Key::Up,
            K::Down | K::KP_Down => Key::Down,
            K::Left | K::KP_Left => Key::Left,
            K::Right | K::KP_Right => Key::Right,
            K::Return | K::KP_Enter | K::ISO_Enter => Key::Enter,
            K::Escape => Key::Escape,
            K::ISO_Left_Tab => Key::BackTab,
            K::Tab if shift => Key::BackTab,
            K::Tab => Key::Tab,
            K::n | K::N => Key::N,
            K::p | K::P => Key::P,
            _ => return false,
        };
        // Shift and Control with an arrow select text in the field.
        if matches!(key, Key::Left | Key::Right) && (shift || control) {
            return false;
        }
        let selected = self.selected();
        let text = self.entry.text();
        let context = Context {
            query_empty: text.is_empty(),
            cursor_at_end: usize::try_from(self.entry.position())
                .is_ok_and(|at| at == text.chars().count()),
            expanded: self.content.borrow().expanded.is_some(),
            can_expand: selected.as_ref().is_some_and(|row| row.can_expand),
            on_action: selected.is_some_and(|row| row.action.is_some()),
            from_overview: self.mode.get()
                == Mode::Open {
                    from_overview: true,
                },
        };
        let Some(act) = keys::act(key, control, context) else {
            return false;
        };
        match act {
            Act::Previous => self.move_by(-1),
            Act::Next => self.move_by(1),
            Act::Launch => self.launch(self.selection.selected()),
            Act::Expand => self.expand(),
            Act::Collapse => self.collapse(),
            Act::Clear => self.entry.set_text(""),
            Act::Close => send(&self.shell, LauncherMsg::Close),
            Act::Nothing => {}
        }
        true
    }
}
