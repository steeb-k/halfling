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

use crate::history::History;
use crate::pager::Pager;
use crate::pages::{self, View, section, title};
use crate::store::Store;
use crate::{APP_ID, bind, reset, search, settle, shell, swatches};
use halfling_screen::accent::AccentStyle;

/// How often the files are looked at.
const FILES: Duration = Duration::from_secs(1);
/// Below this width there is room for the sidebar or a page, not both.
const NARROW: f64 = 550.0;
/// How long a new color scheme is shown by the window itself, while the shell
/// passes it on to the desktop.
const HOLD: Duration = Duration::from_millis(2500);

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
    /// Search, with this typed.
    StartSearch(Option<char>),
    /// The words searched for changed.
    Search,
    /// Open the page that fits what is typed best.
    OpenBest,
    /// Reset the page on screen, after asking.
    AskReset,
    /// A swipe landed on the page back (-1) or forward (1).
    Navigated(i32),
    /// Back (-1) or forward (1), by key or button.
    Go(i32),
    /// The window showed the scheme itself for a moment, for this change:
    /// the system's own value is followed again.
    Release(u32),
}

pub struct Window {
    store: Rc<Store>,
    root: adw::ApplicationWindow,
    split: adw::NavigationSplitView,
    sidebar: gtk::ListBox,
    search: search::Search,
    content: adw::NavigationPage,
    reset: gtk::Button,
    pager: Pager,
    history: History,
    toasts: adw::ToastOverlay,
    shell_banner: adw::Banner,
    config_banner: adw::Banner,
    /// Built when first looked at, in the order of `SettingsPage::ALL`.
    views: Vec<Option<View>>,
    written: Rc<dyn Fn()>,
    /// Whether the shell answers, and its version, once it has been asked.
    shell: Option<Option<String>>,
    page: SettingsPage,
    /// The color scheme the config asked for, when last looked at.
    scheme: Option<ColorScheme>,
    input: relm4::Sender<Msg>,
    /// Whether the window shows that scheme itself for a moment, and for
    /// which change.
    holding: (bool, u32),
    font: gtk::CssProvider,
    accent: AccentStyle,
    /// Whether this window has been given its look.
    dressed: bool,
    /// The window has been up: showing it again must ask niri to focus it.
    shown: Cell<bool>,
    ticks: u32,
}

