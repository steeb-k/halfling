//! One `org.kde.StatusNotifierItem`: what it says about itself, kept up to
//! date, and its menu.

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use gtk::gio;
use gtk::glib;
use gtk::glib::variant::ToVariant;

use super::icon::{self, Index, Pixmap};
use super::{Listeners, Menu, call, ready};

const INTERFACE: &str = "org.kde.StatusNotifierItem";
/// Bursts of an item's signals within this become one reading.
const SETTLE: Duration = Duration::from_millis(10);
/// Some applications register an item before they export it.
const RETRIES: u32 = 9;
const FIRST_DELAY: Duration = Duration::from_millis(100);
const LONGEST_DELAY: Duration = Duration::from_secs(5);
/// How long an item has to answer a click.
const ANSWER: i32 = 5000;

/// The properties halfling uses. Each is what was last said with the right
/// type.
#[derive(Debug, Default)]
struct Properties {
    id: Option<String>,
    title: Option<String>,
    needs_attention: bool,
    tooltip: Option<(String, String)>,
    icon_name: Option<String>,
    icon_pixmaps: Vec<Pixmap>,
    attention_icon_name: Option<String>,
    attention_pixmaps: Vec<Pixmap>,
    icon_theme_path: Option<String>,
    menu: Option<String>,
}

fn pixmaps(value: &glib::Variant) -> Option<Vec<Pixmap>> {
    (value.type_().as_str() == "a(iiay)").then(|| {
        value
            .iter()
            .filter_map(|image| {
                Some(Pixmap {
                    width: image.child_value(0).get()?,
                    height: image.child_value(1).get()?,
                    bytes: image.child_value(2).fixed_array::<u8>().ok()?.to_vec(),
                })
            })
            .collect()
    })
}

impl Properties {
    /// Takes up the answer to `GetAll`, an `(a{sv})`.
    fn update(&mut self, reply: &glib::Variant) {
        if reply.type_().as_str() != "(a{sv})" {
            return;
        }
        for entry in reply.child_value(0).iter() {
            let (name, value) = (entry.child_value(0), entry.child_value(1));
            let (Some(name), Some(value)) = (name.str(), value.as_variant()) else {
                continue;
            };
            let text = || value.get::<String>();
            match name {
                "Id" => self.id = text().or(self.id.take()),
                "Title" => self.title = text().or(self.title.take()),
                "Status" => {
                    if let Some(status) = text() {
                        self.needs_attention = status == "NeedsAttention";
                    }
                }
                "ToolTip" => {
                    if value.type_().as_str() == "(sa(iiay)ss)"
                        && let Some(title) = value.child_value(2).get::<String>()
                        && let Some(description) = value.child_value(3).get::<String>()
                    {
                        self.tooltip = Some((title, description));
                    }
                }
                "IconName" => self.icon_name = text().or(self.icon_name.take()),
                "AttentionIconName" => {
                    self.attention_icon_name = text().or(self.attention_icon_name.take());
                }
                "IconThemePath" => {
                    self.icon_theme_path = text().or(self.icon_theme_path.take());
                }
                "IconPixmap" => {
                    if let Some(images) = pixmaps(&value) {
                        self.icon_pixmaps = images;
                    }
                }
                "AttentionIconPixmap" => {
                    if let Some(images) = pixmaps(&value) {
                        self.attention_pixmaps = images;
                    }
                }
                "Menu" => {
                    if let Some(path) = value.get::<glib::variant::ObjectPath>() {
                        self.menu = Some(path.as_str().to_owned());
                    }
                }
                _ => {}
            }
        }
    }

    /// The tooltip as Pango markup and as plain text, for a description that
    /// is not markup after all. Empty if there is none.
    fn tooltip(&self) -> (String, String) {
        let Some((title, description)) = &self.tooltip else {
            return Default::default();
        };
        let with = |title: &str| {
            if description.is_empty() {
                title.to_owned()
            } else {
                format!("{title}\n{description}")
            }
        };
        (with(&glib::markup_escape_text(title)), with(title))
    }

    /// The name and the images of the icon to show now. An item that wants
    /// attention need not have an icon for it.
    fn icon(&self) -> (Option<&str>, &[Pixmap]) {
        let name = self.attention_icon_name.as_deref();
        let has_own =
            name.is_some_and(|name| !name.is_empty()) || !self.attention_pixmaps.is_empty();
        if self.needs_attention && has_own {
            (name, &self.attention_pixmaps)
        } else {
            (self.icon_name.as_deref(), &self.icon_pixmaps)
        }
    }

