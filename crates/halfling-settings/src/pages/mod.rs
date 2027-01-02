//! The pages: what each is called, what it binds and how it is built.

pub mod about;
pub mod appearance;
pub mod bar;
mod biometrics;
pub mod bluetooth;
pub mod capture;
pub mod clipboard;
pub mod clock;
mod clock_format;
mod clock_weather;
pub mod default_apps;
pub mod displays;
pub mod gestures;
mod hotspot;
pub mod idle;
pub mod keyboard;
pub mod launcher;
mod location_dialog;
pub mod lock;
mod login;
pub mod mouse;
pub mod network;
pub mod notifications;
pub mod power;
mod rows;
pub mod rules;
pub mod shortcuts;
pub mod sound;
pub mod terminal;
pub mod wallpaper;
pub mod windows;

use std::any::Any;
use std::rc::Rc;

use adw::prelude::*;
use halfling_ipc::SettingsPage;

use crate::bind::{Group, Setting};
use crate::store::Store;

/// Told whether the shell answers, and its version.
type ShellNews = dyn Fn(Option<&str>);

/// A built page, and how the window keeps it up to date.
pub struct View {
    pub widget: gtk::Widget,
    groups: Vec<Rc<Group>>,
    apply: Vec<Box<dyn Fn()>>,
    refresh: Vec<Box<dyn Fn()>>,
    shell: Vec<Box<ShellNews>>,
    kept: Vec<Box<dyn Any>>,
    /// Instead of taking the page's keys out of the file and offering Undo.
    pub reset: Option<Box<dyn Fn()>>,
    /// For a page of what the system keeps, with nothing of halfling's own.
    pub no_reset: bool,
    /// The window rules page is also told about windows.
    pub rules: Option<Rc<rules::Page>>,
}

impl View {
    pub fn new(widget: &impl IsA<gtk::Widget>) -> Self {
        Self {
            widget: widget.clone().upcast(),
            groups: Vec::new(),
            apply: Vec::new(),
            refresh: Vec::new(),
            shell: Vec::new(),
            kept: Vec::new(),
            reset: None,
            no_reset: false,
            rules: None,
        }
    }

    pub fn groups(widget: &impl IsA<gtk::Widget>, groups: Vec<Rc<Group>>) -> Self {
        let mut view = Self::new(widget);
        view.groups = groups;
        view
    }

    /// Run when the config changes.
    pub fn also_apply(&mut self, apply: impl Fn() + 'static) {
        self.apply.push(Box::new(apply));
    }

    /// Run now and then while the page is on screen.
    pub fn also_refresh(&mut self, refresh: impl Fn() + 'static) {
        self.refresh.push(Box::new(refresh));
    }

    /// Told whether the shell answers, and its version.
    pub fn also_shell(&mut self, shell: impl Fn(Option<&str>) + 'static) {
        self.shell.push(Box::new(shell));
    }

    /// Holds on to something for as long as the page is there.
    pub fn keep(&mut self, value: impl Any) {
        self.kept.push(Box::new(value));
    }

    pub fn apply(&self) {
        for group in &self.groups {
            group.refresh();
        }
        for apply in &self.apply {
            apply();
        }
    }

    pub fn refresh(&self) {
        for refresh in &self.refresh {
            refresh();
        }
    }

    pub fn set_shell(&self, version: Option<&str>) {
        for shell in &self.shell {
            shell(version);
        }
    }
}

/// The name and icon of a page.
pub fn title(page: SettingsPage) -> (&'static str, &'static str) {
    match page {
        SettingsPage::Displays => ("Displays", "video-display-symbolic"),
        SettingsPage::Appearance => ("Appearance", "preferences-desktop-appearance-symbolic"),
        SettingsPage::Wallpaper => ("Wallpaper", "preferences-desktop-wallpaper-symbolic"),
        SettingsPage::Bar => ("Bar", "view-continuous-symbolic"),
        SettingsPage::Clock => ("Info Panel", "preferences-system-time-symbolic"),
        SettingsPage::Windows => ("Windows and layout", "view-dual-symbolic"),
        SettingsPage::Rules => ("Window rules", "focus-windows-symbolic"),
        SettingsPage::Shortcuts => (
            "Shortcuts",
            "preferences-desktop-keyboard-shortcuts-symbolic",
        ),
        SettingsPage::Launcher => ("Launcher", "view-app-grid-symbolic"),
        SettingsPage::DefaultApps => ("Default apps", "preferences-desktop-apps-symbolic"),
        SettingsPage::Notifications => {
            ("Notifications", "preferences-system-notifications-symbolic")
        }
        SettingsPage::Clipboard => ("Clipboard", "edit-paste-symbolic"),
        SettingsPage::Capture => ("Screen capture", "camera-photo-symbolic"),
        SettingsPage::Keyboard => ("Keyboard", "input-keyboard-symbolic"),
        SettingsPage::Gestures => ("Gestures and touchpad", "input-touchpad-symbolic"),
        SettingsPage::Mouse => ("Mouse and pointer", "input-mouse-symbolic"),
        SettingsPage::Sound => ("Sound and brightness", "audio-volume-high-symbolic"),
        SettingsPage::Lock => ("Lock and login", "system-lock-screen-symbolic"),
        SettingsPage::About => ("About", "help-about-symbolic"),
        SettingsPage::Network => ("Network", "network-wireless-symbolic"),
        SettingsPage::Bluetooth => ("Bluetooth", "bluetooth-active-symbolic"),
        SettingsPage::Power => ("Power", "battery-symbolic"),
        SettingsPage::Terminal => ("Terminal", "utilities-terminal-symbolic"),
    }
}

