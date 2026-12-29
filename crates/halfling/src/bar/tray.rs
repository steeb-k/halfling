//! The system tray: one button per StatusNotifierItem. The protocol side is
//! `crate::tray`.

use std::cell::RefCell;
use std::rc::Rc;

use gtk::accessible::Property;
use gtk::gio;
use gtk::prelude::*;
use halfling_config::Position;

use super::{BarModule, Context};
use crate::tray::{self, Item, Menu};

const ICON_SIZE: i32 = 16;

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

/// The parts of one button that its signal handlers need.
struct Parts {
    item: Rc<Item>,
    button: gtk::Button,
    /// Holds the button and its menu. Were the menu the button's own child,
    /// clicks in it would reach the button's gestures too.
    frame: gtk::Box,
    image: gtk::Image,
    side: gtk::PositionType,
    popover: RefCell<Option<gtk::PopoverMenu>>,
    menu: RefCell<Option<Rc<Menu>>>,
}

impl Parts {
    /// Takes up the item's current icon, words and menu.
    fn refresh(self: &Rc<Self>) {
        let item = &self.item;
        match item.icon() {
            Some(icon) => self.image.set_from_gicon(&icon),
            None => self
                .image
                .set_icon_name(Some("application-x-executable-symbolic")),
        }
        let (title, id) = item.names();
        let name = name(title, id, item.id());
        self.button.update_property(&[Property::Label(&name)]);

        let (markup, plain) = item.tooltip();
        if markup.trim().is_empty() {
            self.button.set_tooltip_text(Some(&name));
        } else if gtk::pango::parse_markup(&markup, '\0').is_ok() {
            self.button.set_tooltip_markup(Some(&markup));
        } else {
            self.button.set_tooltip_text(Some(&plain));
        }
        self.refresh_menu();
    }

    fn refresh_menu(self: &Rc<Self>) {
        let menu = self.item.menu();
        // Only on a real change: setting a model again closes an open menu.
        // What is in one menu changes in place.
        let same = match (self.menu.borrow().as_ref(), menu.as_ref()) {
            (Some(old), Some(new)) => Rc::ptr_eq(old, new),
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        if self.popover.borrow().is_none() && menu.is_some() {
            let popover = gtk::PopoverMenu::from_model(None::<&gio::MenuModel>);
            popover.set_parent(&self.frame);
            popover.set_position(self.side);
            let weak = Rc::downgrade(self);
            popover.connect_closed(move |_| {
                let menu = weak.upgrade().and_then(|parts| parts.menu.borrow().clone());
                if let Some(menu) = menu {
                    menu.closed();
                }
            });
            self.popover.replace(Some(popover));
        }
        if let Some(popover) = self.popover.borrow().as_ref() {
            popover.insert_action_group(tray::ACTIONS, menu.as_ref().map(|menu| menu.actions()));
            popover.set_menu_model(menu.as_ref().map(|menu| menu.model()));
        }
        self.menu.replace(menu);
    }

    /// The menu, or where the item exports none, the item's own.
    fn open_menu(self: &Rc<Self>) {
        let Some(menu) = self.menu.borrow().clone() else {
            self.item.click("ContextMenu", |result| {
                if let Err(error) = result {
                    log::debug!("tray item has no menu: {error}");
                }
            });
            return;
        };
        let weak = Rc::downgrade(self);
        // Some applications fill their menu only when told it is wanted.
        menu.about_to_open(move || {
            if let Some(parts) = weak.upgrade()
                && let Some(popover) = parts.popover.borrow().as_ref()
            {
                popover.popup();
            }
        });
    }

    /// The left click.
    fn activate(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.item.click("Activate", move |result| {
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
    listener: u64,
}

impl ItemButton {
    fn new(item: Rc<Item>, side: gtk::PositionType) -> Self {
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
        // Said outright, or a menu with a section title, which expands, would
        // make the frame expand too and move the button while it is open.
        frame.set_hexpand(false);
        frame.set_vexpand(false);
        frame.append(&button);

        let parts = Rc::new(Parts {
            item: item.clone(),
            button: button.clone(),
            frame,
            image,
            side,
            popover: RefCell::default(),
            menu: RefCell::default(),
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
                parts.item.click("SecondaryActivate", |result| {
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
        let listener = item.listen(move || {
            if let Some(parts) = weak.upgrade() {
                parts.refresh();
            }
        });

        parts.refresh();
        Self { parts, listener }
    }
}

impl Drop for ItemButton {
    fn drop(&mut self) {
        self.parts.item.unlisten(self.listener);
        if let Some(popover) = self.parts.popover.take() {
            popover.unparent();
        }
    }
}

/// Makes the buttons match the items.
fn sync(content: &gtk::Box, buttons: &mut Vec<ItemButton>, side: gtk::PositionType) {
    let items = tray::items();
    buttons.retain(|button| {
        let kept = items
            .iter()
            .any(|item| Rc::ptr_eq(item, &button.parts.item));
        if !kept {
            content.remove(&button.parts.frame);
        }
        kept
    });
    for item in items {
        if !buttons
            .iter()
            .any(|button| Rc::ptr_eq(&button.parts.item, &item))
        {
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
        tray::start();
        let content = gtk::Box::new(context.orientation(), 2);
        content.add_css_class("tray");
        let side = menu_side(context.config.position);
        let buttons = RefCell::new(Vec::new());
        sync(&content, &mut buttons.borrow_mut(), side);

        // Holds the buttons, so that removing the listener drops them.
        let target = content.clone();
        let listener = tray::subscribe(move || sync(&target, &mut buttons.borrow_mut(), side));
        Self { content, listener }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        tray::unsubscribe(self.listener);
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
