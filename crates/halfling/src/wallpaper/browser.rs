//! The wallpaper browser: a sheet along the bottom of the output, so that the
//! picture chosen can be seen above it on the real background. It searches the
//! folders and says what was chosen; the shell previews and keeps it.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::Arc;

use gtk::accessible::Property;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use halfling_config::capture::Dirs;
use halfling_config::wallpaper::{
    DEFAULT_DIRECTORIES, DEFAULT_SEED, Fit, GENERATED, Pick, Selection, another_seed,
};
use halfling_config::{Accent, Wallpaper};
use halfling_screen::picture;
use halfling_services::wallpaper::{Found, Limits, Places, Scan, scan};
use relm4::adw;

use super::thumbnails::{self, Thumbnails};
use crate::app::{Msg, WallpaperMsg};
use crate::layer::{self, KeyboardMode, Layer, Zone};

const NAMESPACE: &str = "halfling-wallpapers";
/// A tile's picture, in logical pixels.
const TILE: (i32, i32) = (140, 88);
/// The widest and highest the sheet gets, and its distance from the edges.
const WIDTH: i32 = 720;
const HEIGHT: i32 = 460;
const EDGE: i32 = 8;

/// What the browser asks of the shell.
#[derive(Debug, Clone)]
pub enum BrowserMsg {
    /// Show this without keeping it.
    Preview(Selection),
    Apply(Selection),
    /// Back to what it was, and close.
    Cancel,
    AddFolder,
    /// Take this entry out of `wallpaper.directories`.
    RemoveFolder(String),
    /// Put the standard folders back in it.
    AddStandardFolders,
    OpenFolder(Option<PathBuf>),
    /// The keyboard focus went elsewhere.
    FocusLost,
}

fn send(shell: &relm4::Sender<Msg>, message: BrowserMsg) {
    // Fails only during shutdown.
    let _ = shell.send(Msg::Wallpaper(Box::new(WallpaperMsg::Browser(message))));
}

/// What the browser opens with.
pub struct Opening {
    /// As the files say, without any preview.
    pub config: Wallpaper,
    pub dark: bool,
    pub outputs: Vec<String>,
    pub places: Places,
    pub dirs: Dirs,
    pub accent: Accent,
}

/// halfling's own wallpaper, listed first.
fn own_entry() -> Arc<Found> {
    Arc::new(Found {
        name: "halfling".into(),
        path: GENERATED.into(),
        dark: None,
        folder: PathBuf::new(),
    })
}

/// Where the sheet goes on a surface of this size, `natural` being the height
/// of a sheet that is put away but for its buttons.
pub fn place(width: i32, height: i32, natural: Option<i32>) -> (i32, i32, i32, i32) {
    let wide = WIDTH.min(width - 2 * EDGE).max(1);
    // A fifth of the screen at least stays clear, to see the picture in.
    let high = natural.unwrap_or_else(|| HEIGHT.min(height * 4 / 5));
    let high = high.min(height - 2 * EDGE).max(1);
    ((width - wide) / 2, height - high - EDGE, wide, high)
}

/// How many tiles go side by side in a sheet this wide.
pub fn columns(width: i32) -> u32 {
    ((width - 24) / (TILE.0 + 12)).clamp(2, 6) as u32
}

/// The pictures a search and a folder leave.
pub fn matching<'a>(
    pictures: &'a [Arc<Found>],
    query: &str,
    folder: Option<&'a Path>,
) -> impl Iterator<Item = &'a Arc<Found>> {
    let query = query.trim().to_lowercase();
    pictures.iter().filter(move |found| {
        folder.is_none_or(|folder| found.folder == folder)
            && (query.is_empty()
                || found.name.to_lowercase().contains(&query)
                || found
                    .path
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().to_lowercase().contains(&query)))
    })
}

/// A name for each folder: its own, with its parent's where two share one.
pub fn folder_names<'a>(folders: impl Iterator<Item = &'a Path>) -> BTreeMap<PathBuf, String> {
    let own = |path: &Path| {
        path.file_name()
            .map_or_else(|| "/".into(), |name| name.to_string_lossy().into_owned())
    };
    let folders: std::collections::BTreeSet<&Path> = folders.collect();
    folders
        .iter()
        .map(|folder| {
            let name = own(folder);
            let shared = folders.iter().filter(|other| own(other) == name).count() > 1;
            let name = match folder.parent().filter(|_| shared) {
                Some(parent) => format!("{}/{name}", own(parent)),
                None => name,
            };
            (folder.to_path_buf(), name)
        })
        .collect()
}

/// The widgets of one tile, which is used again for others.
#[derive(Clone)]
struct Tile {
    root: gtk::Box,
    picture: gtk::Picture,
    missing: gtk::Image,
    check: gtk::Image,
    name: gtk::Label,
    path: Rc<RefCell<Option<PathBuf>>>,
}

/// What a screen reader says for a tile.
fn spoken(found: &Found, marked: bool) -> String {
    let pair = if found.dark.is_some() {
        ", light and dark"
    } else {
        ""
    };
    let current = if marked { ", current" } else { "" };
    format!("{}{pair}{current}", found.name)
}