/// The heading a page is listed under; the pages of one follow each other in
/// [`SettingsPage::ALL`].
pub fn section(page: SettingsPage) -> &'static str {
    match page {
        SettingsPage::Appearance
        | SettingsPage::Wallpaper
        | SettingsPage::Bar
        | SettingsPage::Clock => "Look",
        SettingsPage::Windows
        | SettingsPage::Rules
        | SettingsPage::Shortcuts
        | SettingsPage::Launcher
        | SettingsPage::DefaultApps
        | SettingsPage::Notifications
        | SettingsPage::Clipboard
        | SettingsPage::Capture
        | SettingsPage::Terminal => "Desktop",
        SettingsPage::Keyboard | SettingsPage::Gestures | SettingsPage::Mouse => "Input",
        SettingsPage::Displays
        | SettingsPage::Sound
        | SettingsPage::Lock
        | SettingsPage::Network
        | SettingsPage::Bluetooth
        | SettingsPage::Power
        | SettingsPage::About => "System",
    }
}

fn listed(settings: impl IntoIterator<Item = &'static Setting>) -> Vec<Vec<&'static str>> {
    settings.into_iter().map(|s| s.key.to_vec()).collect()
}

/// What resetting the page takes out of the user file: its keys, less the
/// login screen's, which are the system's.
pub fn reset_keys(page: SettingsPage) -> Vec<Vec<&'static str>> {
    keys(page)
        .into_iter()
        .filter(|key| !login::KEYS.contains(&key.as_slice()))
        .collect()
}

/// Every key of the config the page has a control for.
pub fn keys(page: SettingsPage) -> Vec<Vec<&'static str>> {
    match page {
        SettingsPage::Displays => vec![vec!["niri", "outputs"]],
        SettingsPage::Appearance => listed(appearance::SETTINGS),
        SettingsPage::Wallpaper => listed(wallpaper::SETTINGS),
        SettingsPage::Bar => {
            let mut keys = listed(bar::SETTINGS);
            keys.extend(bar::PARTS.iter().map(|part| part.0.to_vec()));
            keys
        }
        SettingsPage::Clock => clock::keys(),
        SettingsPage::Windows => {
            let mut keys = listed(windows::settings());
            keys.extend(
                [
                    windows::DEFAULT_WIDTH,
                    windows::PRESET_WIDTHS,
                    windows::PRESET_HEIGHTS,
                ]
                .map(<[_]>::to_vec),
            );
            keys
        }
        SettingsPage::Rules => vec![vec!["niri", "window_rules"]],
        SettingsPage::Shortcuts => {
            let mut keys = listed(shortcuts::SETTINGS);
            keys.push(shortcuts::BINDS.to_vec());
            keys
        }
        SettingsPage::Launcher => listed(launcher::SETTINGS),
        // What the system keeps in mimeapps.list, nothing of halfling's config.
        SettingsPage::DefaultApps => Vec::new(),
        SettingsPage::Notifications => notifications::keys(),
        SettingsPage::Clipboard => listed(clipboard::SETTINGS),
        SettingsPage::Capture => listed(capture::SETTINGS),
        SettingsPage::Keyboard => {
            let mut keys = listed(keyboard::settings());
            keys.extend(
                [keyboard::LAYOUT, keyboard::VARIANT, keyboard::OPTIONS].map(<[_]>::to_vec),
            );
            keys
        }
        SettingsPage::Gestures => gestures::keys(),
        SettingsPage::Mouse => listed(mouse::settings()),
        SettingsPage::Sound => listed(sound::settings()),
        SettingsPage::Lock => {
            // The login screen's are the system's: a reset leaves them.
            let mut keys = listed(lock::settings());
            keys.extend(login::KEYS.map(<[_]>::to_vec));
            keys
        }
        SettingsPage::About => listed(about::SETTINGS),
        // These change what their services keep, not halfling's config.
        SettingsPage::Network | SettingsPage::Bluetooth => Vec::new(),
        SettingsPage::Power => power::keys(),
        SettingsPage::Terminal => listed(terminal::settings()),
    }
}

