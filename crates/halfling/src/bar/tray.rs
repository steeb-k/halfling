//! The system tray: one button per StatusNotifierItem.
//!
//! The one place `astal_tray` is used. Tray items are menus and icons, so there
//! is nothing a GTK-free service could usefully hold.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use astal_tray::prelude::*;
use gtk::accessible::Property;
use gtk::gio;
use gtk::gio::prelude::*;
use gtk::glib;
use gtk::glib::variant::ToVariant;
use gtk::prelude::*;
use halfling_config::Position;

use super::{BarModule, Context};

const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const ITEM_INTERFACE: &str = "org.kde.StatusNotifierItem";
const ICON_SIZE: i32 = 16;
/// How long an item has to answer a click.
const ANSWER: Duration = Duration::from_secs(5);
/// How long a menu waits for its application to bring it up to date.
const MENU_PATIENCE: Duration = Duration::from_millis(300);

/// What to do on learning whether the watcher name is owned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Watcher {
    /// Nobody has it: start our own tray.
    Start,
    /// Somebody else has it: show no tray, and say so.
    Taken,
    Nothing,
}

fn watcher_owner(started: bool, owned: bool) -> Watcher {
    match (started, owned) {
        (true, _) => Watcher::Nothing,
        (false, false) => Watcher::Start,
        (false, true) => Watcher::Taken,
    }
}

type Listener = Rc<dyn Fn()>;

/// The one tray of the process; bars come and go around it.
#[derive(Default)]
struct Host {
    tray: RefCell<Option<astal_tray::Tray>>,
    listeners: RefCell<Vec<(u64, Listener)>>,
    next_id: Cell<u64>,
    watching: Cell<bool>,
}

thread_local! {
    static HOST: Rc<Host> = Rc::default();
}

fn host() -> Rc<Host> {
    HOST.with(Rc::clone)
}

/// Starts being the tray, so that applications started from now on register
/// even before a bar shows them. Harmless to repeat.
pub fn start() {
    if host().watching.replace(true) {
        return;
    }
    // astal-tray would quietly mirror another watcher, giving two trays of one
    // set of items, so look first. Watched for as long as the shell runs: if
    // the other one leaves, halfling takes over.
    // The id is only needed to stop watching, which never happens.
    let _ = gio::bus_watch_name(
        gio::BusType::Session,
        WATCHER,
        gio::BusNameWatcherFlags::NONE,
        |_, _, _| on_watcher(true),
        |_, _| on_watcher(false),
    );
}

fn on_watcher(owned: bool) {
    let host = host();
    // On its own line: a borrow in the `match` would last through its arms.
    let started = host.tray.borrow().is_some();
    match watcher_owner(started, owned) {
        Watcher::Start => {
            let tray = astal_tray::Tray::default();
            tray.connect_item_added(|_, _| changed());
            tray.connect_item_removed(|_, _| changed());
            host.tray.replace(Some(tray));
            changed();
        }
        Watcher::Taken => {
            log::warn!("another tray host owns {WATCHER}; halfling shows no tray while it does");
        }
        Watcher::Nothing => {}
    }
}

/// Tells every bar's module that the items changed.
fn changed() {
    let listeners: Vec<_> = host()
        .listeners
        .borrow()
        .iter()
        .map(|(_, listener)| listener.clone())
        .collect();
    for listener in listeners {
        listener();
    }
}

/// In the order they registered.
fn items() -> Vec<astal_tray::TrayItem> {
    let Some(tray) = host().tray.borrow().clone() else {
        return Vec::new();
    };
    let model = tray.items_model();
    (0..model.n_items())
        .filter_map(|at| model.item(at).and_downcast())
        .collect()
}

/// An item id is its bus name followed by its object path.
fn address(item_id: &str) -> Option<(&str, &str)> {
    let at = item_id.find('/')?;
    let (bus, path) = item_id.split_at(at);
    (!bus.is_empty()).then_some((bus, path))
}