impl Tile {
    fn new() -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 4);
        root.add_css_class("wallpaper-tile");
        let picture = gtk::Picture::new();
        picture.set_content_fit(gtk::ContentFit::Cover);
        picture.set_can_shrink(true);
        let missing = gtk::Image::from_icon_name("image-x-generic-symbolic");
        missing.set_pixel_size(32);
        let check = gtk::Image::from_icon_name("object-select-symbolic");
        check.add_css_class("wallpaper-check");
        check.set_halign(gtk::Align::End);
        check.set_valign(gtk::Align::End);
        let frame = gtk::Overlay::new();
        let size = gtk::Box::new(gtk::Orientation::Vertical, 0);
        size.set_size_request(TILE.0, TILE.1);
        frame.set_child(Some(&size));
        frame.add_overlay(&missing);
        frame.add_overlay(&picture);
        frame.add_overlay(&check);
        frame.set_overflow(gtk::Overflow::Hidden);
        frame.add_css_class("wallpaper-frame");
        let name = gtk::Label::new(None);
        name.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        name.set_max_width_chars(14);
        name.add_css_class("caption");
        root.append(&frame);
        root.append(&name);
        Self {
            root,
            picture,
            missing,
            check,
            name,
            path: Rc::default(),
        }
    }

    fn set_picture(&self, texture: Option<&gdk::Texture>) {
        self.picture.set_paintable(texture);
        self.missing.set_visible(texture.is_none());
    }
}

type Made = Rc<RefCell<Vec<(glib::WeakRef<gtk::ListItem>, Tile)>>>;

struct View {
    shell: relm4::Sender<Msg>,
    window: gtk::Window,
    surface: gtk::Overlay,
    search: gtk::SearchEntry,
    chips_scroll: gtk::ScrolledWindow,
    chips: gtk::Box,
    status: adw::StatusPage,
    scrolled: gtk::ScrolledWindow,
    grid: gtk::GridView,
    store: gio::ListStore,
    selection: gtk::SingleSelection,
    fit: gtk::DropDown,
    output: gtk::DropDown,
    peek: gtk::ToggleButton,
    thumbnails: Thumbnails,
    /// The folders of the config, in their popover.
    listed: gtk::Box,
    popover: gtk::Popover,
    made: Made,
    /// `None` while the folders are being searched.
    pictures: RefCell<Option<Vec<Arc<Found>>>>,
    folder: RefCell<Option<PathBuf>>,
    opening: RefCell<Option<Opening>>,
    picked: RefCell<Option<Arc<Found>>>,
    /// The fit, if it has been changed.
    chosen_fit: Cell<Option<Fit>>,
    chosen_seed: Cell<Option<u32>>,
    /// Another arrangement, and the shipped one.
    arrangements: [gtk::Button; 2],
    open: gtk::Button,
    /// Which search the next answer belongs to.
    search_number: Cell<u64>,
    /// Widgets are being set; that is not the user changing them.
    syncing: Cell<bool>,
    had_focus: Cell<bool>,
}

pub struct Browser(Rc<View>);

/// Whether something of the window's own, a menu, has the keyboard.
fn has_open_menu(widget: &gtk::Widget) -> bool {
    std::iter::successors(widget.first_child(), WidgetExt::next_sibling)
        .any(|child| (child.is::<gtk::Popover>() && child.is_visible()) || has_open_menu(&child))
}

fn icon_button(icon: &str, name: &str) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon);
    button.set_tooltip_text(Some(name));
    button.update_property(&[Property::Label(name)]);
    button
}

fn factory(view: Weak<View>, made: Made) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    let (owner, tiles) = (view.clone(), made.clone());
    factory.connect_setup(move |_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let tile = Tile::new();
        item.set_child(Some(&tile.root));
        let tap = gtk::GestureClick::new();
        let (owner, tapped) = (owner.clone(), item.downgrade());
        tap.connect_released(move |_, presses, _, _| {
            if let (1, Some(view), Some(item)) = (presses, owner.upgrade(), tapped.upgrade()) {
                view.choose(item.position());
            }
        });
        tile.root.add_controller(tap);
        let mut tiles = tiles.borrow_mut();
        tiles.retain(|(item, _)| item.upgrade().is_some());
        tiles.push((item.downgrade(), tile));
    });
    let (owner, tiles) = (view.clone(), made.clone());
    factory.connect_bind(move |_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let (Some(view), Some(data)) = (
            owner.upgrade(),
            item.item().and_downcast::<glib::BoxedAnyObject>(),
        ) else {
            return;
        };
        let Some(tile) = tile_of(&tiles, item) else {
            return;
        };
        let found = data.borrow::<Arc<Found>>().clone();
        tile.path.replace(Some(found.path.clone()));
        tile.name.set_label(&found.name);
        let marked = view.marked().is_some_and(|path| path == found.path);
        tile.check.set_visible(marked);
        let texture = view.thumbnails.get(&found.path);
        tile.set_picture(texture.flatten().as_ref());
        item.set_accessible_label(&spoken(&found, marked));
    });
    factory.connect_unbind(move |_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        if let (Some(view), Some(tile)) = (view.upgrade(), tile_of(&made, item)) {
            if let Some(path) = tile.path.take() {
                view.thumbnails.unwanted(&path);
            }
            tile.picture.set_paintable(None::<&gdk::Paintable>);
        }
    });
    factory
}