    /// Where the item's menu is, if it has one. KDE's applications give a
    /// path to say that there is none.
    fn menu_path(&self) -> Option<&str> {
        self.menu
            .as_deref()
            .filter(|&path| path != "/" && path != "/NO_DBUSMENU")
    }
}

pub struct Item {
    connection: gio::DBusConnection,
    id: String,
    bus: String,
    path: String,
    properties: RefCell<Properties>,
    theme: RefCell<Option<Index>>,
    menu: RefCell<Option<Rc<Menu>>>,
    ready: Cell<bool>,
    /// A reading is already on its way.
    scheduled: Cell<bool>,
    signals: RefCell<Option<gio::SignalSubscription>>,
    listeners: Listeners,
}

impl Item {
    pub(super) fn new(connection: gio::DBusConnection, bus: &str, path: &str) -> Rc<Self> {
        let item = Rc::new(Self {
            id: format!("{bus}{path}"),
            bus: bus.to_owned(),
            path: path.to_owned(),
            properties: RefCell::default(),
            theme: RefCell::default(),
            menu: RefCell::default(),
            ready: Cell::new(false),
            scheduled: Cell::new(false),
            signals: RefCell::default(),
            listeners: Listeners::default(),
            connection,
        });
        // Listened for before the first reading, so that nothing is lost.
        let weak = Rc::downgrade(&item);
        let signals = item.connection.subscribe_to_signal(
            Some(bus),
            Some(INTERFACE),
            None,
            Some(path),
            None,
            gio::DBusSignalFlags::NONE,
            move |_| {
                if let Some(item) = weak.upgrade() {
                    item.fetch_later();
                }
            },
        );
        item.signals.replace(Some(signals));
        item
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub(super) fn bus(&self) -> &str {
        &self.bus
    }

    /// What the application calls the item, and itself.
    pub fn names(&self) -> (Option<String>, Option<String>) {
        let properties = self.properties.borrow();
        (properties.title.clone(), properties.id.clone())
    }

    /// As markup, and as plain text for when that is not valid.
    pub fn tooltip(&self) -> (String, String) {
        self.properties.borrow().tooltip()
    }

    pub fn icon(&self) -> Option<gio::Icon> {
        let properties = self.properties.borrow();
        let (name, images) = properties.icon();
        let mut theme = self.theme.borrow_mut();
        match properties.icon_theme_path.as_deref() {
            Some(root) if !root.is_empty() => {
                let root = Path::new(root);
                if theme.as_ref().is_none_or(|index| index.root() != root) {
                    *theme = Some(Index::new(root));
                }
            }
            _ => *theme = None,
        }
        icon::icon(name, theme.as_mut(), images)
    }

    /// The item's menu, once it has been read.
    pub fn menu(&self) -> Option<Rc<Menu>> {
        self.menu.borrow().clone().filter(|menu| menu.loaded())
    }

    /// Calls `listener` whenever something about the item changes.
    pub fn listen(&self, listener: impl Fn() + 'static) -> u64 {
        self.listeners.add(Rc::new(listener))
    }

    pub fn unlisten(&self, id: u64) {
        self.listeners.remove(id);
    }

    /// One of the item's click methods. Wayland has no screen coordinates to
    /// give.
    pub fn click(
        &self,
        method: &'static str,
        done: impl FnOnce(Result<glib::Variant, glib::Error>) + 'static,
    ) {
        call(
            &self.connection,
            (&self.bus, &self.path, INTERFACE),
            method,
            &(0_i32, 0_i32).to_variant(),
            ANSWER,
            done,
        );
    }

    /// Reads every property. Whether that worked.
    async fn fetch(self: &Rc<Self>) -> Result<(), glib::Error> {
        let reply = self
            .connection
            .call_future(
                Some(&self.bus),
                &self.path,
                "org.freedesktop.DBus.Properties",
                "GetAll",
                Some(&(INTERFACE,).to_variant()),
                None,
                gio::DBusCallFlags::NONE,
                -1,
            )
            .await?;
        self.properties.borrow_mut().update(&reply);
        self.follow_menu();
        if self.ready.replace(true) {
            self.listeners.call();
        } else {
            ready(self);
        }
        Ok(())
    }

    /// Drops or replaces the menu when the item names another.
    fn follow_menu(self: &Rc<Self>) {
        let path = self.properties.borrow().menu_path().map(str::to_owned);
        if self.menu.borrow().as_ref().map(|menu| menu.path()) == path.as_deref() {
            // One that could not be read gets another chance.
            if let Some(menu) = self.menu.borrow().as_ref().filter(|menu| !menu.loaded()) {
                menu.read();
            }
            return;
        }
        let menu = path.map(|path| {
            let weak = Rc::downgrade(self);
            Menu::new(self.connection.clone(), &self.bus, &path, move || {
                if let Some(item) = weak.upgrade() {
                    item.listeners.call();
                }
            })
        });
        self.menu.replace(menu);
    }

    /// The first reading, repeated while the item is not there yet. One that
    /// never answers stays unshown until it signals or registers again.
    pub(super) fn set_up(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let mut delay = FIRST_DELAY;
            for attempt in 0..=RETRIES {
                // Gone, or a signal got there first.
                let Some(item) = weak.upgrade().filter(|item| !item.ready.get()) else {
                    return;
                };
                let Err(error) = item.fetch().await else {
                    return;
                };
                log::debug!("tray item {} is not ready: {error}", item.id);
                if error.matches(gio::DBusError::ServiceUnknown)
                    || error.matches(gio::DBusError::NameHasNoOwner)
                    || attempt == RETRIES
                {
                    return;
                }
                drop(item);
                glib::timeout_future(delay).await;
                delay = (delay * 2).min(LONGEST_DELAY);
            }
        });
    }

    /// Something changed: read again shortly.
    pub(super) fn fetch_later(self: &Rc<Self>) {
        if self.scheduled.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            glib::timeout_future(SETTLE).await;
            let Some(item) = weak.upgrade() else { return };
            item.scheduled.set(false);
            if let Err(error) = item.fetch().await {
                log::debug!("cannot read tray item {}: {error}", item.id);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(properties: &str) -> glib::Variant {
        glib::Variant::parse(None, &format!("({properties},)")).unwrap()
    }

    #[test]
    fn properties_are_read_by_type() {
        let mut item = Properties::default();
        item.update(&reply(
            "{'Id': <'mail'>, 'Title': <'Mail'>, 'Status': <'NeedsAttention'>, \
              'ToolTip': <('', @a(iiay) [], 'A <b>', '<i>two</i> new')>, \
              'IconName': <'mail-unread'>, 'IconPixmap': <[(1, 1, [byte 1, 2, 3, 4])]>, \
              'Menu': <objectpath '/menu'>, 'ItemIsMenu': <true>}",
        ));
        assert_eq!(item.id.as_deref(), Some("mail"));
        assert!(item.needs_attention);
        let (markup, plain) = item.tooltip();
        assert_eq!(markup, "A &lt;b&gt;\n<i>two</i> new");
        assert_eq!(plain, "A <b>\n<i>two</i> new");
        // It has no icon of its own for that.
        assert_eq!(item.icon().0, Some("mail-unread"));
        assert_eq!(item.icon_pixmaps[0].bytes, [1, 2, 3, 4]);
        assert_eq!(item.menu_path(), Some("/menu"));

        // What is missing or of the wrong type changes nothing.
        item.update(&reply(
            "{'Title': <5>, 'Status': <'Active'>, 'ToolTip': <'no'>, 'IconPixmap': <'no'>}",
        ));
        item.update(&glib::Variant::parse(None, "('nonsense',)").unwrap());
        assert_eq!(item.title.as_deref(), Some("Mail"));
        assert!(!item.needs_attention);
        assert_eq!(item.icon_pixmaps.len(), 1);
        assert!(item.tooltip.is_some());
    }

    #[test]
    fn an_item_may_say_little() {
        let mut item = Properties::default();
        item.update(&reply("@a{sv} {}"));
        assert_eq!(item.tooltip(), Default::default());
        assert_eq!(item.icon(), (None, &[][..]));
        assert_eq!(item.menu_path(), None);
        item.update(&reply("{'Menu': <objectpath '/NO_DBUSMENU'>}"));
        assert_eq!(item.menu_path(), None);
    }

    #[test]
    fn an_attention_icon_is_shown_only_when_it_is_wanted() {
        let mut item = Properties::default();
        item.update(&reply(
            "{'IconName': <'mail'>, 'AttentionIconName': <'mail-new'>, 'Status': <'Active'>}",
        ));
        assert_eq!(item.icon().0, Some("mail"));
        item.update(&reply("{'Status': <'NeedsAttention'>}"));
        assert_eq!(item.icon().0, Some("mail-new"));
        item.update(&reply("{'AttentionIconName': <''>}"));
        assert_eq!(item.icon().0, Some("mail"));
    }
}
