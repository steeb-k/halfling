//! The window: a sidebar of pages beside the chosen one.

use std::cell::Cell;
use std::rc::Rc;
use std::thread;
use std::time::Duration;

use adw::prelude::*;
use gtk::{gdk, glib};
use halfling_config::{ColorScheme, Paths};
use halfling_ipc::{Request, Response, SettingsPage};
use halfling_niri::Niri;
use relm4::{ComponentParts, ComponentSender, SimpleComponent};

use crate::bind::Group;
use crate::pages::{
    about, appearance, bar, capture, clipboard, displays, gestures, idle, launcher, notifications,
    rules, wallpaper,
};
use crate::store::Store;
use crate::{APP_ID, shell};

/// How often the files are looked at.
const FILES: Duration = Duration::from_secs(1);
/// Below this width there is room for the sidebar or a page, not both.
const NARROW: f64 = 550.0;

#[derive(Debug)]
pub enum Msg {
    /// Bring the window up, at this page if one is named.
    Show(Option<SettingsPage>),
    /// A new window rule for the open window with this id.
    NewRule(u64),
    /// Once a second.
    Tick,
    /// Whether the shell answers, and its version.
    Shell(Option<String>),
    /// A row wrote the user file.
    Written,
    /// A page was selected in the sidebar, as the arrow keys do.
    Selected(SettingsPage),
    /// Another row was selected only because the focus landed on it.
    Strayed,
    /// A page was picked in the sidebar, to be looked at.
    Picked(SettingsPage),
}

fn title(page: SettingsPage) -> (&'static str, &'static str) {
    match page {
        SettingsPage::Displays => ("Displays", "video-display-symbolic"),
        SettingsPage::Appearance => ("Appearance", "preferences-desktop-appearance-symbolic"),
        SettingsPage::Wallpaper => ("Wallpaper", "preferences-desktop-wallpaper-symbolic"),
        SettingsPage::Bar => ("Bar", "view-continuous-symbolic"),
        SettingsPage::Notifications => {
            ("Notifications", "preferences-system-notifications-symbolic")
        }
        SettingsPage::Launcher => ("Launcher", "view-app-grid-symbolic"),
        SettingsPage::Clipboard => ("Clipboard", "edit-paste-symbolic"),
        SettingsPage::Capture => ("Screen Capture", "camera-photo-symbolic"),
        SettingsPage::Rules => ("Window Rules", "focus-windows-symbolic"),
        SettingsPage::Gestures => ("Gestures", "input-touchpad-symbolic"),
        SettingsPage::Idle => ("Idle and Lock", "system-lock-screen-symbolic"),
        SettingsPage::About => ("About", "help-about-symbolic"),
    }
}

pub struct Window {
    store: Rc<Store>,
    root: adw::ApplicationWindow,
    split: adw::NavigationSplitView,
    sidebar: gtk::ListBox,
    content: adw::NavigationPage,
    stack: gtk::Stack,
    shell_banner: adw::Banner,
    config_banner: adw::Banner,
    groups: Vec<Rc<Group>>,
    displays: Rc<displays::Displays>,
    about: about::About,
    factors: idle::Factors,
    capture: capture::Page,
    wallpaper: wallpaper::Page,
    rules: Rc<rules::Page>,
    gestures: Rc<gestures::Page>,
    page: SettingsPage,
    font: gtk::CssProvider,
    /// The window has been up: showing it again must ask niri to focus it.
    shown: Cell<bool>,
    ticks: u32,
}

impl SimpleComponent for Window {
    type Init = ();
    type Input = Msg;
    type Output = ();
    type Root = adw::ApplicationWindow;
    type Widgets = ();

    fn init_root() -> Self::Root {
        adw::ApplicationWindow::builder()
            .title("Settings")
            .default_width(900)
            .default_height(680)
            // The least a breakpoint needs to know of.
            .width_request(360)
            .height_request(300)
            .build()
    }