/// Which side of its button a menu opens on.
fn menu_side(bar: Position) -> gtk::PositionType {
    match bar {
        Position::Top => gtk::PositionType::Bottom,
        Position::Bottom => gtk::PositionType::Top,
        Position::Left => gtk::PositionType::Right,
        Position::Right => gtk::PositionType::Left,
    }
}

/// The first of these that says something.
fn name(title: Option<String>, id: Option<String>, item_id: &str) -> String {
    [title, id]
        .into_iter()
        .flatten()
        .find(|text| !text.trim().is_empty())
        .unwrap_or_else(|| item_id.to_owned())
}

/// Calls a method of the item itself, without holding up the main loop as the
/// library's own calls would.
fn call(
    bus: String,
    path: String,
    interface: &'static str,
    method: &'static str,
    parameters: glib::Variant,
    patience: Duration,
    done: impl FnOnce(Result<glib::Variant, glib::Error>) + 'static,
) {
    let patience = i32::try_from(patience.as_millis()).unwrap_or(i32::MAX);
    gio::bus_get(
        gio::BusType::Session,
        gio::Cancellable::NONE,
        move |session| match session {
            Ok(session) => session.call(
                Some(&bus),
                &path,
                interface,
                method,
                Some(&parameters),
                None,
                gio::DBusCallFlags::NONE,
                patience,
                gio::Cancellable::NONE,
                done,
            ),
            Err(error) => done(Err(error)),
        },
    );
}

/// One of the item's click methods. Wayland has no screen coordinates to give.
fn send_click(
    item_id: &str,
    method: &'static str,
    done: impl FnOnce(Result<glib::Variant, glib::Error>) + 'static,
) {
    let Some((bus, path)) = address(item_id) else {
        return;
    };
    let parameters = (0_i32, 0_i32).to_variant();
    call(
        bus.into(),
        path.into(),
        ITEM_INTERFACE,
        method,
        parameters,
        ANSWER,
        done,
    );
}

/// The parts of one button that its signal handlers need.
struct Parts {
    item: astal_tray::TrayItem,
    button: gtk::Button,
    /// Holds the button and its menu. Were the menu the button's own child,
    /// clicks in it would reach the button's gestures too.
    frame: gtk::Box,
    image: gtk::Image,
    side: gtk::PositionType,
    popover: RefCell<Option<gtk::PopoverMenu>>,
    model: RefCell<Option<gio::MenuModel>>,
    actions: RefCell<Option<gio::ActionGroup>>,
}

impl Parts {
    /// Takes up the item's current icon, words and menu.
    fn refresh(&self) {
        let item = &self.item;
        // As properties: the typed getters cannot express NULL.
        match item.property::<Option<gio::Icon>>("gicon") {
            Some(icon) => self.image.set_from_gicon(&icon),
            None => self
                .image
                .set_icon_name(Some("application-x-executable-symbolic")),
        }
        let name = name(item.property("title"), item.property("id"), &item.item_id());
        self.button.update_property(&[Property::Label(&name)]);

        let markup = item.tooltip_markup();
        if markup.trim().is_empty() {
            self.button.set_tooltip_text(Some(&name));
        } else if gtk::pango::parse_markup(&markup, '\0').is_ok() {
            self.button.set_tooltip_markup(Some(&markup));
        } else {
            self.button.set_tooltip_text(Some(&markup));
        }
        self.refresh_menu();
    }

    fn refresh_menu(&self) {
        let model = self.item.menu_model();
        let actions = self.item.action_group();
        // Only on a real change: setting a model again closes an open menu.
        if *self.model.borrow() != model {
            if self.popover.borrow().is_none() && model.is_some() {
                let popover = gtk::PopoverMenu::from_model(None::<&gio::MenuModel>);
                popover.set_parent(&self.frame);
                popover.set_position(self.side);
                popover.insert_action_group("dbusmenu", self.actions.borrow().as_ref());
                self.popover.replace(Some(popover));
            }
            if let Some(popover) = self.popover.borrow().as_ref() {
                popover.set_menu_model(model.as_ref());
            }
            self.model.replace(model);
        }
        if *self.actions.borrow() != actions {
            if let Some(popover) = self.popover.borrow().as_ref() {
                popover.insert_action_group("dbusmenu", actions.as_ref());
            }
            self.actions.replace(actions);
        }
    }