/// What builds a page.
pub fn build(page: SettingsPage, store: &Rc<Store>, written: Rc<dyn Fn()>) -> View {
    match page {
        SettingsPage::Displays => {
            let displays = displays::Displays::new(store);
            let mut view = View::new(displays.widget());
            let shown = displays.clone();
            view.also_refresh(move || shown.fetch());
            let shown = displays.clone();
            view.also_apply(move || shown.fetch());
            let shown = displays.clone();
            view.also_shell(move |version| shown.set_shell(version.is_some()));
            view.reset = Some(Box::new(move || displays.ask_reset()));
            view
        }
        SettingsPage::Appearance => appearance::build(store, written),
        SettingsPage::Wallpaper => {
            let wallpaper = Rc::new(wallpaper::build(store, written));
            let mut view = View::groups(&wallpaper.widget, vec![wallpaper.group()]);
            let shown = wallpaper.clone();
            view.also_apply(move || shown.refresh());
            view.also_refresh(move || wallpaper.refresh());
            view
        }
        SettingsPage::Bar => bar::build(store, written),
        SettingsPage::Clock => clock::build(store, written),
        SettingsPage::Windows => windows::build(store, written),
        SettingsPage::Rules => {
            let rules = rules::Page::new(store, written);
            let mut view = View::new(&rules.widget);
            let shown = rules.clone();
            // Follows `user.kdl` too, and the editor the open windows.
            view.also_refresh(move || shown.refresh());
            view.rules = Some(rules);
            view
        }
        SettingsPage::Shortcuts => shortcuts::build(store, written),
        SettingsPage::Launcher => launcher::build(store, written),
        SettingsPage::DefaultApps => default_apps::build(),
        SettingsPage::Notifications => notifications::build(store, written),
        SettingsPage::Clipboard => clipboard::build(store, written),
        SettingsPage::Capture => {
            let capture = Rc::new(capture::build(store, written));
            let mut view = View::groups(&capture.widget, capture.groups().into());
            let shown = capture.clone();
            view.also_apply(move || shown.refresh());
            view.also_refresh(move || capture.refresh());
            view
        }
        SettingsPage::Keyboard => keyboard::build(store, written),
        SettingsPage::Gestures => {
            let gestures = gestures::Page::new(store, written);
            let mut view = View::new(&gestures.widget);
            let shown = gestures.clone();
            view.also_apply(move || shown.fill());
            view.also_refresh(move || gestures.refresh());
            view
        }
        SettingsPage::Mouse => mouse::build(store, written),
        SettingsPage::Sound => sound::build(store, written),
        SettingsPage::Network => network::build(),
        SettingsPage::Bluetooth => bluetooth::build(),
        SettingsPage::Power => power::build(store, written),
        SettingsPage::Terminal => terminal::build(store, written),
        SettingsPage::Lock => lock::build(store, written),
        SettingsPage::About => {
            let about = Rc::new(about::About::new(store));
            let mut view = View::new(&about.widget);
            let shown = about.clone();
            view.also_apply(move || shown.show_accent());
            let shown = about.clone();
            view.also_refresh(move || shown.show_accent());
            view.also_shell(move |version| about.set_shell(version.map(str::to_owned)));
            view
        }
    }
}