fn tile_of(made: &Made, item: &gtk::ListItem) -> Option<Tile> {
    made.borrow()
        .iter()
        .find(|(known, _)| known.upgrade().as_ref() == Some(item))
        .map(|(_, tile)| tile.clone())
}

impl Browser {
    /// Builds the browser, hidden.
    pub fn new(shell: &relm4::Sender<Msg>) -> Self {
        let window = layer::window(
            NAMESPACE,
            Layer::Overlay,
            KeyboardMode::Exclusive,
            Zone::Ignore,
        );
        window.add_css_class("halfling-wallpapers");
        window.set_title(Some("halfling wallpapers"));
        window.update_property(&[Property::Label("Wallpapers")]);
        layer::anchor(&window, &layer::ALL);
        window.set_hide_on_close(true);

        let card = gtk::Box::new(gtk::Orientation::Vertical, 6);
        card.add_css_class("wallpapers-content");

        let search = gtk::SearchEntry::new();
        search.set_placeholder_text(Some("Search wallpapers"));
        search.update_property(&[Property::Label("Search wallpapers")]);
        search.set_key_capture_widget(Some(&window));
        card.append(&search);

        let chips = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let chips_scroll = gtk::ScrolledWindow::new();
        chips_scroll.set_policy(gtk::PolicyType::External, gtk::PolicyType::Never);
        chips_scroll.set_propagate_natural_height(true);
        chips_scroll.set_child(Some(&chips));
        card.append(&chips_scroll);

        let status = adw::StatusPage::new();
        status.add_css_class("compact");
        status.set_vexpand(true);
        card.append(&status);

        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let selection = gtk::SingleSelection::new(Some(store.clone()));
        let grid = gtk::GridView::new(Some(selection.clone()), None::<gtk::SignalListItemFactory>);
        // Not `single-click-activate`: that also selects whatever the pointer rests
        // on, and takes the selection from the arrow keys.
        grid.add_css_class("navigation-sidebar");
        grid.update_property(&[Property::Label("Pictures")]);
        let scrolled = gtk::ScrolledWindow::new();
        scrolled.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scrolled.set_vexpand(true);
        scrolled.set_child(Some(&grid));
        card.append(&scrolled);

        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let labels: Vec<&str> = Fit::ALL.map(Fit::label).into();
        let fit = gtk::DropDown::from_strings(&labels);
        fit.update_property(&[Property::Label("Fit")]);
        let output = gtk::DropDown::from_strings(&["All Displays"]);
        output.update_property(&[Property::Label("Display")]);
        let folders = gtk::MenuButton::new();
        folders.set_icon_name("folder-new-symbolic");
        folders.set_tooltip_text(Some("Folders"));
        folders.update_property(&[Property::Label("Folders")]);
        let listed = gtk::Box::new(gtk::Orientation::Vertical, 4);
        let listed_scroll = gtk::ScrolledWindow::new();
        listed_scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        listed_scroll.set_propagate_natural_height(true);
        listed_scroll.set_max_content_height(220);
        listed_scroll.set_child(Some(&listed));
        let popover = gtk::Popover::new();
        popover.set_child(Some(&listed_scroll));
        folders.set_popover(Some(&popover));
        let open = icon_button("folder-open-symbolic", "Open Folder");
        let another = icon_button("view-refresh-symbolic", "New Arrangement");
        let shipped = icon_button("edit-undo-symbolic", "Default Arrangement");
        let peek = gtk::ToggleButton::new();
        peek.set_icon_name("view-reveal-symbolic");
        peek.set_tooltip_text(Some("See the Picture"));
        peek.update_property(&[Property::Label("See the picture")]);
        let cancel = gtk::Button::with_label("Cancel");
        let apply = gtk::Button::with_label("Apply");
        apply.add_css_class("suggested-action");
        let space = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        space.set_hexpand(true);
        for widget in [
            fit.upcast_ref::<gtk::Widget>(),
            output.upcast_ref(),
            folders.upcast_ref(),
            open.upcast_ref(),
            another.upcast_ref(),
            shipped.upcast_ref(),
            peek.upcast_ref(),
            space.upcast_ref(),
            cancel.upcast_ref(),
            apply.upcast_ref(),
        ] {
            actions.append(widget);
        }
        card.append(&actions);

        let surface = gtk::Overlay::new();
        let backdrop = gtk::Box::new(gtk::Orientation::Vertical, 0);
        surface.set_child(Some(&backdrop));
        surface.add_overlay(&card);
        let peeking = peek.downgrade();
        surface.connect_get_child_position(move |surface, card| {
            let (.., wide, _) = place(surface.width(), surface.height(), None);
            let (least_width, ..) = card.measure(gtk::Orientation::Horizontal, -1);
            let natural = peeking
                .upgrade()
                .filter(|peek| peek.is_active())
                .map(|_| card.measure(gtk::Orientation::Vertical, wide).1);
            let (x, y, width, height) = place(surface.width(), surface.height(), natural);
            let width = width.max(least_width);
            let (least_height, ..) = card.measure(gtk::Orientation::Vertical, width);
            let height = height.max(least_height);
            let y = y.min(surface.height() - height).max(0);
            Some(gdk::Rectangle::new(x, y, width, height))
        });
        window.set_child(Some(&surface));
        window.set_application(Some(&relm4::main_application()));

        let view = Rc::new(View {
            shell: shell.clone(),
            window,
            surface,
            search,
            chips_scroll,
            chips,
            status,
            scrolled,
            grid,
            store,
            selection,
            fit,
            output,
            peek,
            thumbnails: Thumbnails::default(),
            listed,
            popover,
            made: Made::default(),
            pictures: RefCell::default(),
            folder: RefCell::default(),
            opening: RefCell::default(),
            picked: RefCell::default(),
            chosen_fit: Cell::default(),
            chosen_seed: Cell::default(),
            arrangements: [another.clone(), shipped.clone()],
            open: open.clone(),
            search_number: Cell::default(),
            syncing: Cell::default(),
            had_focus: Cell::default(),
        });
        view.grid
            .set_factory(Some(&factory(Rc::downgrade(&view), view.made.clone())));
        connect(&view, &card, &cancel, &apply, &open);
        Self(view)
    }