    /// The menu, or where the item exports none, the item's own.
    fn open_menu(self: &Rc<Self>) {
        let item_id = self.item.item_id();
        if self.model.borrow().is_none() {
            send_click(&item_id, "ContextMenu", |result| {
                if let Err(error) = result {
                    log::debug!("tray item has no menu: {error}");
                }
            });
            return;
        }
        let weak = Rc::downgrade(self);
        let popup = move || {
            if let Some(parts) = weak.upgrade()
                && let Some(popover) = parts.popover.borrow().as_ref()
            {
                popover.popup();
            }
        };
        // Some applications fill their menu only when told it is wanted.
        // An object path to Vala, but a string property to GObject.
        let menu_path = self
            .item
            .property_value("menu-path")
            .get::<Option<String>>()
            .ok()
            .flatten();
        match (address(&item_id), menu_path) {
            (Some((bus, _)), Some(path)) => call(
                bus.into(),
                path,
                "com.canonical.dbusmenu",
                "AboutToShow",
                (0_i32,).to_variant(),
                MENU_PATIENCE,
                move |_| popup(),
            ),
            _ => popup(),
        }
    }

    /// The left click.
    fn activate(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        send_click(&self.item.item_id(), "Activate", move |result| {
            let Err(error) = result else { return };
            log::debug!("tray item did not activate: {error}");
            // Items that are only a menu say that they cannot be activated.
            // A silent one gets no menu seconds later.
            let silent =
                error.matches(gio::IOErrorEnum::TimedOut) || error.matches(gio::DBusError::NoReply);
            if !silent && let Some(parts) = weak.upgrade() {
                parts.open_menu();
            }
        });
    }
}

struct ItemButton {
    parts: Rc<Parts>,
    handlers: Vec<glib::SignalHandlerId>,
}

impl ItemButton {
    fn new(item: astal_tray::TrayItem, side: gtk::PositionType) -> Self {
        let image = gtk::Image::new();
        image.set_pixel_size(ICON_SIZE);
        let button = gtk::Button::new();
        button.set_child(Some(&image));
        button.add_css_class("flat");
        button.add_css_class("tray-item");
        button.set_halign(gtk::Align::Center);
        button.set_valign(gtk::Align::Center);

        let frame = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        frame.set_halign(gtk::Align::Center);
        frame.append(&button);

        let parts = Rc::new(Parts {
            item: item.clone(),
            button: button.clone(),
            frame,
            image,
            side,
            popover: RefCell::default(),
            model: RefCell::default(),
            actions: RefCell::default(),
        });

        let weak = Rc::downgrade(&parts);
        button.connect_clicked(move |_| {
            if let Some(parts) = weak.upgrade() {
                parts.activate();
            }
        });
        let middle = gtk::GestureClick::new();
        middle.set_button(gtk::gdk::BUTTON_MIDDLE);
        let weak = Rc::downgrade(&parts);
        middle.connect_released(move |_, _, _, _| {
            if let Some(parts) = weak.upgrade() {
                send_click(&parts.item.item_id(), "SecondaryActivate", |result| {
                    if let Err(error) = result {
                        log::debug!("tray item's secondary action: {error}");
                    }
                });
            }
        });
        button.add_controller(middle);
        let right = gtk::GestureClick::new();
        right.set_button(gtk::gdk::BUTTON_SECONDARY);
        let weak = Rc::downgrade(&parts);
        right.connect_pressed(move |_, _, _, _| {
            if let Some(parts) = weak.upgrade() {
                parts.open_menu();
            }
        });
        button.add_controller(right);

        let weak = Rc::downgrade(&parts);
        let notified = item.connect_notify_local(None, move |_, _| {
            if let Some(parts) = weak.upgrade() {
                parts.refresh();
            }
        });
        let weak = Rc::downgrade(&parts);
        let updated = item.connect_changed(move |_| {
            if let Some(parts) = weak.upgrade() {
                parts.refresh();
            }
        });

        parts.refresh();
        Self {
            parts,
            handlers: vec![notified, updated],
        }
    }
}