/// What a finger can hit, and the marks of the search: on a page with the words
/// in its name, and on a setting it led to. The page on screen keeps the plain
/// mark of a selected row.
const STYLE: &str = "
window.halfling-settings row button,
window.halfling-settings row spinbutton > button,
window.halfling-settings dialog button.pill { min-height: 44px; min-width: 44px; }
window.halfling-settings button.text-button,
window.halfling-settings headerbar button.image-button,
window.halfling-settings dialog button { min-height: 34px; min-width: 34px; }
window.halfling-settings .navigation-sidebar > row { min-height: 44px; }
window.halfling-settings .navigation-sidebar > row.named { background-color: alpha(@accent_bg_color, 0.25); }
window.halfling-settings .navigation-sidebar > row.named:hover { background-color: alpha(@accent_bg_color, 0.35); }
window.halfling-settings .navigation-sidebar > row.named:selected { background-color: alpha(@accent_bg_color, 0.55); }
window.halfling-settings row.loud { background-color: @error_bg_color; color: @error_fg_color; }
window.halfling-settings row.found { background-color: alpha(@accent_bg_color, 0.35); }
@keyframes halfling-arrive {
    from { background-color: alpha(@accent_bg_color, 0.7); }
    to { background-color: alpha(@accent_bg_color, 0); }
}
window.halfling-settings .navigation-sidebar > row.arrived { animation: halfling-arrive 500ms ease-out; }
window.halfling-settings .navigation-sidebar > row.arrived-still { background-color: alpha(@accent_bg_color, 0.5); }
";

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

        let pager = Pager::new();
        let sidebar = gtk::ListBox::new();
        sidebar.add_css_class("navigation-sidebar");
        // Tab goes on to the page. Stepping through the rows would go through
        // every page on the way.
        sidebar.set_tab_behavior(gtk::ListTabBehavior::Item);
        sidebar.update_property(&[gtk::accessible::Property::Label("Pages")]);
        for page in SettingsPage::ALL {
            let (name, icon) = title(page);
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            line.append(&gtk::Image::from_icon_name(icon));
            let label = gtk::Label::new(Some(name));
            label.set_xalign(0.0);
            label.set_wrap(true);
            // Or it wraps with room to spare.
            label.set_hexpand(true);
            line.append(&label);
            let row = gtk::ListBoxRow::new();
            row.set_child(Some(&line));
            row.update_property(&[gtk::accessible::Property::Label(name)]);
            sidebar.append(&row);
        }
        sidebar.set_header_func(|row, before| {
            let of = |row: &gtk::ListBoxRow| {
                SettingsPage::ALL
                    .get(row.index() as usize)
                    .map(|page| section(*page))
            };
            let here = of(row);
            if before.and_then(of) == here {
                row.set_header(None::<&gtk::Widget>);
            } else {
                let label = gtk::Label::new(here);
                label.set_xalign(0.0);
                label.add_css_class("heading");
                label.add_css_class("dim-label");
                label.set_margin_start(12);
                label.set_margin_top(10);
                label.set_margin_bottom(4);
                row.set_header(Some(&label));
            }
        });
        let search = search::Search::new(&sidebar);

        let side = adw::ToolbarView::new();
        let side_header = adw::HeaderBar::new();
        side_header.pack_start(&search.toggle);
        side.add_top_bar(&side_header);
        side.add_top_bar(&search.bar);
        side.set_content(Some(&search.widget));

        let shell_banner = adw::Banner::new(
            "The halfling shell is not running. Settings are saved and apply when it starts.",
        );
        let config_banner = adw::Banner::new("");
        config_banner.set_use_markup(false);
        let main = adw::ToolbarView::new();
        let header = adw::HeaderBar::new();
        let reset = gtk::Button::with_label("Reset…");
        bind::named(&reset, "Reset this page to defaults");
        reset.set_tooltip_text(Some("Reset this page to defaults"));
        header.pack_end(&reset);
        main.add_top_bar(&header);
        main.add_top_bar(&shell_banner);
        main.add_top_bar(&config_banner);
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&pager));
        main.set_content(Some(&toasts));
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
        let accent = gtk::CssProvider::new();
        if let Some(display) = gdk::Display::default() {
            let style = gtk::CssProvider::new();
            style.load_from_string(&format!("{STYLE}{}{}", bind::swatch_css(), swatches::css()));
            gtk::style_context_add_provider_for_display(
                &display,
                &style,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
            gtk::style_context_add_provider_for_display(
                &display,
                &font,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
            gtk::style_context_add_provider_for_display(
                &display,
                &accent,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }

        let input = sender.input_sender().clone();
        reset.connect_clicked(move |_| {
            let _ = input.send(Msg::AskReset);
        });
        let input = sender.input_sender().clone();
        search.connect(move |event| {
            let _ = input.send(match event {
                search::Event::Changed => Msg::Search,
                search::Event::Entered => Msg::OpenBest,
            });
        });
        // Ctrl+F, or just typing, searches.
        let input = sender.input_sender().clone();
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(move |controller, key, _, held| {
            let dialog = controller
                .widget()
                .and_downcast::<adw::ApplicationWindow>()
                .is_some_and(|window| window.visible_dialog().is_some());
            let ctrl = held.contains(gdk::ModifierType::CONTROL_MASK);
            let other =
                held.intersects(gdk::ModifierType::SUPER_MASK | gdk::ModifierType::ALT_MASK);
            if !dialog && !ctrl && held.contains(gdk::ModifierType::ALT_MASK) {
                let step = match key {
                    gdk::Key::Left => -1,
                    gdk::Key::Right => 1,
                    _ => 0,
                };
                if step != 0 {
                    let _ = input.send(Msg::Go(step));
                    return glib::Propagation::Stop;
                }
            }
            if dialog || other {
                return glib::Propagation::Proceed;
            }
            let typed = key.to_unicode().filter(|c| c.is_alphanumeric());
            let message = match (ctrl, typed) {
                (true, Some('f')) => Msg::StartSearch(None),
                (false, Some(c)) => Msg::StartSearch(Some(c)),
                _ => return glib::Propagation::Proceed,
            };
            let _ = input.send(message);
            glib::Propagation::Stop
        });
        // After whatever has the focus has had the key.
        root.add_controller(keys);

        // The back and forward buttons of a mouse.
        let input = sender.input_sender().clone();
        let buttons = gtk::GestureClick::new();
        buttons.set_button(0);
        buttons.connect_pressed(move |gesture, _, _, _| {
            let _ = input.send(match gesture.current_button() {
                8 => Msg::Go(-1),
                9 => Msg::Go(1),
                _ => return,
            });
        });
        root.add_controller(buttons);

        let input = sender.input_sender().clone();
        pager.connect_committed(move |step| {
            let _ = input.send(Msg::Navigated(step));
        });

        // What is still settling is written before the window goes.
        root.connect_close_request(|_| {
            settle::flush();
            glib::Propagation::Proceed
        });

        let mut model = Window {
            store,
            root: root.clone(),
            split,
            reset,
            sidebar,
            search,
            content,
            pager,
            history: History::default(),
            toasts,
            shell_banner,
            config_banner,
            views: SettingsPage::ALL.iter().map(|_| None).collect(),
            written,
            shell: None,
            page: SettingsPage::default(),
            scheme: None,
            input: sender.input_sender().clone(),
            holding: (false, 0),
            font,
            accent: AccentStyle::new(accent),
            dressed: false,
            shown: Cell::default(),
            ticks: 0,
        };
        let show = gtk::gio::SimpleAction::new("show-page", Some(gtk::glib::VariantTy::STRING));
        let input = sender.input_sender().clone();
        show.connect_activate(move |_, name| {
            let page = name
                .and_then(|name| name.get::<String>())
                .and_then(|name| SettingsPage::ALL.into_iter().find(|p| p.name() == name));
            let _ = input.send(Msg::Show(page));
        });
        root.add_action(&show);
        model.select(model.page);
        model.apply_config();
        check_shell(&sender);
        ComponentParts { model, widgets: () }
    }

    fn update(&mut self, message: Msg, sender: ComponentSender<Self>) {
        match message {
            Msg::Show(page) => {
                if let Some(page) = page {
                    // Or the page may not be in the list.
                    self.search.clear();
                    self.select(page);
                    self.split.set_show_content(true);
                }
                self.root.present();
                if self.shown.replace(true) {
                    focus();
                }
                self.show_page();
            }
            Msg::NewRule(window) => {
                if let Some(rules) = &self.view(SettingsPage::Rules).rules {
                    rules.new_for_window(window);
                }
            }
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
            Msg::Picked(page) => self.open(page),
            Msg::Go(step) => self.pager.go(step),
            Msg::Navigated(step) => {
                if let Some(page) = self.history.step(step) {
                    self.arrive(page);
                }
            }
            Msg::Release(change) => {
                if self.holding == (true, change) {
                    self.holding.0 = false;
                    self.apply_scheme();
                }
            }
            Msg::Tick => {
                self.ticks = self.ticks.wrapping_add(1);
                if self.store.refresh() {
                    // Without a shell, a hand edit reaches niri from here.
                    self.store.generate();
                    self.apply_config();
                }
                if self.ticks.is_multiple_of(2) {
                    check_shell(&sender);
                    self.show_page();
                }
            }
            Msg::Shell(version) => {
                reveal(&self.shell_banner, version.is_none());
                self.store.set_shell(version.is_some());
                for view in self.views.iter().flatten() {
                    view.set_shell(version.as_deref());
                }
                self.shell = Some(version);
                self.apply_scheme();
            }
            Msg::Written => self.apply_config(),
            Msg::StartSearch(typed) => {
                self.split.set_show_content(false);
                self.search.start(typed);
            }
            Msg::Search => {
                if self.search.is_searching() {
                    // What is searched is on the pages, so they are built.
                    let missing: Vec<_> = SettingsPage::ALL
                        .into_iter()
                        .zip(&self.views)
                        .filter(|(_, view)| view.is_none())
                        .map(|(page, _)| page)
                        .collect();
                    for page in &missing {
                        self.view(*page);
                    }
                    // Rows that wait for a service's answer are not there yet.
                    if !missing.is_empty() {
                        let input = sender.input_sender().clone();
                        glib::timeout_add_local_once(Duration::from_millis(600), move || {
                            input.emit(Msg::Search);
                        });
                    }
                }
                let views = self
                    .views
                    .iter()
                    .map(|view| view.as_ref().map(|v| &v.widget));
                self.search.narrow(views);
                let row = self.select_row();
                // Back in the whole list, the page may be further down.
                if let Some(row) = row.filter(|_| !self.search.is_searching()) {
                    scroll_soon(&row);
                }
            }
            Msg::OpenBest => {
                if let Some(page) = self.search.best() {
                    self.open(page);
                }
            }
            Msg::AskReset => {
                if let Some(reset) = &self.view(self.page).reset {
                    return reset();
                }
                let input = sender.input_sender().clone();
                reset::ask(
                    &self.root,
                    &self.store,
                    self.page,
                    &self.toasts,
                    move || {
                        let _ = input.send(Msg::Written);
                    },
                );
            }
        }
    }
}

impl Window {
    /// The page, built if this is the first time.
    fn view(&mut self, page: SettingsPage) -> &View {
        let at = SettingsPage::ALL
            .iter()
            .position(|known| *known == page)
            .unwrap_or_default();
        let (store, written, pager, shell) = (&self.store, &self.written, &self.pager, &self.shell);
        self.views[at].get_or_insert_with(|| {
            let view = pages::build(page, store, written.clone());
            pager.add(page.name(), &view.widget);
            if let Some(version) = shell {
                view.set_shell(version.as_deref());
            }
            view
        })
    }

    /// Shows a page that was asked for here, and on it what was searched for.
    fn open(&mut self, page: SettingsPage) {
        self.select(page);
        self.split.set_show_content(true);
        self.show_page();
        let widget = self.view(page).widget.clone();
        self.search.point_out(page, &widget);
    }

    /// Selects the row of the page on screen. The search may have hidden it:
    /// then no row is, as the focus could not go to the list otherwise.
    fn select_row(&self) -> Option<gtk::ListBoxRow> {
        if !self.search.lists(self.page) {
            self.sidebar.unselect_all();
            return None;
        }
        let index = SettingsPage::ALL.iter().position(|p| *p == self.page)?;
        let row = self.sidebar.row_at_index(index as i32)?;
        self.sidebar.select_row(Some(&row));
        Some(row)
    }

    /// Shows a page that was picked, and keeps it in the history.
    fn select(&mut self, page: SettingsPage) -> Option<gtk::ListBoxRow> {
        self.history.visit(page);
        self.show(page)
    }

    /// Shows the page that a step in the history led to, and flashes its row.
    fn arrive(&mut self, page: SettingsPage) {
        if let Some(row) = self.show(page) {
            flash(&row);
        }
    }

    /// Builds the pages next door in the history, so that a swipe has them to
    /// slide in.
    fn neighbors(&mut self) {
        let mut names = [None, None];
        for (name, step) in names.iter_mut().zip([-1, 1]) {
            if let Some(page) = self.history.peek(step) {
                self.view(page);
                *name = Some(page.name());
            }
        }
        self.pager.set_neighbors(names[0], names[1]);
    }

    /// Shows the page. Returns its row in the sidebar.
    fn show(&mut self, page: SettingsPage) -> Option<gtk::ListBoxRow> {
        self.page = page;
        let resets = !self.view(page).no_reset;
        self.reset.set_visible(resets);
        self.pager.show(page.name());
        self.neighbors();
        self.content.set_title(title(page).0);
        let row = self.select_row()?;
        // It may be further down, when the page was opened from elsewhere. A
        // window that is only just opening has no sizes to go by yet.
        if row.height() > 0 {
            scroll_to(&row);
        } else {
            scroll_soon(&row);
        }
        Some(row)
    }

    /// Fetches what the page on screen shows from elsewhere.
    fn show_page(&mut self) {
        let page = self.page;
        self.view(page).refresh();
    }

    /// Lets libadwaita follow the desktop's color scheme, as every program
    /// does: the shell writes the config's choice there, and the window turns
    /// with the rest the moment the desktop does. Only where nothing would
    /// publish it (no shell), or right after the choice was changed, is the
    /// config's own value shown.
    fn apply_scheme(&self) {
        let Some(wanted) = self.scheme else {
            return;
        };
        let published = matches!(self.shell, Some(Some(_)));
        let scheme = match wanted {
            _ if published && !self.holding.0 => adw::ColorScheme::Default,
            ColorScheme::System => adw::ColorScheme::Default,
            ColorScheme::Light => adw::ColorScheme::ForceLight,
            ColorScheme::Dark => adw::ColorScheme::ForceDark,
        };
        adw::StyleManager::default().set_color_scheme(scheme);
    }

    /// Brings rows, banners and this window's own look up to the files.
    fn apply_config(&mut self) {
        for view in self.views.iter().flatten() {
            view.apply();
        }
        let loaded = self.store.loaded();
        match loaded.errors.first() {
            Some(error) => self
                .config_banner
                .set_title(&format!("A config file has an error: {error}")),
            None => self.config_banner.set_title(""),
        }
        reveal(&self.config_banner, !loaded.errors.is_empty());
        // As the shell, so that the window matches. What a broken file says
        // does not count, but a window that is just opening has to look like
        // something.
        if loaded.errors.is_empty() || !self.dressed {
            self.dressed = true;
            let appearance = &loaded.config.appearance;
            let wanted = appearance.color_scheme;
            if self.scheme.replace(wanted).is_some_and(|old| old != wanted) {
                // Changed here or by the shell's switch: show it this instant,
                // while the shell tells the desktop, which then has it too.
                let change = self.holding.1.wrapping_add(1);
                self.holding = (true, change);
                let input = self.input.clone();
                glib::timeout_add_local_once(HOLD, move || {
                    let _ = input.send(Msg::Release(change));
                });
            }
            self.apply_scheme();
            self.accent.set(Some(appearance.accent));
            self.font.load_from_string(&format!(
                "window.halfling-settings, window.halfling-settings popover \
                 {{ font-family: \"{}\"; }}",
                appearance.font
            ));
        }
    }
}

/// Lights a row of the sidebar for half a second, fading out. Without
/// animations it is only lit.
fn flash(row: &gtk::ListBoxRow) {
    const CLASSES: [&str; 2] = ["arrived", "arrived-still"];
    for class in CLASSES {
        row.remove_css_class(class);
    }
    let animated = row.settings().is_gtk_enable_animations();
    let (row, class) = (row.downgrade(), CLASSES[usize::from(!animated)]);
    // A class taken off and put on in one frame would not start it again.
    glib::timeout_add_local_once(Duration::from_millis(30), {
        let row = row.clone();
        move || {
            if let Some(row) = row.upgrade() {
                row.add_css_class(class);
            }
        }
    });
    glib::timeout_add_local_once(Duration::from_millis(600), move || {
        if let Some(row) = row.upgrade() {
            row.remove_css_class(class);
        }
    });
}

/// Brings a row of the sidebar into view.
fn scroll_to(row: &gtk::ListBoxRow) {
    let list = row.ancestor(gtk::Viewport::static_type());
    if let Some(list) = list.and_downcast::<gtk::Viewport>() {
        list.scroll_to(row, None);
    }
}

/// The same once the list has been laid out, if the row is still the one.
fn scroll_soon(row: &gtk::ListBoxRow) {
    let row = row.downgrade();
    glib::timeout_add_local_once(Duration::from_millis(150), move || {
        if let Some(row) = row.upgrade().filter(|row| row.is_selected()) {
            scroll_to(&row);
        }
    });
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