    pub fn visible(&self) -> bool {
        self.0.window.is_visible()
    }

    /// Opens it, on the output niri has focused.
    pub fn show(&self, opening: Opening) {
        if self.visible() {
            return;
        }
        let view = &self.0;
        view.had_focus.set(false);
        view.syncing.set(true);
        view.search.set_text("");
        view.peek.set_active(false);
        let mut names = vec!["All Displays"];
        names.extend(opening.outputs.iter().map(String::as_str));
        view.output.set_model(Some(&gtk::StringList::new(&names)));
        view.output.set_selected(0);
        // With one display there is nothing to choose.
        view.output.set_visible(opening.outputs.len() > 1);
        view.syncing.set(false);
        view.picked.replace(None);
        view.chosen_fit.set(None);
        view.chosen_seed.set(None);
        view.thumbnails.set_generated(thumbnails::generated_spec(
            opening.config.seed,
            opening.accent,
        ));
        view.folder.replace(None);
        view.pictures.replace(None);
        let places = opening.places.clone();
        view.opening.replace(Some(opening));
        view.show_fit();
        view.fill_folders();
        view.fill_chips();
        view.fill();
        view.window.present();
        view.search.grab_focus();
        thumbnails::clean();
        view.scan(places);
    }

    /// The list of folders has changed while the browser is up.
    pub fn set_folders(&self, directories: Vec<String>, places: Places) {
        let view = &self.0;
        if let Some(opening) = view.opening.borrow_mut().as_mut() {
            opening.config.directories = directories;
            opening.places = places.clone();
        }
        view.popover.popdown();
        view.fill_folders();
        view.folder.replace(None);
        view.pictures.replace(None);
        view.fill_chips();
        view.fill();
        view.scan(places);
    }

    pub fn hide(&self) {
        let view = &self.0;
        if !self.visible() {
            return;
        }
        // Before hiding, so that it does not count as losing the focus.
        view.had_focus.set(false);
        view.window.set_visible(false);
        view.store.remove_all();
        view.pictures.replace(None);
        view.thumbnails.forget();
    }

    /// The folder to be shown in a file manager.
    pub fn folder(&self) -> Option<PathBuf> {
        let view = &self.0;
        view.folder.borrow().clone().or_else(|| {
            let marked = view.marked()?;
            marked.parent().map(Path::to_owned)
        })
    }
}