impl Drop for ItemButton {
    fn drop(&mut self) {
        for handler in self.handlers.drain(..) {
            self.parts.item.disconnect(handler);
        }
        if let Some(popover) = self.parts.popover.take() {
            popover.unparent();
        }
    }
}

/// Makes the buttons match the items.
fn sync(content: &gtk::Box, buttons: &mut Vec<ItemButton>, side: gtk::PositionType) {
    let items = items();
    buttons.retain(|button| {
        let kept = items.contains(&button.parts.item);
        if !kept {
            content.remove(&button.parts.frame);
        }
        kept
    });
    for item in items {
        if !buttons.iter().any(|button| button.parts.item == item) {
            let button = ItemButton::new(item, side);
            content.append(&button.parts.frame);
            buttons.push(button);
        }
    }
    // With no items the module takes no room at all.
    content.set_visible(!buttons.is_empty());
}

pub struct Tray {
    content: gtk::Box,
    listener: u64,
}

impl Tray {
    pub fn new(context: &Context) -> Self {
        start();
        let content = gtk::Box::new(context.orientation(), 2);
        content.add_css_class("tray");
        let side = menu_side(context.config.position);
        let buttons = RefCell::new(Vec::new());
        sync(&content, &mut buttons.borrow_mut(), side);

        let host = host();
        let listener = host.next_id.get();
        host.next_id.set(listener + 1);
        // Holds the buttons, so that removing the listener drops them.
        let target = content.clone();
        host.listeners.borrow_mut().push((
            listener,
            Rc::new(move || sync(&target, &mut buttons.borrow_mut(), side)),
        ));
        Self { content, listener }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        let listener = self.listener;
        // At process exit the host may be gone first.
        let _ = HOST.try_with(|host| {
            host.listeners
                .borrow_mut()
                .retain(|(id, _)| *id != listener);
        });
    }
}

impl BarModule for Tray {
    fn widget(&self) -> gtk::Widget {
        self.content.clone().upcast()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halfling_starts_a_tray_only_where_there_is_none() {
        assert_eq!(watcher_owner(false, false), Watcher::Start);
        assert_eq!(watcher_owner(false, true), Watcher::Taken);
        // Its own taking of the name.
        assert_eq!(watcher_owner(true, true), Watcher::Nothing);
    }

    #[test]
    fn item_ids_are_split_into_name_and_path() {
        assert_eq!(
            address(":1.42/StatusNotifierItem"),
            Some((":1.42", "/StatusNotifierItem"))
        );
        assert_eq!(
            address("org.example.App/org/ayatana/item"),
            Some(("org.example.App", "/org/ayatana/item"))
        );
        assert_eq!(address("nonsense"), None);
        assert_eq!(address("/path"), None);
    }

    #[test]
    fn items_are_named_by_what_they_give() {
        let text = |text: &str| Some(text.to_owned());
        assert_eq!(name(text("Mail"), text("mail"), "x"), "Mail");
        assert_eq!(name(text(" "), text("mail"), "x"), "mail");
        assert_eq!(name(None, None, ":1.2/Item"), ":1.2/Item");
    }

    #[test]
    fn menus_open_away_from_the_bar() {
        assert_eq!(menu_side(Position::Top), gtk::PositionType::Bottom);
        assert_eq!(menu_side(Position::Left), gtk::PositionType::Right);
    }
}
