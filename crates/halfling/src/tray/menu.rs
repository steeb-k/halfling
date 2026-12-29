//! An item's menu, from `com.canonical.dbusmenu`, as a `GMenu` with its
//! actions, which GTK draws. Both are changed in place, so that a menu that is
//! open follows along.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use gtk::gio;
use gtk::gio::prelude::*;
use gtk::glib;
use gtk::glib::variant::ToVariant;

use super::call;

const INTERFACE: &str = "com.canonical.dbusmenu";
/// The action group the menu's items name.
pub const ACTIONS: &str = "dbusmenu";
/// Bursts of changes within this become one reading.
const SETTLE: Duration = Duration::from_millis(50);
/// How long a menu waits for its application to bring it up to date.
const PATIENCE: i32 = 300;
/// No real menu nests this deep.
const DEPTH: u32 = 16;
/// Nor has this many entries. GTK makes a widget of each on the main loop.
const ENTRIES: usize = 1000;
/// Longer labels, in characters, are cut: a menu is as wide as its widest.
const LONGEST: usize = 100;
/// How many readings in a row may lead to asking for submenus to be filled.
/// Some applications number their entries anew each time they are asked, and
/// would otherwise be asked for ever.
const ROUNDS: u32 = DEPTH;
/// What a radio item's action holds while it is chosen.
const CHOSEN: &str = "+";
const NOT_CHOSEN: &str = "-";

/// An entry as the application describes it, a `(ia{sv}av)`.
#[derive(Debug, Default)]
struct Node {
    id: i32,
    properties: HashMap<String, glib::Variant>,
    children: Vec<Node>,
}

impl Node {
    /// The root of a layout.
    fn root(value: &glib::Variant) -> Option<Self> {
        let mut room = ENTRIES;
        let root = Self::parse(value, 0, &mut room);
        if room == 0 {
            log::debug!("a tray menu has too many entries; the rest are left out");
        }
        root
    }

    fn parse(value: &glib::Variant, depth: u32, room: &mut usize) -> Option<Self> {
        if value.type_().as_str() != "(ia{sv}av)" || depth > DEPTH {
            return None;
        }
        *room = room.checked_sub(1)?;
        let mut node = Self {
            id: value.child_value(0).get()?,
            ..Self::default()
        };
        node.set(&value.child_value(1));
        node.children = value
            .child_value(2)
            .iter()
            .filter_map(|child| Node::parse(&child.as_variant()?, depth + 1, room))
            .collect();
        Some(node)
    }

    /// Takes up an `a{sv}` of properties.
    fn set(&mut self, properties: &glib::Variant) {
        for entry in properties.iter() {
            if let (Some(name), Some(value)) = (
                entry.child_value(0).str(),
                entry.child_value(1).as_variant(),
            ) {
                self.properties.insert(name.to_owned(), value);
            }
        }
    }

    fn find(&mut self, id: i32) -> Option<&mut Node> {
        if self.id == id {
            return Some(self);
        }
        self.children.iter_mut().find_map(|child| child.find(id))
    }

    /// The arguments of `ItemsPropertiesUpdated`, `(a(ia{sv})a(ias))`: what
    /// was set, and what went back to its default.
    fn apply(&mut self, arguments: &glib::Variant) {
        if arguments.type_().as_str() != "(a(ia{sv})a(ias))" {
            return;
        }
        for update in arguments.child_value(0).iter() {
            if let Some(id) = update.child_value(0).get()
                && let Some(node) = self.find(id)
            {
                node.set(&update.child_value(1));
            }
        }
        for removal in arguments.child_value(1).iter() {
            if let Some((id, names)) = removal.get::<(i32, Vec<String>)>()
                && let Some(node) = self.find(id)
            {
                for name in names {
                    node.properties.remove(&name);
                }
            }
        }
    }

    fn text(&self, name: &str) -> Option<&str> {
        self.properties.get(name)?.str()
    }

    fn flag(&self, name: &str) -> bool {
        // Absent means yes, for both flags there are.
        self.properties
            .get(name)
            .and_then(glib::Variant::get::<bool>)
            .unwrap_or(true)
    }
}

