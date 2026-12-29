//! The clipboard picker: a layer surface like the launcher's, with a search
//! field over the history. It only shows entries and sends what was asked for
//! to the shell. Choosing an entry puts it on the clipboard; nothing is pasted.

pub mod keys;
mod thumbnails;

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::Arc;

use gtk::accessible::Property;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use halfling_screen::Confirmation;
use halfling_services::clipboard::{Entry, Kind, State, dimensions, listed};
use relm4::adw;

use crate::app::Msg;
use crate::launcher::rows::place;
use crate::layer::{self, KeyboardMode, Layer, Zone};
use keys::{Act, Context, Key};
use thumbnails::Thumbnails;

const NAMESPACE: &str = "halfling-clipboard";
/// Lines of a text shown in a row, and characters of each.
const LINES: usize = 3;
const COLUMNS: usize = 200;

/// What the picker asks of the shell.
#[derive(Debug, Clone, Copy)]
pub enum PickerMsg {
    Choose(u64),
    Delete(u64),
    Pin(u64, bool),
    /// Confirmed already.
    Clear,
    Close,
    /// The keyboard focus went elsewhere.
    FocusLost,
}

/// Fails only during shutdown.
fn send(shell: &relm4::Sender<Msg>, message: PickerMsg) {
    let _ = shell.send(Msg::Picker(message));
}

/// The text of a row: what is shown, and the note under it.
struct Shown {
    title: String,
    note: Option<String>,
    icon: &'static str,
    /// What a screen reader calls the row.
    label: String,
}

fn describe(entry: &Entry) -> Shown {
    let preview = entry.preview(LINES, COLUMNS);
    let count = |n: usize, one: &str| match n {
        0 => None,
        1 => Some(format!("+1 {one}")),
        n => Some(format!("+{n} {one}s")),
    };
    let (title, note, icon) = match preview.kind {
        Kind::Text => (
            preview.text,
            count(preview.more, "line"),
            "text-x-generic-symbolic",
        ),
        Kind::Link => (
            preview.text,
            count(preview.more, "line"),
            "web-browser-symbolic",
        ),
        Kind::Files => (
            preview.text,
            count(preview.more, "file"),
            // That for documents looks the same as that for text.
            "folder-symbolic",
        ),
        Kind::Image => {
            let size = entry
                .image()
                .and_then(|image| dimensions(&image.data.0))
                .map(|(width, height)| format!("{width} × {height}"));
            ("Image".to_owned(), size, "image-x-generic-symbolic")
        }
    };
    let pinned = if entry.pinned { "Pinned, " } else { "" };
    let note_said = note.as_ref().map(|note| format!(", {note}"));
    let label = format!("{pinned}{title}{}", note_said.unwrap_or_default());
    Shown {
        title,
        note,
        icon,
        label,
    }
}

/// The widgets of one row, which is used again for others.
#[derive(Clone)]
struct RowWidgets {
    root: gtk::Box,
    icon: gtk::Image,
    picture: gtk::Picture,
    title: gtk::Label,
    note: gtk::Label,
    pin: gtk::ToggleButton,
    delete: gtk::Button,
    /// The entry shown.
    shown: Rc<RefCell<Option<Arc<Entry>>>>,
    /// The pin button is being set; that is not the user pressing it.
    syncing: Rc<Cell<bool>>,
}