fn connect(
    view: &Rc<View>,
    card: &gtk::Box,
    cancel: &gtk::Button,
    apply: &gtk::Button,
    open: &gtk::Button,
) {
    let weak = Rc::downgrade(view);
    view.thumbnails.connect(
        {
            let weak = weak.clone();
            move |path, texture| {
                let Some(view) = weak.upgrade() else { return };
                for (_, tile) in view.made.borrow().iter() {
                    if tile.path.borrow().as_deref() == Some(path) {
                        tile.set_picture(texture);
                    }
                }
            }
        },
        move |path| weak.upgrade().is_some_and(|view| view.on_screen(path)),
    );

    let weak = Rc::downgrade(view);
    view.search.connect_changed(move |_| {
        if let Some(view) = weak.upgrade()
            && !view.syncing.get()
        {
            view.fill();
            view.announce_count();
        }
    });

    let weak = Rc::downgrade(view);
    view.grid.connect_activate(move |_, at| {
        if let Some(view) = weak.upgrade() {
            view.choose(at);
        }
    });

    let weak = Rc::downgrade(view);
    view.fit.connect_selected_notify(move |fit| {
        let Some(view) = weak.upgrade() else { return };
        if view.syncing.get() {
            return;
        }
        view.chosen_fit
            .set(Fit::ALL.get(fit.selected() as usize).copied());
        send(&view.shell, BrowserMsg::Preview(view.selected_so_far()));
    });

    let weak = Rc::downgrade(view);
    view.output.connect_selected_notify(move |_| {
        let Some(view) = weak.upgrade() else { return };
        if view.syncing.get() {
            return;
        }
        view.show_fit();
        view.mark();
        send(&view.shell, BrowserMsg::Preview(view.selected_so_far()));
    });

    let weak = Rc::downgrade(view);
    view.peek.connect_toggled(move |peek| {
        let Some(view) = weak.upgrade() else { return };
        let away = peek.is_active();
        view.search.set_visible(!away);
        view.chips_scroll.set_visible(!away);
        view.fill_visibility();
        view.surface.queue_allocate();
    });

    let message = |button: &gtk::Button, make: fn(&View) -> BrowserMsg| {
        let weak = Rc::downgrade(view);
        button.connect_clicked(move |_| {
            if let Some(view) = weak.upgrade() {
                let message = make(&view);
                send(&view.shell, message);
            }
        });
    };
    let [another, shipped] = &view.arrangements;
    for (button, pick_another) in [(another, true), (shipped, false)] {
        let weak = Rc::downgrade(view);
        button.connect_clicked(move |_| {
            if let Some(view) = weak.upgrade() {
                view.arrange(pick_another);
            }
        });
    }

    message(cancel, |_| BrowserMsg::Cancel);
    message(apply, |view| BrowserMsg::Apply(view.selected_so_far()));
    message(open, |view| {
        let marked = view.marked();
        let folder = view
            .folder
            .borrow()
            .clone()
            .or_else(|| marked.as_deref().and_then(Path::parent).map(Path::to_owned));
        BrowserMsg::OpenFolder(folder)
    });

    // A click beside the sheet is Cancel, as beside the other surfaces.
    let press = gtk::GestureClick::new();
    press.set_button(0);
    let to_shell = view.shell.clone();
    let (outer, inner) = (view.surface.downgrade(), card.downgrade());
    press.connect_released(move |_, _, x, y| {
        let (Some(surface), Some(card)) = (outer.upgrade(), inner.upgrade()) else {
            return;
        };
        let on_card = card.compute_bounds(&surface).is_some_and(|bounds| {
            bounds.contains_point(&gtk::graphene::Point::new(x as f32, y as f32))
        });
        if !on_card {
            send(&to_shell, BrowserMsg::Cancel);
        }
    });
    view.surface.add_controller(press);

    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let weak = Rc::downgrade(view);
    keys.connect_key_pressed(move |_, key, _, _| match weak.upgrade() {
        Some(view) if view.key(key) => glib::Propagation::Stop,
        _ => glib::Propagation::Proceed,
    });
    view.window.add_controller(keys);

    let weak = Rc::downgrade(view);
    view.window.connect_is_active_notify(move |window| {
        let Some(view) = weak.upgrade() else { return };
        if window.is_active() {
            view.had_focus.set(true);
        } else if has_open_menu(window.upcast_ref()) {
            // A drop-down's list has the keyboard, and gives it back.
        } else if view.had_focus.replace(false) && window.is_visible() {
            send(&view.shell, BrowserMsg::FocusLost);
        }
    });
}

impl View {
    fn output_name(&self) -> Option<String> {
        let at = (self.output.selected() as usize).checked_sub(1)?;
        self.opening.borrow().as_ref()?.outputs.get(at).cloned()
    }

    fn selected_so_far(&self) -> Selection {
        let pick = self.picked.borrow().as_ref().and_then(|found| {
            let light = found.path.to_str()?.to_owned();
            Some(match found.dark.as_deref().and_then(Path::to_str) {
                Some(dark) => Pick::Pair(light, dark.to_owned()),
                None => Pick::Both(light),
            })
        });
        Selection {
            output: self.output_name(),
            pick,
            fit: self.chosen_fit.get(),
            color: None,
            seed: self.chosen_seed.get(),
        }
    }

    /// Picks the generated wallpaper in another arrangement, or in the shipped
    /// one.
    fn arrange(&self, another: bool) {
        let now = self.seed();
        let seed = if another {
            another_seed(now, glib::random_int())
        } else {
            DEFAULT_SEED
        };
        self.chosen_seed.set(Some(seed));
        self.picked.replace(Some(own_entry()));
        if let Some(accent) = self.opening.borrow().as_ref().map(|o| o.accent) {
            self.thumbnails
                .set_generated(thumbnails::generated_spec(seed, accent));
        }
        let texture = self.thumbnails.get(Path::new(GENERATED)).flatten();
        for (_, tile) in self.made.borrow().iter() {
            if tile.path.borrow().as_deref() == Some(Path::new(GENERATED)) {
                tile.set_picture(texture.as_ref());
            }
        }
        self.mark();
        self.announce(if another {
            "Previewing a new arrangement"
        } else {
            "Previewing the default arrangement"
        });
        send(&self.shell, BrowserMsg::Preview(self.selected_so_far()));
    }