/// A label or title as it is shown.
fn shorten(text: &str) -> String {
    match text.char_indices().nth(LONGEST) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

/// The first key combination of a `shortcut`, an `aas`, as GTK writes it.
fn accelerator(shortcut: &glib::Variant) -> Option<String> {
    let keys = shortcut.get::<Vec<Vec<String>>>()?.into_iter().next()?;
    let accelerator: String = keys
        .into_iter()
        .map(|key| match key.as_str() {
            "Control" | "Alt" | "Shift" | "Super" => format!("<{key}>"),
            _ => key,
        })
        .collect();
    (!accelerator.is_empty()).then_some(accelerator)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Normal,
    Check,
    Radio,
    Submenu,
}

#[derive(Debug, Clone, PartialEq)]
struct Entry {
    id: i32,
    label: String,
    kind: Kind,
    accelerator: Option<String>,
    enabled: bool,
    chosen: bool,
    /// Of a submenu.
    sections: Vec<Section>,
}

impl Entry {
    fn new(node: &Node) -> Self {
        let kind = match node.text("toggle-type") {
            Some("checkmark") => Kind::Check,
            Some("radio") => Kind::Radio,
            _ if node.text("children-display") == Some("submenu") => Kind::Submenu,
            _ => Kind::Normal,
        };
        Self {
            id: node.id,
            label: shorten(node.text("label").unwrap_or_default()),
            kind,
            accelerator: node.properties.get("shortcut").and_then(accelerator),
            enabled: node.flag("enabled"),
            chosen: node
                .properties
                .get("toggle-state")
                .and_then(glib::Variant::get::<i32>)
                .is_some_and(|state| state > 0),
            sections: if kind == Kind::Submenu {
                sections(&node.children)
            } else {
                Vec::new()
            },
        }
    }

    /// Opens a submenu. One that is disabled is drawn as a plain entry.
    fn opens(&self) -> bool {
        self.kind == Kind::Submenu && self.enabled
    }

    fn action(&self) -> String {
        if self.opens() {
            format!("submenu-{}", self.id)
        } else {
            format!("id-{}", self.id)
        }
    }

    /// Whether the two are drawn by the same menu item. Enabled and chosen are
    /// the action's business, and a submenu's contents its own.
    fn looks_like(&self, other: &Entry) -> bool {
        (
            self.id,
            &self.label,
            self.kind,
            &self.accelerator,
            self.opens(),
        ) == (
            other.id,
            &other.label,
            other.kind,
            &other.accelerator,
            other.opens(),
        )
    }
}

/// What lies between two separators.
#[derive(Debug, Clone, Default, PartialEq)]
struct Section {
    title: Option<String>,
    entries: Vec<Entry>,
}

/// The visible entries, split at the separators. Empty sections are left out,
/// so that separators never double up or dangle.
fn sections(nodes: &[Node]) -> Vec<Section> {
    let mut sections = vec![Section::default()];
    for node in nodes.iter().filter(|node| node.flag("visible")) {
        let title = node.text("x-kde-title");
        if title.is_some() || node.text("type") == Some("separator") {
            sections.push(Section {
                title: title.map(shorten),
                entries: Vec::new(),
            });
        } else if let Some(section) = sections.last_mut() {
            section.entries.push(Entry::new(node));
        }
    }
    sections.retain(|section| !section.entries.is_empty());
    sections
}

/// What a `GMenu` was last filled with.
#[derive(Default)]
struct Level {
    model: gio::Menu,
    sections: Vec<ShownSection>,
}

#[derive(Default)]
struct ShownSection {
    model: gio::Menu,
    title: Option<String>,
    entries: Vec<(Entry, Option<Level>)>,
}

impl Level {
    /// Changes only what differs: an item that is replaced closes the submenu
    /// open under it.
    fn show(&mut self, sections: &[Section]) {
        while self.sections.len() > sections.len() {
            self.sections.pop();
            self.model.remove(position(self.sections.len()));
        }
        for (at, section) in sections.iter().enumerate() {
            match self.sections.get_mut(at) {
                Some(shown) => {
                    shown.show(&section.entries);
                    if shown.title != section.title {
                        shown.title.clone_from(&section.title);
                        self.model.remove(position(at));
                        self.model.insert_section(
                            position(at),
                            section.title.as_deref(),
                            &shown.model,
                        );
                    }
                }
                None => {
                    let mut shown = ShownSection {
                        title: section.title.clone(),
                        ..ShownSection::default()
                    };
                    shown.show(&section.entries);
                    self.model
                        .append_section(section.title.as_deref(), &shown.model);
                    self.sections.push(shown);
                }
            }
        }
    }
}

fn position(at: usize) -> i32 {
    i32::try_from(at).unwrap_or(i32::MAX)
}

impl ShownSection {
    fn show(&mut self, entries: &[Entry]) {
        let same = |(shown, new): &(&(Entry, Option<Level>), &Entry)| shown.0.looks_like(new);
        let front = self.entries.iter().zip(entries).take_while(same).count();
        let back = self.entries[front..]
            .iter()
            .rev()
            .zip(entries[front..].iter().rev())
            .take_while(same)
            .count();
        // Out with what is between, and in with its replacement.
        for at in (front..self.entries.len() - back).rev() {
            self.entries.remove(at);
            self.model.remove(position(at));
        }
        for (at, entry) in entries
            .iter()
            .enumerate()
            .take(entries.len() - back)
            .skip(front)
        {
            let level = entry.opens().then(Level::default);
            let item = item(entry, level.as_ref());
            self.model.insert_item(position(at), &item);
            self.entries.insert(at, (entry.clone(), level));
        }
        for ((shown, level), entry) in self.entries.iter_mut().zip(entries) {
            if let Some(level) = level {
                level.show(&entry.sections);
            }
            shown.clone_from(entry);
        }
    }
}

fn item(entry: &Entry, submenu: Option<&Level>) -> gio::MenuItem {
    let item = gio::MenuItem::new(Some(&entry.label), None);
    let action = format!("{ACTIONS}.{}", entry.action());
    match submenu {
        Some(level) => {
            item.set_submenu(Some(&level.model));
            item.set_attribute_value("submenu-action", Some(&action.to_variant()));
        }
        None => {
            // A target makes GTK draw a radio button rather than a check mark.
            let target = (entry.kind == Kind::Radio).then(|| CHOSEN.to_variant());
            item.set_action_and_target_value(Some(&action), target.as_ref());
        }
    }
    if let Some(accelerator) = &entry.accelerator {
        item.set_attribute_value("accel", Some(&accelerator.to_variant()));
    }
    item
}

/// Every entry, submenus included.
fn every<'a>(sections: &'a [Section], found: &mut Vec<&'a Entry>) {
    for entry in sections.iter().flat_map(|section| &section.entries) {
        found.push(entry);
        every(&entry.sections, found);
    }
}