impl RowWidgets {
    fn new() -> Self {
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        root.add_css_class("clipboard-row");
        let icon = gtk::Image::new();
        icon.set_valign(gtk::Align::Center);
        let picture = gtk::Picture::new();
        picture.set_size_request(thumbnails::WIDTH, thumbnails::HEIGHT);
        picture.set_content_fit(gtk::ContentFit::ScaleDown);
        picture.set_halign(gtk::Align::Start);
        picture.set_can_shrink(true);
        let text = gtk::Box::new(gtk::Orientation::Vertical, 0);
        text.set_hexpand(true);
        text.set_valign(gtk::Align::Center);
        let title = gtk::Label::new(None);
        title.set_xalign(0.0);
        title.set_ellipsize(gtk::pango::EllipsizeMode::End);
        title.set_max_width_chars(20);
        let note = gtk::Label::new(None);
        note.set_xalign(0.0);
        note.add_css_class("dim-label");
        note.add_css_class("caption");
        text.append(&title);
        text.append(&note);
        let pin = gtk::ToggleButton::new();
        pin.set_icon_name("view-pin-symbolic");
        let delete = gtk::Button::from_icon_name("user-trash-symbolic");
        for button in [pin.upcast_ref::<gtk::Button>(), &delete] {
            button.add_css_class("flat");
            button.add_css_class("circular");
            button.set_valign(gtk::Align::Center);
            // The field keeps the keyboard; Delete and Ctrl+D do the same.
            button.set_focusable(false);
        }
        delete.set_tooltip_text(Some("Delete (Delete)"));
        root.append(&icon);
        root.append(&picture);
        root.append(&text);
        root.append(&pin);
        root.append(&delete);
        Self {
            root,
            icon,
            picture,
            title,
            note,
            pin,
            delete,
            shown: Rc::default(),
            syncing: Rc::default(),
        }
    }

    fn show(&self, entry: &Arc<Entry>, thumbnails: &Thumbnails) -> String {
        self.shown.replace(Some(entry.clone()));
        let shown = describe(entry);
        self.title.set_label(&shown.title);
        self.note
            .set_label(shown.note.as_deref().unwrap_or_default());
        self.note.set_visible(shown.note.is_some());
        self.icon.set_icon_name(Some(shown.icon));
        let image = entry.image().is_some();
        self.picture.set_visible(image);
        self.icon.set_visible(!image);
        if image {
            match thumbnails.get(entry) {
                Some(made) => self.set_picture(made.as_ref()),
                None => self.picture.set_paintable(None::<&gdk::Paintable>),
            }
        }
        self.syncing.set(true);
        self.pin.set_active(entry.pinned);
        self.syncing.set(false);
        let (verb, name) = if entry.pinned {
            ("Unpin", "Unpin entry")
        } else {
            ("Pin", "Pin entry")
        };
        self.pin.set_tooltip_text(Some(&format!("{verb} (Ctrl+D)")));
        self.pin.update_property(&[Property::Label(name)]);
        self.delete
            .update_property(&[Property::Label("Delete entry")]);
        shown.label
    }

    /// The image's thumbnail, or the icon if there is none to be had.
    fn set_picture(&self, texture: Option<&gdk::Texture>) {
        self.picture
            .set_paintable(texture.and_then(thumbnails::sized).as_ref());
        self.picture.set_visible(texture.is_some());
        self.icon.set_visible(texture.is_none());
    }
}

/// The widgets made for each list item, which GTK makes and keeps.
type Made = Rc<RefCell<Vec<(glib::WeakRef<gtk::ListItem>, RowWidgets)>>>;

struct View {
    shell: relm4::Sender<Msg>,
    window: gtk::Window,
    entry: gtk::SearchEntry,
    status: adw::StatusPage,
    scrolled: gtk::ScrolledWindow,
    list: gtk::ListView,
    store: gio::ListStore,
    selection: gtk::SingleSelection,
    clear: gtk::Button,
    confirmation: Confirmation,
    thumbnails: Thumbnails,
    made: Made,
    state: RefCell<State>,
    rows: RefCell<Vec<Arc<Entry>>>,
    /// The entry is being emptied; that is not the user typing.
    resetting: Cell<bool>,
    had_focus: Cell<bool>,
}

pub struct Picker(Rc<View>);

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