    /// The arrangement on show.
    fn seed(&self) -> u32 {
        let configured = self.opening.borrow().as_ref().map(|o| o.config.seed);
        self.chosen_seed
            .get()
            .or(configured)
            .unwrap_or(DEFAULT_SEED)
    }

    /// The buttons that go with what is marked: the generated wallpaper has
    /// arrangements, a picture has a fit and a folder.
    fn fill_actions(&self) {
        let own = self.marked().as_deref() == Some(Path::new(GENERATED));
        for button in &self.arrangements {
            button.set_visible(own);
        }
        self.fit.set_visible(!own);
        self.open.set_visible(!own);
    }

    /// The file marked as current: the one picked, or what is configured for
    /// the display chosen, in the style in use.
    fn marked(&self) -> Option<PathBuf> {
        if let Some(found) = self.picked.borrow().as_ref() {
            return Some(found.path.clone());
        }
        let opening = self.opening.borrow();
        let opening = opening.as_ref()?;
        let output = self.output_name();
        let choice = opening
            .config
            .choice(output.as_deref(), opening.dark, &opening.dirs);
        if choice.generated.is_some() {
            return Some(GENERATED.into());
        }
        let shown = choice.picture?;
        // A pair is listed by its light picture.
        let pictures = self.pictures.borrow();
        let pair = pictures
            .iter()
            .flatten()
            .find(|found| found.dark.as_deref() == Some(&shown));
        Some(pair.map_or(shown, |found| found.path.clone()))
    }

    fn mark(&self) {
        self.fill_actions();
        let marked = self.marked();
        for (item, tile) in self.made.borrow().iter() {
            let is_marked = tile.path.borrow().is_some() && *tile.path.borrow() == marked;
            tile.check.set_visible(is_marked);
            if let Some(item) = item.upgrade()
                && let Some(found) = self.item(item.position())
            {
                item.set_accessible_label(&spoken(&found, is_marked));
            }
        }
    }

    fn show_fit(&self) {
        if self.chosen_fit.get().is_some() {
            return;
        }
        let output = self.output_name();
        let fit = self
            .opening
            .borrow()
            .as_ref()
            .map(|opening| opening.config.fit_for(output.as_deref()))
            .unwrap_or_default();
        let at = Fit::ALL.iter().position(|known| *known == fit).unwrap_or(0);
        self.syncing.set(true);
        self.fit.set_selected(at as u32);
        self.syncing.set(false);
    }

    fn choose(&self, at: u32) {
        let Some(found) = self.item(at) else { return };
        self.picked.replace(Some(found.clone()));
        self.mark();
        self.announce(&format!("Previewing {}", found.name));
        send(&self.shell, BrowserMsg::Preview(self.selected_so_far()));
    }

    fn item(&self, at: u32) -> Option<Arc<Found>> {
        let data = self.store.item(at).and_downcast::<glib::BoxedAnyObject>()?;
        Some(data.borrow::<Arc<Found>>().clone())
    }

    /// Searches `places` on another thread and shows what is there.
    fn scan(self: &Rc<Self>, places: Places) {
        let view = self;
        let number = view.search_number.get() + 1;
        view.search_number.set(number);
        let extensions = picture::extensions();
        let weak = Rc::downgrade(view);
        glib::spawn_future_local(async move {
            let found: Scan =
                gio::spawn_blocking(move || scan(&places, &extensions, Limits::default()))
                    .await
                    .unwrap_or_default();
            let Some(view) = weak.upgrade() else { return };
            if view.search_number.get() != number || !view.window.is_visible() {
                return;
            }
            if found.cut_short {
                log::warn!("there are too many pictures; only some are offered");
            }
            // A path the config cannot hold cannot be chosen.
            let usable = |path: &Path| {
                path.to_str()
                    .is_some_and(|p| !p.chars().any(char::is_control))
            };
            let pictures = found
                .pictures
                .into_iter()
                .filter(|p| usable(&p.path) && p.dark.as_deref().is_none_or(usable))
                .map(Arc::new)
                .collect();
            view.pictures.replace(Some(pictures));
            view.fill_chips();
            view.fill();
            view.announce_count();
        });
    }