/// The submenus that the application has yet to be told to fill, unless that
/// has gone on for too long. One left out is filled when it is opened.
fn to_fill(filled: &mut HashSet<i32>, submenus: &HashSet<i32>, rounds: &Cell<u32>) -> Vec<i32> {
    filled.retain(|id| submenus.contains(id));
    let new: Vec<i32> = submenus.difference(filled).copied().collect();
    if new.is_empty() || rounds.get() >= ROUNDS {
        return Vec::new();
    }
    rounds.set(rounds.get() + 1);
    filled.extend(&new);
    new
}

/// The arguments of `Event`.
fn event_parameters(id: i32, event: &str) -> glib::Variant {
    (id, event, 0_i32.to_variant(), 0_u32).to_variant()
}

struct Address {
    connection: gio::DBusConnection,
    bus: String,
    path: String,
}

impl Address {
    fn event(&self, id: i32, event: &str) {
        call(
            &self.connection,
            (&self.bus, &self.path, INTERFACE),
            "Event",
            &event_parameters(id, event),
            -1,
            |result| {
                if let Err(error) = result {
                    log::debug!("tray menu event: {error}");
                }
            },
        );
    }
}

pub struct Menu {
    address: Rc<Address>,
    layout: RefCell<Option<Node>>,
    shown: RefCell<Level>,
    model: gio::Menu,
    actions: gio::SimpleActionGroup,
    /// Each action with the kind of entry it was made for.
    made: RefCell<HashMap<String, (Kind, gio::SimpleAction)>>,
    /// Submenus the application has been told to fill.
    filled: RefCell<HashSet<i32>>,
    /// Readings that led to more of that since the menu was last opened.
    rounds: Cell<u32>,
    /// A reading is on its way.
    scheduled: Cell<bool>,
    signals: RefCell<Vec<gio::SignalSubscription>>,
    /// Called when the first reading has arrived.
    on_loaded: Box<dyn Fn()>,
}