/// A dialog to take one of many from, with a search.
fn pick(
    parent: &impl IsA<gtk::Widget>,
    title: &str,
    items: Vec<(String, String)>,
    chosen: impl Fn(usize) + 'static,
) {
    let dialog = adw::Dialog::new();
    dialog.set_title(title);
    dialog.set_content_width(520);
    dialog.set_content_height(600);
    let search = gtk::SearchEntry::new();
    search.set_placeholder_text(Some("Search"));
    search.set_margin_start(12);
    search.set_margin_end(12);
    search.set_margin_bottom(6);
    search.set_height_request(44);
    search.update_property(&[gtk::accessible::Property::Label("Search")]);
    let items = Rc::new(items);
    // Rows are made as they are scrolled to: there are many.
    let model = gtk::StringList::new(&[]);
    for (at, _) in items.iter().enumerate() {
        model.append(&at.to_string());
    }
    let wanted = gtk::CustomFilter::new({
        let (items, search) = (items.clone(), search.clone());
        move |object| {
            let Some(at) = index_of(object) else {
                return false;
            };
            let (title, subtitle) = &items[at];
            shortcuts::matches(&search.text(), title, subtitle)
        }
    });
    let filtered = gtk::FilterListModel::new(Some(model), Some(wanted.clone()));
    let factory = gtk::SignalListItemFactory::new();
    let shown = items.clone();
    factory.connect_bind(move |_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let Some(at) = item.item().as_ref().and_then(index_of) else {
            return;
        };
        let (title, subtitle) = &shown[at];
        let line = gtk::Box::new(gtk::Orientation::Vertical, 2);
        line.set_margin_top(8);
        line.set_margin_bottom(8);
        for (text, dim) in [(title, false), (subtitle, true)] {
            let label = gtk::Label::new(Some(text));
            label.set_xalign(0.0);
            label.set_wrap(true);
            if dim {
                label.add_css_class("dim-label");
                label.add_css_class("caption");
            }
            line.append(&label);
        }
        item.set_accessible_label(title);
        item.set_child(Some(&line));
    });
    let selection = gtk::NoSelection::new(Some(filtered.clone()));
    let list = gtk::ListView::new(Some(selection), Some(factory));
    list.set_single_click_activate(true);
    list.add_css_class("navigation-sidebar");
    let shut = dialog.downgrade();
    list.connect_activate(move |_, position| {
        if let Some(at) = filtered.item(position).as_ref().and_then(index_of) {
            chosen(at);
        }
        if let Some(dialog) = shut.upgrade() {
            dialog.close();
        }
    });
    search.connect_search_changed(move |_| wanted.changed(gtk::FilterChange::Different));
    // The entry keeps Escape to itself.
    let shut = dialog.downgrade();
    search.connect_stop_search(move |_| {
        if let Some(dialog) = shut.upgrade() {
            dialog.close();
        }
    });
    let scrolled = gtk::ScrolledWindow::new();
    scrolled.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scrolled.set_vexpand(true);
    scrolled.set_child(Some(&list));
    let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
    body.append(&search);
    body.append(&scrolled);
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(&body));
    dialog.set_child(Some(&view));
    dialog.present(Some(parent));
    search.grab_focus();
}

/// Has the list of `row` show long names whole, on several lines. Its own cuts
/// them short, and some differ only at the end.
fn whole_names(row: &adw::ComboRow) {
    let factory = gtk::SignalListItemFactory::new();
    let combo = row.downgrade();
    factory.connect_bind(move |_, item| {
        let (Some(item), Some(combo)) = (item.downcast_ref::<gtk::ListItem>(), combo.upgrade())
        else {
            return;
        };
        let Some(object) = item.item().and_downcast::<gtk::StringObject>() else {
            return;
        };
        let label = gtk::Label::new(Some(&object.string()));
        label.set_xalign(0.0);
        label.set_hexpand(true);
        label.set_wrap(true);
        label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        label.set_width_chars(24);
        label.set_max_width_chars(24);
        let mark = gtk::Image::from_icon_name("object-select-symbolic");
        let here = item.position();
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        line.append(&label);
        line.append(&mark);
        item.set_accessible_label(&object.string());
        item.set_child(Some(&line));
        combo
            .bind_property("selected", &mark, "opacity")
            .transform_to(move |_, selected: u32| Some(f64::from(u8::from(selected == here))))
            .sync_create()
            .build();
    });
    factory.connect_unbind(|_, item| {
        if let Some(item) = item.downcast_ref::<gtk::ListItem>() {
            item.set_child(None::<&gtk::Widget>);
        }
    });
    row.set_list_factory(Some(&factory));
}

fn index_of(object: &gtk::glib::Object) -> Option<usize> {
    object
        .downcast_ref::<gtk::StringObject>()
        .and_then(|string| string.string().parse().ok())
}

/// Has `dialog` open with its button called `label` focused. By itself it can
/// open with a destructive one focused, whatever its default response, and Enter
/// presses that.
pub fn focus_first(dialog: &adw::AlertDialog, label: &'static str) {
    fn find(widget: &gtk::Widget, label: &str) -> Option<gtk::Button> {
        if let Some(button) = widget.downcast_ref::<gtk::Button>()
            && button.label().as_deref() == Some(label)
        {
            return Some(button.clone());
        }
        std::iter::successors(widget.first_child(), WidgetExt::next_sibling)
            .find_map(|child| find(&child, label))
    }
    // The buttons are not there before the dialog is on screen.
    let frames = std::cell::Cell::new(0);
    dialog.add_tick_callback(move |dialog, _| {
        frames.set(frames.get() + 1);
        let button = find(dialog.upcast_ref(), label);
        let found = button.is_some_and(|button| button.grab_focus());
        if found || frames.get() >= 10 {
            gtk::glib::ControlFlow::Break
        } else {
            gtk::glib::ControlFlow::Continue
        }
    });
}