    fn init(
        _init: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        root.add_css_class("halfling-settings");
        let store = Rc::new(Store::new(Paths::from_env()));
        let input = sender.input_sender().clone();
        let written: Rc<dyn Fn()> = Rc::new(move || {
            // Fails only during shutdown.
            let _ = input.send(Msg::Written);
        });

        let (appearance, mut groups) = appearance::build(&store, written.clone());
        let wallpaper = wallpaper::build(&store, written.clone());
        groups.push(wallpaper.group());
        let (bar, bar_groups) = bar::build(&store, written.clone());
        groups.extend(bar_groups);
        let (notifications, notification_groups) = notifications::build(&store, written.clone());
        groups.extend(notification_groups);
        let (launcher, launcher_groups) = launcher::build(&store, written.clone());
        groups.extend(launcher_groups);
        let (clipboard, clipboard_groups) = clipboard::build(&store, written.clone());
        groups.extend(clipboard_groups);
        let capture = capture::build(&store, written.clone());
        groups.extend(capture.groups());
        let rules = rules::Page::new(&store, written.clone());
        let gestures = gestures::Page::new(&store, written.clone());
        let (idle, idle_groups, factors) = idle::build(&store, written);
        groups.extend(idle_groups);
        let displays = displays::Displays::new(&store);
        let about = about::About::new(&store);

        let stack = gtk::Stack::new();
        let sidebar = gtk::ListBox::new();
        sidebar.add_css_class("navigation-sidebar");
        // Tab goes on to the page. Stepping through the rows would go through
        // every page on the way.
        sidebar.set_tab_behavior(gtk::ListTabBehavior::Item);
        sidebar.update_property(&[gtk::accessible::Property::Label("Pages")]);
        for page in SettingsPage::ALL {
            let widget: gtk::Widget = match page {
                SettingsPage::Displays => displays.widget().clone(),
                SettingsPage::Appearance => appearance.clone().upcast(),
                SettingsPage::Wallpaper => wallpaper.widget.clone().upcast(),
                SettingsPage::Bar => bar.clone().upcast(),
                SettingsPage::Notifications => notifications.clone().upcast(),
                SettingsPage::Launcher => launcher.clone().upcast(),
                SettingsPage::Clipboard => clipboard.clone().upcast(),
                SettingsPage::Capture => capture.widget.clone().upcast(),
                SettingsPage::Rules => rules.widget.clone().upcast(),
                SettingsPage::Gestures => gestures.widget.clone().upcast(),
                SettingsPage::Idle => idle.clone().upcast(),
                SettingsPage::About => about.widget.clone().upcast(),
            };
            stack.add_named(&widget, Some(page.name()));

            let (name, icon) = title(page);
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            line.append(&gtk::Image::from_icon_name(icon));
            let label = gtk::Label::new(Some(name));
            label.set_xalign(0.0);
            line.append(&label);
            let row = gtk::ListBoxRow::new();
            row.set_child(Some(&line));
            row.update_property(&[gtk::accessible::Property::Label(name)]);
            sidebar.append(&row);
        }

        let side = adw::ToolbarView::new();
        side.add_top_bar(&adw::HeaderBar::new());
        let scrolled = gtk::ScrolledWindow::new();
        scrolled.set_child(Some(&sidebar));
        side.set_content(Some(&scrolled));

        let shell_banner = adw::Banner::new(
            "The halfling shell is not running. Settings are saved and apply when it starts.",
        );
        let config_banner = adw::Banner::new("");
        config_banner.set_use_markup(false);
        let main = adw::ToolbarView::new();
        main.add_top_bar(&adw::HeaderBar::new());
        main.add_top_bar(&shell_banner);
        main.add_top_bar(&config_banner);
        main.set_content(Some(&stack));
        let content = adw::NavigationPage::new(&main, "Settings");

        let split = adw::NavigationSplitView::new();
        split.set_sidebar(Some(&adw::NavigationPage::new(&side, "Settings")));
        split.set_content(Some(&content));
        split.set_min_sidebar_width(180.0);
        split.set_max_sidebar_width(240.0);
        root.set_content(Some(&split));

        let narrow = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            NARROW,
            adw::LengthUnit::Sp,
        ));
        narrow.add_setter(&split, "collapsed", Some(&true.to_value()));
        root.add_breakpoint(narrow);

        let input = sender.input_sender().clone();
        sidebar.connect_row_activated(move |_, row| {
            if let Some(page) = SettingsPage::ALL.get(row.index() as usize) {
                let _ = input.send(Msg::Picked(*page));
            }
        });

        // When the window widens, the Back button goes and GTK moves its focus to
        // some row here, selecting it. That is nobody's choice of a page.
        let arriving = Rc::new(Cell::new(false));
        let focus = gtk::EventControllerFocus::new();
        let entered = arriving.clone();
        focus.connect_enter(move |_| {
            entered.set(true);
            let entered = entered.clone();
            glib::idle_add_local_once(move || entered.set(false));
        });
        sidebar.add_controller(focus);

        let input = sender.input_sender().clone();
        sidebar.connect_row_selected(move |_, row| {
            if arriving.get() {
                let _ = input.send(Msg::Strayed);
            } else if let Some(page) =
                row.and_then(|row| SettingsPage::ALL.get(row.index() as usize))
            {
                let _ = input.send(Msg::Selected(*page));
            }
        });

        let input = sender.input_sender().clone();
        glib::timeout_add_local(FILES, move || match input.send(Msg::Tick) {
            Ok(()) => glib::ControlFlow::Continue,
            Err(_) => glib::ControlFlow::Break,
        });

        let font = gtk::CssProvider::new();
        if let Some(display) = gdk::Display::default() {
            gtk::style_context_add_provider_for_display(
                &display,
                &font,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }

        let mut model = Window {
            store,
            root,
            split,
            sidebar,
            content,
            stack,
            shell_banner,
            config_banner,
            groups,
            displays,
            about,
            factors,
            capture,
            wallpaper,
            rules,
            gestures,
            page: SettingsPage::default(),
            font,
            shown: Cell::default(),
            ticks: 0,
        };
        model.select(model.page);
        model.apply_config();
        check_shell(&sender);
        ComponentParts { model, widgets: () }
    }

    fn update(&mut self, message: Msg, sender: ComponentSender<Self>) {
        match message {
            Msg::Show(page) => {
                if let Some(page) = page {
                    self.select(page);
                    self.split.set_show_content(true);
                }
                self.root.present();
                if self.shown.replace(true) {
                    focus();
                }
                self.show_page();
            }
            Msg::NewRule(window) => self.rules.new_for_window(window),
            Msg::Selected(page) => {
                if page != self.page {
                    self.select(page);
                    self.show_page();
                }
            }
            Msg::Strayed => {
                let row = self.select(self.page);
                if let Some(row) = row.filter(|_| self.sidebar.focus_child().is_some()) {
                    row.grab_focus();
                }
            }
            Msg::Picked(page) => {
                self.select(page);
                self.split.set_show_content(true);
                self.show_page();
            }
            Msg::Tick => {
                self.ticks = self.ticks.wrapping_add(1);
                if self.store.refresh() {
                    self.apply_config();
                    self.displays.fetch();
                }
                if self.ticks.is_multiple_of(2) {
                    check_shell(&sender);
                    self.show_page();
                }
            }
            Msg::Shell(version) => {
                reveal(&self.shell_banner, version.is_none());
                self.displays.set_shell(version.is_some());
                self.about.set_shell(version);
            }
            Msg::Written => self.apply_config(),
        }
    }
}