impl Menu {
    pub(super) fn new(
        connection: gio::DBusConnection,
        bus: &str,
        path: &str,
        on_loaded: impl Fn() + 'static,
    ) -> Rc<Self> {
        let shown = Level::default();
        let menu = Rc::new(Self {
            address: Rc::new(Address {
                connection,
                bus: bus.to_owned(),
                path: path.to_owned(),
            }),
            layout: RefCell::default(),
            model: shown.model.clone(),
            shown: RefCell::new(shown),
            actions: gio::SimpleActionGroup::new(),
            made: RefCell::default(),
            filled: RefCell::default(),
            rounds: Cell::new(0),
            scheduled: Cell::new(false),
            signals: RefCell::default(),
            on_loaded: Box::new(on_loaded),
        });
        let subscribe = |signal: &str, heard: fn(&Rc<Menu>, &glib::Variant)| {
            let weak = Rc::downgrade(&menu);
            menu.address.connection.subscribe_to_signal(
                Some(bus),
                Some(INTERFACE),
                Some(signal),
                Some(path),
                None,
                gio::DBusSignalFlags::NONE,
                move |signal| {
                    if let Some(menu) = weak.upgrade() {
                        heard(&menu, signal.parameters);
                    }
                },
            )
        };
        let signals = vec![
            subscribe("LayoutUpdated", |menu, _| menu.read_later()),
            subscribe("ItemsPropertiesUpdated", |menu, arguments| {
                if let Some(layout) = menu.layout.borrow_mut().as_mut() {
                    layout.apply(arguments);
                }
                menu.rebuild();
            }),
        ];
        menu.signals.replace(signals);
        menu.read();
        menu
    }

    pub(super) fn path(&self) -> &str {
        &self.address.path
    }

    pub(super) fn loaded(&self) -> bool {
        self.layout.borrow().is_some()
    }

    pub fn model(&self) -> &gio::Menu {
        &self.model
    }

    pub fn actions(&self) -> &gio::SimpleActionGroup {
        &self.actions
    }

    /// Lets the application bring the menu up to date, then runs `open`.
    pub fn about_to_open(self: &Rc<Self>, open: impl FnOnce() + 'static) {
        self.rounds.set(0);
        self.about_to_show(0, PATIENCE, open);
    }

    /// The menu is off the screen. GTK leaves a submenu that was open marked
    /// so, and the application would not hear of its next opening.
    pub fn closed(&self) {
        let submenus: Vec<_> = self
            .made
            .borrow()
            .values()
            .filter(|(kind, _)| *kind == Kind::Submenu)
            .map(|(_, action)| action.clone())
            .collect();
        for submenu in submenus {
            if submenu.state().and_then(|state| state.get::<bool>()) == Some(true) {
                submenu.change_state(&false.to_variant());
            }
        }
    }

    fn about_to_show(self: &Rc<Self>, id: i32, patience: i32, then: impl FnOnce() + 'static) {
        let weak = Rc::downgrade(self);
        call(
            &self.address.connection,
            (&self.address.bus, &self.address.path, INTERFACE),
            "AboutToShow",
            &(id,).to_variant(),
            patience,
            move |reply| {
                let changed = reply.ok().and_then(|reply| reply.get::<(bool,)>());
                if changed == Some((true,))
                    && let Some(menu) = weak.upgrade()
                {
                    menu.read_later();
                }
                then();
            },
        );
    }