/// Makes the rows of the list as they come into view.
fn factory(view: Weak<View>, made: Made) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    let widgets = made.clone();
    let owner = view.clone();
    factory.connect_setup(move |_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let row = RowWidgets::new();
        item.set_child(Some(&row.root));
        item.set_focusable(false);

        let click = gtk::GestureClick::new();
        let (view, shown) = (owner.clone(), row.shown.clone());
        click.connect_released(move |click, _, x, y| {
            // Not if the pointer was dragged off the row.
            let inside = click.widget().is_some_and(|row| row.contains(x, y));
            let id = shown.borrow().as_ref().map(|entry| entry.id);
            if let (true, Some(view), Some(id)) = (inside, view.upgrade(), id) {
                send(&view.shell, PickerMsg::Choose(id));
            }
        });
        row.root.add_controller(click);
        let (view, shown, syncing) = (owner.clone(), row.shown.clone(), row.syncing.clone());
        row.pin.connect_toggled(move |pin| {
            let id = shown.borrow().as_ref().map(|entry| entry.id);
            if let (false, Some(view), Some(id)) = (syncing.get(), view.upgrade(), id) {
                send(&view.shell, PickerMsg::Pin(id, pin.is_active()));
            }
        });
        let (view, shown) = (owner.clone(), row.shown.clone());
        row.delete.connect_clicked(move |_| {
            let id = shown.borrow().as_ref().map(|entry| entry.id);
            if let (Some(view), Some(id)) = (view.upgrade(), id) {
                send(&view.shell, PickerMsg::Delete(id));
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
        let entry = data.borrow::<Arc<Entry>>().clone();
        let label = row.show(&entry, &view.thumbnails);
        item.set_accessible_label(&label);
    });
    factory
}

impl Picker {
    /// Builds the picker, hidden.
    pub fn new(shell: &relm4::Sender<Msg>) -> Self {
        // As the launcher: exclusive, and over the whole output so that a
        // click outside the card can be seen.
        let window = layer::window(
            NAMESPACE,
            Layer::Overlay,
            KeyboardMode::Exclusive,
            Zone::Ignore,
        );
        window.add_css_class("halfling-clipboard");
        window.set_title(Some("halfling clipboard"));
        window.update_property(&[Property::Label("Clipboard history")]);
        layer::anchor(&window, &layer::ALL);
        window.set_hide_on_close(true);

        let card = gtk::Box::new(gtk::Orientation::Vertical, 8);
        card.add_css_class("clipboard-content");
        let entry = gtk::SearchEntry::new();
        entry.set_placeholder_text(Some("Search clipboard history"));
        entry.update_property(&[Property::Label("Search clipboard history")]);
        card.append(&entry);

        let status = adw::StatusPage::new();
        status.add_css_class("compact");
        status.set_vexpand(true);
        card.append(&status);

        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let selection = gtk::SingleSelection::new(Some(store.clone()));
        let list = gtk::ListView::new(Some(selection.clone()), None::<gtk::SignalListItemFactory>);
        list.add_css_class("navigation-sidebar");
        list.update_property(&[Property::Label("Clipboard entries")]);
        // The search field keeps the keyboard.
        list.set_can_focus(false);
        let scrolled = gtk::ScrolledWindow::new();
        scrolled.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scrolled.set_vexpand(true);
        scrolled.set_child(Some(&list));
        // It would be a stop for Tab at which nothing can be done.
        scrolled.set_can_focus(false);
        card.append(&scrolled);

        // Asked in the card itself: a dialog may not have a layer surface as
        // its parent.
        let clear = gtk::Button::with_label("Clear History");
        clear.set_halign(gtk::Align::End);
        card.append(&clear);
        let confirmation = Confirmation::new();
        confirmation.ask("Clear all entries that are not pinned?", "Clear");
        confirmation.root.set_visible(false);
        card.append(&confirmation.root);

        let surface = gtk::Overlay::new();
        let backdrop = gtk::Box::new(gtk::Orientation::Vertical, 0);
        surface.set_child(Some(&backdrop));
        surface.add_overlay(&card);
        surface.connect_get_child_position(|surface, card| {
            let (x, y, width, height) = place(surface.width(), surface.height());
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
            entry,
            status,
            scrolled,
            list,
            store,
            selection,
            clear,
            confirmation,
            thumbnails: Thumbnails::default(),
            made: Made::default(),
            state: RefCell::default(),
            rows: RefCell::default(),
            resetting: Cell::new(false),
            had_focus: Cell::new(false),
        });
        view.list
            .set_factory(Some(&factory(Rc::downgrade(&view), view.made.clone())));

        let weak = Rc::downgrade(&view);
        view.thumbnails.on_done(move |key, texture| {
            let Some(view) = weak.upgrade() else { return };
            for (_, row) in view.made.borrow().iter() {
                let shown = row.shown.borrow();
                if shown.as_deref().map(thumbnails::key) == Some(key) {
                    row.set_picture(texture);
                }
            }
        });

        let weak = Rc::downgrade(&view);
        view.entry.connect_changed(move |_| {
            if let Some(view) = weak.upgrade()
                && !view.resetting.get()
            {
                view.fill(Some(0));
                view.announce_count();
            }
        });

        let weak = Rc::downgrade(&view);
        view.clear.connect_clicked(move |_| {
            if let Some(view) = weak.upgrade() {
                view.confirm(true);
            }
        });
        let weak = Rc::downgrade(&view);
        view.confirmation.cancel.connect_clicked(move |_| {
            if let Some(view) = weak.upgrade() {
                view.confirm(false);
            }
        });
        let weak = Rc::downgrade(&view);
        view.confirmation.confirm.connect_clicked(move |_| {
            if let Some(view) = weak.upgrade() {
                view.confirm(false);
                send(&view.shell, PickerMsg::Clear);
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
                send(&to_shell, PickerMsg::Close);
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
            if window.is_active() {
                view.had_focus.set(true);
            } else if has_open_menu(view.entry.upcast_ref()) {
                // The field's own menu has the keyboard, and gives it back.
            } else if view.had_focus.replace(false) && window.is_visible() {
                send(&view.shell, PickerMsg::FocusLost);
            }
        });

        Self(view)
    }

    pub fn visible(&self) -> bool {
        self.0.window.is_visible()
    }

    /// Opens it, on the output niri has focused, with nothing typed.
    pub fn show(&self, state: &State) {
        if self.visible() {
            return;
        }
        let view = &self.0;
        view.had_focus.set(false);
        view.state.replace(state.clone());
        view.resetting.set(true);
        view.entry.set_text("");
        view.resetting.set(false);
        view.confirm(false);
        view.fill(Some(0));
        view.window.present();
        view.entry.grab_focus();
        view.announce_count();
    }

    pub fn hide(&self) {
        // Before hiding, so that it does not count as losing the focus.
        self.0.had_focus.set(false);
        self.0.window.set_visible(false);
    }

    /// Brings an open picker up to the state.
    pub fn update(&self, state: &State) {
        self.0.thumbnails.keep(&state.entries);
        if self.visible() {
            self.0.state.replace(state.clone());
            self.0.fill(None);
        } else {
            // Nothing of a removed entry is to stay in a hidden list.
            self.0.state.replace(State::default());
            self.0.rows.borrow_mut().clear();
            self.0.store.remove_all();
            for (_, row) in self.0.made.borrow().iter() {
                row.shown.replace(None);
            }
        }
    }
}

impl View {
    /// Makes the rows anew. Selects the one at `select`, or keeps the entry
    /// that was selected, or else its place.
    fn fill(&self, select: Option<u32>) {
        let (rows, enabled, ready, available, total) = {
            let state = self.state.borrow();
            let rows = if state.enabled {
                listed(&state.entries, &self.entry.text())
            } else {
                Vec::new()
            };
            (
                rows,
                state.enabled,
                state.ready,
                state.available,
                state.entries.len(),
            )
        };
        let before = self.selection.selected();
        let selected = self.selected().map(|entry| entry.id);
        if rows != *self.rows.borrow() {
            let items: Vec<_> = rows
                .iter()
                .cloned()
                .map(glib::BoxedAnyObject::new)
                .collect();
            self.rows.replace(rows);
            self.store.splice(0, self.store.n_items(), &items);
        }
        let empty = self.store.n_items() == 0;
        let (title, description) = if !ready {
            ("Reading the History…", "")
        } else if !enabled {
            ("History Is Off", "It can be turned on in Settings.")
        } else if total > 0 {
            ("No Results", "")
        } else if !available {
            (
                "No Clipboard Access",
                "The compositor does not let the history be kept.",
            )
        } else {
            ("Nothing Copied Yet", "")
        };
        self.status.set_title(title);
        self.status
            .set_description((!description.is_empty()).then_some(description));
        self.status.set_visible(empty);
        self.scrolled.set_visible(!empty);
        self.clear
            .set_sensitive(self.state.borrow().entries.iter().any(|e| !e.pinned));
        if !empty {
            let at = select.unwrap_or_else(|| {
                let kept =
                    selected.and_then(|id| self.rows.borrow().iter().position(|e| e.id == id));
                kept.map_or(before.min(self.store.n_items() - 1), |at| at as u32)
            });
            if select == Some(0) {
                self.scrolled.vadjustment().set_value(0.0);
            }
            self.select(at);
        }
    }

    /// Shows or puts away the question whether to clear.
    fn confirm(&self, asking: bool) {
        self.clear.set_visible(!asking);
        self.confirmation.root.set_visible(asking);
        if asking {
            self.confirmation.cancel.grab_focus();
        } else if self.window.is_visible() {
            self.entry.grab_focus();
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

    fn selected(&self) -> Option<Arc<Entry>> {
        let at = usize::try_from(self.selection.selected()).ok()?;
        self.rows.borrow().get(at).cloned()
    }

    fn announce(&self, message: &str) {
        if self.window.is_visible() {
            self.window
                .announce(message, gtk::AccessibleAnnouncementPriority::Medium);
        }
    }

    fn announce_count(&self) {
        self.announce(&match self.store.n_items() {
            0 => self.status.title().to_string(),
            1 => "1 entry".to_owned(),
            n => format!("{n} entries"),
        });
    }

    fn move_by(&self, step: i64) {
        let at = i64::from(self.selection.selected()) + step;
        let Ok(at) = u32::try_from(at) else { return };
        if at < self.store.n_items() {
            self.select(at);
            // The focus stays in the field, so the row has to be said.
            if let Some(entry) = self.selected() {
                self.announce(&describe(&entry).label);
            }
        }
    }

    /// Whether the key was taken.
    fn key(&self, key: gdk::Key, modifiers: gdk::ModifierType) -> bool {
        use gdk::Key as K;
        if has_open_menu(self.entry.upcast_ref()) {
            return false;
        }
        let control = modifiers.contains(gdk::ModifierType::CONTROL_MASK);
        let key = match key {
            K::Up | K::KP_Up => Key::Up,
            K::Down | K::KP_Down => Key::Down,
            K::Return | K::KP_Enter | K::ISO_Enter => Key::Enter,
            K::Escape => Key::Escape,
            K::Delete | K::KP_Delete => Key::Delete,
            K::n | K::N => Key::N,
            K::p | K::P => Key::P,
            K::d | K::D => Key::D,
            _ => return false,
        };
        let text = self.entry.text();
        let in_search = gtk::prelude::GtkWindowExt::focus(&self.window)
            .is_some_and(|focus| focus.is_ancestor(&self.entry));
        let context = Context {
            in_search,
            query_empty: text.is_empty(),
            nothing_to_delete: self.entry.selection_bounds().is_none()
                && usize::try_from(self.entry.position())
                    .is_ok_and(|at| at == text.chars().count()),
            confirming: self.confirmation.root.is_visible(),
        };
        let Some(act) = keys::act(key, control, context) else {
            return false;
        };
        match act {
            Act::Previous => self.move_by(-1),
            Act::Next => self.move_by(1),
            Act::Choose => {
                if let Some(entry) = self.selected() {
                    send(&self.shell, PickerMsg::Choose(entry.id));
                }
            }
            Act::Remove => {
                if let Some(entry) = self.selected() {
                    send(&self.shell, PickerMsg::Delete(entry.id));
                    self.announce("Deleted");
                }
            }
            Act::Pin => {
                if let Some(entry) = self.selected() {
                    send(&self.shell, PickerMsg::Pin(entry.id, !entry.pinned));
                    self.announce(if entry.pinned { "Unpinned" } else { "Pinned" });
                }
            }
            Act::ClearQuery => self.entry.set_text(""),
            Act::Cancel => self.confirm(false),
            Act::Close => send(&self.shell, PickerMsg::Close),
        }
        true
    }
}