    /// The folders of the config, each with a button that takes it off the
    /// list after asking. Nothing on disk is touched.
    fn fill_folders(self: &Rc<Self>) {
        while let Some(child) = self.listed.first_child() {
            self.listed.remove(&child);
        }
        let directories = match self.opening.borrow().as_ref() {
            Some(opening) => opening.config.directories.clone(),
            None => return,
        };
        for entry in &directories {
            self.listed.append(&self.folder_row(entry));
        }
        let button = |label: &str, make: fn() -> BrowserMsg| {
            let button = gtk::Button::with_label(label);
            button.set_height_request(36);
            let weak = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(view) = weak.upgrade() {
                    view.popover.popdown();
                    send(&view.shell, make());
                }
            });
            self.listed.append(&button);
        };
        button("Add Folder…", || BrowserMsg::AddFolder);
        if !directories.iter().any(|d| d == DEFAULT_DIRECTORIES) {
            button("Add Standard Folders", || BrowserMsg::AddStandardFolders);
        }
    }

    fn folder_row(self: &Rc<Self>, entry: &str) -> gtk::Box {
        let name = if entry == DEFAULT_DIRECTORIES {
            "Standard folders"
        } else {
            entry
        };
        let row = gtk::Box::new(gtk::Orientation::Vertical, 4);
        let shown = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let label = gtk::Label::new(Some(name));
        label.set_hexpand(true);
        label.set_xalign(0.0);
        label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        label.set_width_chars(28);
        label.set_max_width_chars(28);
        shown.append(&label);
        let remove = icon_button(
            "list-remove-symbolic",
            &format!("Remove {name} from the list"),
        );
        remove.set_size_request(36, 36);
        shown.append(&remove);
        row.append(&shown);

        let asked = gtk::Box::new(gtk::Orientation::Vertical, 6);
        let question = gtk::Label::new(Some("Remove from the list? Files are kept."));
        question.set_xalign(0.0);
        question.add_css_class("caption");
        let keep = gtk::Button::with_label("Keep");
        let confirm = gtk::Button::with_label("Remove");
        confirm.add_css_class("destructive-action");
        let answers = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        answers.set_homogeneous(true);
        for answer in [&keep, &confirm] {
            answer.set_hexpand(true);
            answers.append(answer);
        }
        asked.append(&question);
        asked.append(&answers);
        asked.set_visible(false);
        row.append(&asked);

        let question = asked.downgrade();
        let keeping = keep.downgrade();
        remove.connect_clicked(move |_| {
            if let Some(asked) = question.upgrade() {
                asked.set_visible(true);
            }
            if let Some(keep) = keeping.upgrade() {
                keep.grab_focus();
            }
        });
        let question = asked.downgrade();
        keep.connect_clicked(move |_| {
            if let Some(asked) = question.upgrade() {
                asked.set_visible(false);
            }
        });
        let (weak, entry) = (Rc::downgrade(self), entry.to_owned());
        confirm.connect_clicked(move |_| {
            if let Some(view) = weak.upgrade() {
                send(&view.shell, BrowserMsg::RemoveFolder(entry.clone()));
            }
        });
        row
    }

    fn fill_chips(self: &Rc<Self>) {
        while let Some(child) = self.chips.first_child() {
            self.chips.remove(&child);
        }
        let pictures = self.pictures.borrow();
        let folders = folder_names(pictures.iter().flatten().map(|p| p.folder.as_path()));
        // With one folder there is nothing to filter by.
        self.chips_scroll
            .set_visible(folders.len() > 1 && !self.peek.is_active());
        let all = gtk::ToggleButton::with_label("All");
        all.set_active(true);
        let weak = Rc::downgrade(self);
        let filter = move |chip: &gtk::ToggleButton, folder: Option<PathBuf>| {
            let weak = weak.clone();
            chip.connect_toggled(move |chip| {
                if let Some(view) = weak.upgrade()
                    && chip.is_active()
                {
                    view.folder.replace(folder.clone());
                    view.fill();
                    view.announce_count();
                }
            });
        };
        filter(&all, None);
        self.chips.append(&all);
        for (folder, name) in folders {
            let chip = gtk::ToggleButton::with_label(&name);
            chip.set_group(Some(&all));
            filter(&chip, Some(folder));
            self.chips.append(&chip);
        }
    }

    /// Makes the tiles anew, by the search and the folder.
    fn fill(&self) {
        let own = own_entry();
        let items: Vec<_> = {
            let pictures = self.pictures.borrow();
            let folder = self.folder.borrow();
            let pictures = pictures.as_deref().unwrap_or_default();
            let search = self.search.text();
            let first = matching(std::slice::from_ref(&own), &search, folder.as_deref());
            first
                .chain(matching(pictures, &search, folder.as_deref()))
                .cloned()
                .map(glib::BoxedAnyObject::new)
                .collect()
        };
        let (wide, ..) = {
            let width = self.surface.width();
            let width = if width > 0 { width } else { WIDTH };
            (place(width, HEIGHT, None).2,)
        };
        let across = columns(wide);
        // The largest first, so that the two never cross.
        self.grid.set_max_columns(across);
        self.grid.set_min_columns(across);
        self.store.splice(0, self.store.n_items(), &items);
        let (title, description) = match self.pictures.borrow().as_ref() {
            None => ("Looking for Pictures…", ""),
            Some(all) if all.is_empty() => ("No Pictures", "Add a folder with pictures in it."),
            Some(_) => ("No Results", ""),
        };
        self.status.set_title(title);
        self.status
            .set_description((!description.is_empty()).then_some(description));
        self.fill_visibility();
        self.fill_actions();
        if self.store.n_items() > 0 {
            let marked = self.marked();
            let at = (0..self.store.n_items())
                .find(|&at| self.item(at).map(|f| f.path.clone()) == marked)
                .unwrap_or(0);
            self.selection.set_selected(at);
            self.grid.scroll_to(at, gtk::ListScrollFlags::NONE, None);
        }
    }

    fn fill_visibility(&self) {
        let (empty, away) = (self.store.n_items() == 0, self.peek.is_active());
        self.status.set_visible(empty && !away);
        self.scrolled.set_visible(!empty && !away);
    }

    fn on_screen(&self, path: &Path) -> bool {
        self.made.borrow().iter().any(|(_, tile)| {
            tile.path.borrow().as_deref() == Some(path)
                && tile.root.is_mapped()
                && tile
                    .root
                    .compute_bounds(&self.scrolled)
                    .is_some_and(|bounds| {
                        bounds.y() + bounds.height() > 0.0
                            && bounds.y() < self.scrolled.height() as f32
                    })
        })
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
            1 => "1 picture".to_owned(),
            n => format!("{n} pictures"),
        });
    }

    fn move_by(&self, step: i64) {
        let at = i64::from(self.selection.selected()) + step;
        let Ok(at) = u32::try_from(at) else { return };
        if at < self.store.n_items() {
            self.selection.set_selected(at);
            self.grid.scroll_to(at, gtk::ListScrollFlags::NONE, None);
            // The focus stays in the field, so the tile has to be said.
            if let Some(found) = self.item(at) {
                self.announce(&found.name);
            }
        }
    }

    /// Whether the key was taken.
    fn key(&self, key: gdk::Key) -> bool {
        use gdk::Key as K;
        if has_open_menu(self.window.upcast_ref()) {
            return false;
        }
        let focus = gtk::prelude::GtkWindowExt::focus(&self.window);
        let in_search = focus
            .as_ref()
            .is_some_and(|focus| focus.is_ancestor(&self.search));
        if key == K::Escape {
            if self.search.text().is_empty() {
                send(&self.shell, BrowserMsg::Cancel);
            } else {
                self.search.set_text("");
            }
            return true;
        }
        let in_grid = focus.is_some_and(|focus| focus.is_ancestor(&self.grid));
        let enter = matches!(key, K::Return | K::KP_Enter | K::ISO_Enter);
        // Elsewhere, the widget with the focus knows what to do. A tile knows
        // the arrows, but not that a second Enter is to keep the picture.
        if !in_search && !(in_grid && enter) {
            return false;
        }
        let empty = self.search.text().is_empty();
        let across = i64::from(self.grid.max_columns());
        match key {
            K::Up | K::KP_Up => self.move_by(-across),
            K::Down | K::KP_Down => self.move_by(across),
            K::Left | K::KP_Left if empty => self.move_by(-1),
            K::Right | K::KP_Right if empty => self.move_by(1),
            K::Return | K::KP_Enter | K::ISO_Enter => {
                let at = self.selection.selected();
                let selected = self.item(at);
                let previewed = selected.is_some() && selected == *self.picked.borrow();
                if previewed {
                    send(&self.shell, BrowserMsg::Apply(self.selected_so_far()));
                } else {
                    self.choose(at);
                }
            }
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sheet_fits_a_small_screen_and_leaves_some_clear() {
        for (width, height) in [(640, 400), (1280, 800), (2560, 1440), (400, 300)] {
            let (x, y, wide, high) = place(width, height, None);
            assert!(x >= 0 && x + wide <= width && y + high <= height);
            assert!(y >= height / 6, "{width}x{height}: {y}");
        }
        assert_eq!(place(640, 400, None), (8, 72, 624, 320));
        assert_eq!(place(640, 400, Some(50)), (8, 342, 624, 50));
        assert_eq!(columns(624), 3);
        assert_eq!(columns(100), 2);
        assert_eq!(columns(4000), 6);
    }

    fn found(name: &str, folder: &str) -> Arc<Found> {
        Arc::new(Found {
            name: name.into(),
            path: format!("{folder}/{name}.png").into(),
            dark: None,
            folder: folder.into(),
        })
    }

    #[test]
    fn search_and_folder_narrow_the_list() {
        let all = [found("Hills", "/a/w"), found("Sea", "/b/w")];
        let names = |query: &str, folder: Option<&str>| {
            matching(&all, query, folder.map(Path::new))
                .map(|p| p.name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names("", None), ["Hills", "Sea"]);
        assert_eq!(names(" hIl ", None), ["Hills"]);
        assert_eq!(names(".png", Some("/b/w")), ["Sea"]);
        let folders = folder_names(all.iter().map(|p| p.folder.as_path()));
        assert_eq!(folders.values().collect::<Vec<_>>(), ["a/w", "b/w"]);
    }
}