impl Window {
    /// The page's row in the sidebar.
    fn select(&mut self, page: SettingsPage) -> Option<gtk::ListBoxRow> {
        self.page = page;
        self.stack.set_visible_child_name(page.name());
        self.content.set_title(title(page).0);
        let index = SettingsPage::ALL.iter().position(|known| *known == page)?;
        let row = self.sidebar.row_at_index(index as i32)?;
        self.sidebar.select_row(Some(&row));
        Some(row)
    }

    /// Fetches what the page on screen shows from elsewhere.
    fn show_page(&self) {
        match self.page {
            SettingsPage::Displays => self.displays.fetch(),
            SettingsPage::About => self.about.refresh(),
            SettingsPage::Idle => self.factors.refresh(),
            SettingsPage::Capture => self.capture.refresh(),
            SettingsPage::Wallpaper => self.wallpaper.refresh(),
            // Follows `user.kdl` too, and the editor the open windows.
            SettingsPage::Rules => self.rules.refresh(),
            SettingsPage::Gestures => self.gestures.refresh(),
            SettingsPage::Appearance
            | SettingsPage::Bar
            | SettingsPage::Notifications
            | SettingsPage::Launcher
            | SettingsPage::Clipboard => {}
        }
    }

    /// Brings rows, banners and this window's own look up to the files.
    fn apply_config(&mut self) {
        for group in &self.groups {
            group.refresh();
        }
        self.capture.refresh();
        self.wallpaper.refresh();
        self.gestures.fill();
        let loaded = self.store.loaded();
        match loaded.errors.first() {
            Some(error) => self
                .config_banner
                .set_title(&format!("A config file has an error: {error}")),
            None => self.config_banner.set_title(""),
        }
        reveal(&self.config_banner, !loaded.errors.is_empty());
        // As the shell, so that the window matches.
        if loaded.errors.is_empty() {
            let appearance = &loaded.config.appearance;
            adw::StyleManager::default().set_color_scheme(match appearance.color_scheme {
                ColorScheme::System => adw::ColorScheme::Default,
                ColorScheme::Light => adw::ColorScheme::ForceLight,
                ColorScheme::Dark => adw::ColorScheme::ForceDark,
            });
            self.font.load_from_string(&format!(
                "window.halfling-settings, window.halfling-settings popover \
                 {{ font-family: \"{}\"; }}",
                appearance.font
            ));
        }
    }
}

/// Hidden altogether when it does not apply: a banner that is only not revealed
/// still tells a screen reader what it says.
fn reveal(banner: &adw::Banner, applies: bool) {
    banner.set_visible(applies);
    banner.set_revealed(applies);
}

fn check_shell(sender: &ComponentSender<Window>) {
    let input = sender.input_sender().clone();
    shell::background(
        || match shell::ask(&Request::Version) {
            Ok(Response::Version { version }) => Some(version),
            _ => None,
        },
        move |version| {
            let _ = input.send(Msg::Shell(version));
        },
    );
}

/// A window asked for again may be on another workspace, and presenting it
/// does not move niri's focus there.
pub fn focus() {
    thread::spawn(|| {
        // Without niri there is nothing more to do.
        let _ = Niri::from_env().focus_app(APP_ID);
    });
}