    fn read_later(self: &Rc<Self>) {
        if self.scheduled.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            glib::timeout_future(SETTLE).await;
            if let Some(menu) = weak.upgrade() {
                menu.scheduled.set(false);
                menu.read();
            }
        });
    }

    /// Reads the whole menu. Replies arrive in the order asked.
    pub(super) fn read(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        let every_property: &[&str] = &[];
        call(
            &self.address.connection,
            (&self.address.bus, &self.address.path, INTERFACE),
            "GetLayout",
            &(0_i32, -1_i32, every_property).to_variant(),
            -1,
            move |reply| {
                let Some(menu) = weak.upgrade() else { return };
                let layout = match reply {
                    // `(u(ia{sv}av))`: a revision and the root.
                    Ok(reply) if reply.n_children() == 2 => Node::root(&reply.child_value(1)),
                    Ok(_) => None,
                    Err(error) => {
                        log::debug!("cannot read a tray menu: {error}");
                        None
                    }
                };
                let Some(layout) = layout else { return };
                let first = !menu.loaded();
                menu.layout.replace(Some(layout));
                menu.rebuild();
                if first {
                    (menu.on_loaded)();
                }
            },
        );
    }

    /// Brings the model and the actions up to the layout.
    fn rebuild(self: &Rc<Self>) {
        let sections = match self.layout.borrow().as_ref() {
            Some(root) => sections(&root.children),
            None => return,
        };
        let mut entries = Vec::new();
        every(&sections, &mut entries);
        // Actions first, so that no item is ever without its own.
        let mut wanted = HashSet::new();
        for entry in &entries {
            let name = entry.action();
            self.update_action(&name, entry);
            wanted.insert(name);
        }
        self.shown.borrow_mut().show(&sections);
        self.made.borrow_mut().retain(|name, _| {
            let keep = wanted.contains(name);
            if !keep {
                self.actions.remove_action(name);
            }
            keep
        });
        // Some applications fill a submenu only when told it will be shown,
        // and one that fills while it opens makes the menu jump.
        let submenus: HashSet<i32> = entries
            .iter()
            .filter(|entry| entry.opens())
            .map(|entry| entry.id)
            .collect();
        for id in to_fill(&mut self.filled.borrow_mut(), &submenus, &self.rounds) {
            self.address.event(id, "opened");
            self.about_to_show(id, -1, || {});
        }
    }

    fn update_action(self: &Rc<Self>, name: &str, entry: &Entry) {
        let kind = if entry.opens() {
            Kind::Submenu
        } else if entry.kind == Kind::Submenu {
            Kind::Normal
        } else {
            entry.kind
        };
        let existing = self
            .made
            .borrow()
            .get(name)
            .filter(|(made, _)| *made == kind)
            .map(|(_, action)| action.clone());
        let action = existing.unwrap_or_else(|| {
            let action = self.new_action(name, entry.id, kind);
            self.actions.add_action(&action);
            self.made
                .borrow_mut()
                .insert(name.to_owned(), (kind, action.clone()));
            action
        });
        action.set_enabled(entry.enabled);
        match kind {
            Kind::Check => action.set_state(&entry.chosen.to_variant()),
            Kind::Radio => {
                let state = if entry.chosen { CHOSEN } else { NOT_CHOSEN };
                action.set_state(&state.to_variant());
            }
            Kind::Normal | Kind::Submenu => {}
        }
    }

    fn new_action(self: &Rc<Self>, name: &str, id: i32, kind: Kind) -> gio::SimpleAction {
        let address = self.address.clone();
        match kind {
            Kind::Normal => {
                let action = gio::SimpleAction::new(name, None);
                action.connect_activate(move |_, _| address.event(id, "clicked"));
                action
            }
            Kind::Check => {
                let action = gio::SimpleAction::new_stateful(name, None, &false.to_variant());
                action.connect_activate(move |action, _| {
                    address.event(id, "clicked");
                    // Shown at once; the application's word follows.
                    let chosen = action.state().and_then(|state| state.get::<bool>());
                    action.set_state(&(chosen != Some(true)).to_variant());
                });
                action
            }
            Kind::Radio => {
                let action = gio::SimpleAction::new_stateful(
                    name,
                    Some(glib::VariantTy::STRING),
                    &NOT_CHOSEN.to_variant(),
                );
                action.connect_activate(move |action, target| {
                    address.event(id, "clicked");
                    if let Some(target) = target {
                        action.set_state(target);
                    }
                });
                action
            }
            Kind::Submenu => {
                let action = gio::SimpleAction::new_stateful(name, None, &false.to_variant());
                let weak = Rc::downgrade(self);
                action.connect_change_state(move |action, open| {
                    let Some(open) = open else { return };
                    let was = action.state().and_then(|state| state.get::<bool>());
                    action.set_state(open);
                    let open = open.get::<bool>() == Some(true);
                    if open && was != Some(true) {
                        address.event(id, "opened");
                        if let Some(menu) = weak.upgrade() {
                            menu.about_to_show(id, -1, || {});
                        }
                    } else if !open && was == Some(true) {
                        address.event(id, "closed");
                    }
                });
                action
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The root of a layout whose children are these.
    fn layout(children: &[String]) -> Node {
        let text = format!("(0, @a{{sv}} {{}}, @av [{}])", children.join(", "));
        Node::root(&glib::Variant::parse(None, &text).unwrap()).unwrap()
    }

    fn node(id: i32, properties: &str, children: &[String]) -> String {
        format!(
            "<({id}, @a{{sv}} {properties}, @av [{}])>",
            children.join(", ")
        )
    }

    fn labels(sections: &[Section]) -> Vec<Vec<&str>> {
        sections
            .iter()
            .map(|section| section.entries.iter().map(|e| e.label.as_str()).collect())
            .collect()
    }

    fn menu() -> Node {
        let separator = "{'type': <'separator'>}";
        layout(&[
            node(1, separator, &[]),
            node(
                2,
                "{'label': <'_Open'>, 'shortcut': <[['Control', 'o']]>}",
                &[],
            ),
            node(3, "{'label': <'Gone'>, 'visible': <false>}", &[]),
            node(4, separator, &[]),
            node(5, separator, &[]),
            node(
                6,
                "{'label': <'Notify'>, 'toggle-type': <'checkmark'>, 'toggle-state': <1>}",
                &[],
            ),
            node(
                7,
                "{'label': <'Away'>, 'toggle-type': <'radio'>, 'enabled': <false>}",
                &[],
            ),
            node(
                8,
                "{'label': <'More'>, 'children-display': <'submenu'>}",
                &[node(9, "{'label': <'Deep'>}", &[])],
            ),
            node(10, separator, &[]),
        ])
    }

    #[test]
    fn separators_make_sections_and_hidden_entries_are_left_out() {
        let sections = sections(&menu().children);
        assert_eq!(
            labels(&sections),
            [vec!["_Open"], vec!["Notify", "Away", "More"]]
        );
        assert_eq!(
            sections[0].entries[0].accelerator.as_deref(),
            Some("<Control>o")
        );
        let [notify, away, more] = &sections[1].entries[..] else {
            panic!("three entries");
        };
        assert_eq!(
            (notify.kind, notify.chosen, notify.enabled),
            (Kind::Check, true, true)
        );
        assert_eq!(
            (away.kind, away.chosen, away.enabled),
            (Kind::Radio, false, false)
        );
        assert!(more.opens());
        assert_eq!(more.action(), "submenu-8");
        assert_eq!(labels(&more.sections), [vec!["Deep"]]);
    }

    #[test]
    fn property_updates_reach_entries_at_any_depth() {
        let mut root = menu();
        let arguments = glib::Variant::parse(
            None,
            "([(9, {'label': <'Deeper'>}), (6, {'toggle-state': <0>}), \
               (3, {'visible': <true>}), (99, {})], [(7, ['enabled']), (8, ['children-display'])])",
        )
        .unwrap();
        root.apply(&arguments);
        let sections = sections(&root.children);
        assert_eq!(labels(&sections)[0], ["_Open", "Gone"]);
        let [notify, away, more] = &sections[1].entries[..] else {
            panic!("three entries");
        };
        assert!(!notify.chosen && away.enabled && !more.opens());
        assert_eq!(root.find(9).and_then(|n| n.text("label")), Some("Deeper"));
    }

    /// What the model holds, as text.
    fn contents(model: &gio::MenuModel) -> String {
        let text = |at, name| {
            model
                .item_attribute_value(at, name, None)
                .and_then(|value| value.str().map(str::to_owned))
        };
        (0..model.n_items())
            .map(|at| {
                if let Some(section) = model.item_link(at, "section") {
                    format!("[{}]", contents(&section))
                } else {
                    let label = text(at, "label").unwrap_or_default();
                    match model.item_link(at, "submenu") {
                        Some(submenu) => format!("{label}>{}", contents(&submenu)),
                        None => label,
                    }
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn a_shown_menu_is_changed_in_place() {
        let mut level = Level::default();
        level.show(&sections(&menu().children));
        let contents = |level: &Level| contents(level.model.upcast_ref());
        assert_eq!(contents(&level), "[_Open] [Notify Away More>[Deep]]");
        let submenu = level.sections[1].entries[2]
            .1
            .as_ref()
            .unwrap()
            .model
            .clone();

        let mut root = menu();
        root.find(6)
            .unwrap()
            .properties
            .insert("visible".into(), false.to_variant());
        root.find(9)
            .unwrap()
            .properties
            .insert("label".into(), "New".to_variant());
        level.show(&sections(&root.children));
        assert_eq!(contents(&level), "[_Open] [Away More>[New]]");
        // The same object, so an open submenu stays open.
        let after = &level.sections[1].entries[1].1.as_ref().unwrap().model;
        assert_eq!(*after, submenu);

        level.show(&[]);
        assert_eq!(contents(&level), "");
    }

    #[test]
    fn a_menu_has_an_end() {
        let many: Vec<_> = (1..=2000)
            .map(|id| node(id, "{'label': <'x'>}", &[]))
            .collect();
        // The root counts too.
        assert_eq!(layout(&many).children.len(), ENTRIES - 1);

        let long = "é".repeat(LONGEST + 1);
        let root = layout(&[node(1, &format!("{{'label': <'{long}'>}}"), &[])]);
        let label = &sections(&root.children)[0].entries[0].label;
        assert_eq!(*label, format!("{}…", "é".repeat(LONGEST)));
        assert_eq!(shorten("Quit"), "Quit");
    }

    #[test]
    fn submenus_are_filled_once_and_not_for_ever() {
        let (mut filled, rounds) = (HashSet::new(), Cell::new(0));
        let mut fill = |ids: &[i32]| {
            let mut new = to_fill(&mut filled, &ids.iter().copied().collect(), &rounds);
            new.sort_unstable();
            new
        };
        assert_eq!(fill(&[1, 2]), [1, 2]);
        assert!(fill(&[1, 2]).is_empty());
        assert_eq!(fill(&[2, 3]), [3]);
        // Numbered anew after every reading.
        let asked = (10..1000).filter(|&id| !fill(&[id]).is_empty()).count();
        assert_eq!(asked, ROUNDS as usize - 2);
        // Until the menu is opened again.
        rounds.set(0);
        assert_eq!(fill(&[2000]), [2000]);
    }

    #[test]
    fn nonsense_is_not_a_menu() {
        let wrong = glib::Variant::parse(None, "('x',)").unwrap();
        assert!(Node::root(&wrong).is_none());
        assert_eq!(event_parameters(3, "clicked").type_().as_str(), "(isvu)");
    }
}
