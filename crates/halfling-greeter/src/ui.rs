//! The one window: the clock, who is logging in, what greetd asks, and in the
//! corner the session, keyboard layout and power.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use halfling_auth::greeter::Factor;
use halfling_auth::secret::Secret;
use halfling_config::Accent;
use halfling_config::logo::Lockup;
use halfling_greeter::accounts::{Account, uid_of, usable_name};
use halfling_greeter::machine::View;
use halfling_greeter::sessions::Session;
use halfling_greeter::{Behind, behind, logo_fits};
use halfling_screen::accent::AccentStyle;
use halfling_screen::backdrop::{self, Backdrop};
use halfling_screen::generated;
use halfling_screen::logo::Logo;
use halfling_screen::power::{Confirmable, PowerMenu};
use halfling_screen::{Clock, Confirmation, IndicatorRow, Stage, seal, speaks_up, take_secret};

/// The clock is alone again after this long without input.
const PATIENCE: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::enum_variant_names)] // "Power Off" is what it is called.
pub enum Power {
    Suspend,
    Restart,
    PowerOff,
}

impl Power {
    const ALL: [Self; 3] = [Self::Suspend, Self::Restart, Self::PowerOff];

    pub fn name(self) -> &'static str {
        match self {
            Self::Suspend => "Suspend",
            Self::Restart => "Restart",
            Self::PowerOff => "Power Off",
        }
    }

    /// logind's.
    pub fn method(self) -> &'static str {
        match self {
            Self::Suspend => "Suspend",
            Self::Restart => "Reboot",
            Self::PowerOff => "PowerOff",
        }
    }

    fn question(self) -> &'static str {
        match self {
            Self::Suspend => "Suspend the computer?",
            Self::Restart => "Restart the computer?",
            Self::PowerOff => "Power off the computer?",
        }
    }
}

impl Confirmable for Power {
    fn needs_confirmation(self) -> bool {
        self != Self::Suspend
    }
}

/// What the screen tells the rest.
pub enum Input {
    /// A user was picked or typed.
    Show(String),
    /// Back to picking one.
    Leave,
    Submit(Secret),
    TooLong,
    /// Enter on an empty entry, or the button that stands for it.
    Enter,
    Escape {
        empty: bool,
    },
    Entry {
        empty: bool,
    },
    /// The first key, click or movement of the pointer.
    Activity,
    Power(Power),
}

struct PowerSection {
    button: gtk::MenuButton,
    menu: gtk::Box,
    rows: Vec<(Power, gtk::Button)>,
    confirmation: Confirmation,
    state: Cell<PowerMenu<Power>>,
}

/// What the system says of the look.
pub struct System {
    /// Whether wallpapers are wanted here.
    pub wallpapers: bool,
    /// The arrangement, where the system's wallpaper is halfling's own.
    pub seed: Option<u32>,
    pub accent: Accent,
    pub show_logo: bool,
}

/// Drawings of halfling's own wallpaper kept, one for each user looked at.
const DRAWN: usize = 4;

pub struct Ui {
    send: Box<dyn Fn(Input)>,
    accounts: Vec<Account>,
    time_format: &'static str,
    window: gtk::Window,
    /// `None` when wallpapers are not wanted here.
    backdrop: Option<Backdrop>,
    /// Over the system's accent, the chosen user's.
    accent: AccentStyle,
    system: System,
    /// The configured style, which halfling's own wallpaper puts aside.
    style: adw::ColorScheme,
    /// The arrangement and accent behind the screen, where it is halfling's.
    generated: Cell<Option<(u32, Accent)>>,
    /// The window's size and scale, once it has them.
    shape: Cell<Option<((i32, i32), f64)>>,
    drawn: RefCell<Vec<(generated::Spec, gdk::Texture)>>,
    logo: Option<Logo>,
    clock: Clock,
    stage: Stage,
    last_input: Cell<Instant>,
    pages: gtk::Stack,
    avatar: adw::Avatar,
    name: gtk::Label,
    entry: gtk::PasswordEntry,
    caps: gtk::Label,
    status: gtk::Label,
    confirm: gtk::Button,
    finger: IndicatorRow,
    face: IndicatorRow,
    typed_name: gtk::Entry,
    users: gtk::ListBox,
    session: gtk::DropDown,
    /// How many characters of a name the closed session menu shows.
    session_chars: Cell<i32>,
    layout: gtk::Label,
    corner: gtk::Box,
    /// The bottom left.
    other_corner: gtk::Box,
    narrow: Cell<bool>,
    power: PowerSection,
    view: RefCell<View>,
    /// What the screen itself has to say, until the next thing entered.
    note: RefCell<Option<String>>,
    empty: Cell<bool>,
    active: Cell<bool>,
    echo: Cell<bool>,
}

fn button(label: &str) -> gtk::Button {
    let button = gtk::Button::with_label(label);
    button.set_halign(gtk::Align::Center);
    button
}

fn picture(account: &Account) -> Option<gdk::Texture> {
    halfling_screen::picture(&account.picture().into_iter().collect::<Vec<_>>())
}

/// Below this width, the corner at its usual size and what is in the middle
/// would meet.
fn is_narrow(width: i32) -> bool {
    width < 960
}

/// How much of a session's name has room beside the middle column.
fn session_chars(width: i32) -> i32 {
    (8 + (width - 640) / 16).clamp(8, 24)
}

/// A session's name in at most `chars` characters, for the closed menu.
fn short_names(chars: i32) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(move |_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let label = gtk::Label::new(None);
        label.set_xalign(0.0);
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        label.set_max_width_chars(chars);
        item.set_child(Some(&label));
    });
    factory.connect_bind(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let name = item.item().and_downcast::<gtk::StringObject>();
        if let (Some(label), Some(name)) = (item.child().and_downcast::<gtk::Label>(), name) {
            label.set_text(&name.string());
        }
    });
    factory
}

fn power_section() -> PowerSection {
    let button = gtk::MenuButton::new();
    button.set_icon_name("system-shutdown-symbolic");
    button.add_css_class("circular");
    button.set_tooltip_text(Some("Power"));
    button.update_property(&[gtk::accessible::Property::Label("Power")]);

    let menu = gtk::Box::new(gtk::Orientation::Vertical, 2);
    let rows = Power::ALL
        .iter()
        .map(|&power| {
            let row = gtk::Button::with_label(power.name());
            row.add_css_class("flat");
            menu.append(&row);
            (power, row)
        })
        .collect();
    let confirmation = Confirmation::new();
    confirmation.root.set_visible(false);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(&menu);
    content.append(&confirmation.root);
    let popover = gtk::Popover::new();
    popover.set_child(Some(&content));
    button.set_popover(Some(&popover));
    PowerSection {
        button,
        menu,
        rows,
        confirmation,
        state: Cell::default(),
    }
}

impl Ui {
    /// `accounts` is what is listed: nothing, where names are typed.
    pub fn new(
        accounts: Vec<Account>,
        sessions: &[Session],
        time_format: &'static str,
        system: System,
        send: impl Fn(Input) + 'static,
    ) -> Rc<Self> {
        let window = gtk::Window::new();
        window.add_css_class("halfling-greeter");
        window.set_title(Some("Log in"));
        window.set_decorated(false);

        let clock = Clock::new();

        let avatar = halfling_screen::avatar("", None);
        let name = gtk::Label::new(None);
        name.add_css_class("title-3");
        name.add_css_class("halfling-user-name");
        name.set_halign(gtk::Align::Center);
        name.set_wrap(true);
        name.set_max_width_chars(32);
        let entry = halfling_screen::password_entry();
        seal(&window, &entry);
        let caps = halfling_screen::caps_lock_warning();
        let status = halfling_screen::status_label();
        let confirm = button("Log In");
        confirm.add_css_class("pill");
        confirm.add_css_class("suggested-action");
        confirm.set_visible(false);
        let finger = IndicatorRow::new("auth-fingerprint-symbolic");
        let face = IndicatorRow::new("camera-web-symbolic");

        let prompt = gtk::Box::new(gtk::Orientation::Vertical, 12);
        prompt.append(&avatar);
        prompt.append(&name);
        prompt.append(&entry);
        prompt.append(&caps);
        prompt.append(&status);
        prompt.append(&confirm);
        prompt.append(&finger.row);
        prompt.append(&face.row);

        let typed_name = gtk::Entry::new();
        typed_name.set_placeholder_text(Some("User name"));
        typed_name.set_halign(gtk::Align::Center);
        typed_name.set_width_request(320);
        typed_name.set_max_length(256);
        typed_name.update_property(&[gtk::accessible::Property::Label("User name")]);
        let typing = gtk::Box::new(gtk::Orientation::Vertical, 12);
        typing.append(&typed_name);
        let back = button("Back");
        back.set_visible(!accounts.is_empty());
        typing.append(&back);

        let pages = gtk::Stack::new();
        pages.set_vhomogeneous(false);
        pages.add_named(&prompt, Some("prompt"));
        pages.add_named(&typing, Some("name"));

        let users = gtk::ListBox::new();
        users.add_css_class("boxed-list");
        users.set_selection_mode(gtk::SelectionMode::Single);
        users.update_property(&[gtk::accessible::Property::Label("Users")]);
        for account in &accounts {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            row.set_margin_top(6);
            row.set_margin_bottom(6);
            row.set_margin_start(12);
            row.set_margin_end(12);
            let small = adw::Avatar::new(32, Some(&account.real_name), true);
            small.set_custom_image(picture(account).as_ref());
            small.set_accessible_role(gtk::AccessibleRole::Presentation);
            row.append(&small);
            row.append(&gtk::Label::new(Some(&account.real_name)));
            let item = gtk::ListBoxRow::new();
            item.set_child(Some(&row));
            item.update_property(&[gtk::accessible::Property::Label(&account.real_name)]);
            users.append(&item);
        }
        let scrolled = gtk::ScrolledWindow::new();
        scrolled.set_child(Some(&users));
        scrolled.set_hscrollbar_policy(gtk::PolicyType::Never);
        scrolled.set_propagate_natural_height(true);
        scrolled.set_max_content_height(220);
        scrolled.set_halign(gtk::Align::Center);
        scrolled.set_width_request(320);
        scrolled.set_visible(accounts.len() > 1);
        let other = button("Not listed?");
        other.add_css_class("flat");
        other.set_visible(!accounts.is_empty());

        let below = gtk::Box::new(gtk::Orientation::Vertical, 6);
        pages.set_margin_top(24);
        below.append(&pages);
        scrolled.set_margin_top(18);
        below.append(&scrolled);
        below.append(&other);
        let stage = Stage::new(&clock, &below);

        let names: Vec<&str> = sessions
            .iter()
            .map(|session| session.name.as_str())
            .collect();
        let session = gtk::DropDown::from_strings(&names);
        session.set_tooltip_text(Some("Session"));
        session.update_property(&[gtk::accessible::Property::Label("Session")]);
        session.set_visible(sessions.len() > 1);
        let layout = gtk::Label::new(None);
        layout.set_visible(false);
        let power = power_section();
        // The list that drops down keeps the whole names.
        session.set_list_factory(session.factory().as_ref());

        let corner = gtk::Box::new(gtk::Orientation::Horizontal, 18);
        corner.set_halign(gtk::Align::End);
        corner.set_valign(gtk::Align::End);
        corner.set_margin_end(24);
        corner.set_margin_bottom(24);
        corner.append(&layout);
        corner.append(&session);
        corner.append(&power.button);
        // Only for the keyboard layout, and only on a narrow screen.
        let other_corner = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        other_corner.set_halign(gtk::Align::Start);
        other_corner.set_valign(gtk::Align::End);
        other_corner.set_margin_start(24);
        other_corner.set_margin_bottom(32);

        let overlay = gtk::Overlay::new();
        // A low screen scrolls rather than losing the entry.
        let page = gtk::ScrolledWindow::new();
        page.set_hscrollbar_policy(gtk::PolicyType::Never);
        page.set_child(Some(&stage));
        overlay.set_child(Some(&page));
        overlay.add_overlay(&corner);
        overlay.add_overlay(&other_corner);
        // Small and low, in the corner the session and power are not in.
        let logo = system.show_logo.then(|| {
            let logo = Logo::new(Lockup::Stacked, 88, system.accent);
            logo.widget.set_halign(gtk::Align::Start);
            logo.widget.set_valign(gtk::Align::End);
            logo.widget.set_margin_start(32);
            logo.widget.set_margin_bottom(32);
            logo.widget.set_can_target(false);
            // Until the screen's height is known.
            logo.widget.set_visible(false);
            overlay.add_overlay(&logo.widget);
            logo
        });
        // The listed user's wallpaper goes behind everything.
        let backdrop = system.wallpapers.then(Backdrop::new);
        match &backdrop {
            Some(backdrop) => window.set_child(Some(&backdrop.behind(&overlay))),
            None => window.set_child(Some(&overlay)),
        }

        let accent = gtk::CssProvider::new();
        if let Some(display) = gtk::gdk::Display::default() {
            gtk::style_context_add_provider_for_display(
                &display,
                &accent,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
            );
        }
        let ui = Rc::new(Self {
            accent: AccentStyle::new(accent),
            send: Box::new(send),
            accounts,
            time_format,
            window,
            backdrop,
            system,
            style: adw::StyleManager::default().color_scheme(),
            generated: Cell::default(),
            shape: Cell::default(),
            drawn: RefCell::default(),
            logo,
            clock,
            stage,
            last_input: Cell::new(Instant::now()),
            pages,
            avatar,
            name,
            entry,
            caps,
            status,
            confirm,
            finger,
            face,
            typed_name,
            users,
            session,
            session_chars: Cell::default(),
            layout,
            corner,
            other_corner,
            narrow: Cell::default(),
            power,
            view: RefCell::default(),
            note: RefCell::default(),
            empty: Cell::new(true),
            active: Cell::default(),
            echo: Cell::default(),
        });
        ui.connect(&other, &back);
        ui.draw();
        ui
    }

    fn connect(self: &Rc<Self>, other: &gtk::Button, back: &gtk::Button) {
        let ui = Rc::downgrade(self);
        self.window.connect_realize(move |window| {
            let ui = ui.clone();
            if let Some(surface) = window.surface() {
                surface.connect_layout(move |surface, width, height| {
                    if let Some(ui) = ui.upgrade() {
                        ui.shape.set(Some(((width, height), surface.scale())));
                        ui.show_logo();
                        ui.fit_corner(width);
                        ui.draw_generated();
                    }
                });
            }
        });
        let ui = Rc::downgrade(self);
        self.entry.connect_activate(move |entry| {
            let Some(ui) = ui.upgrade() else { return };
            if !entry.is_editable() {
                return;
            }
            ui.note.replace(None);
            match take_secret(entry) {
                None => (ui.send)(Input::TooLong),
                Some(secret) if secret.bytes().is_empty() => (ui.send)(Input::Enter),
                Some(secret) => (ui.send)(Input::Submit(secret)),
            }
        });
        let ui = Rc::downgrade(self);
        self.entry.connect_changed(move |entry| {
            let Some(ui) = ui.upgrade() else { return };
            let empty = entry.text().is_empty();
            if ui.empty.replace(empty) != empty {
                (ui.send)(Input::Entry { empty });
            }
        });
        let ui = Rc::downgrade(self);
        self.confirm.connect_clicked(move |_| {
            if let Some(ui) = ui.upgrade() {
                (ui.send)(Input::Enter);
                ui.entry.grab_focus();
            }
        });

        let ui = Rc::downgrade(self);
        self.users.connect_row_activated(move |_, row| {
            let Some(ui) = ui.upgrade() else { return };
            let Some(account) = usize::try_from(row.index())
                .ok()
                .and_then(|at| ui.accounts.get(at))
            else {
                return;
            };
            ui.pages.set_visible_child_name("prompt");
            (ui.send)(Input::Show(account.name.clone()));
            ui.entry.grab_focus();
        });
        let ui = Rc::downgrade(self);
        other.connect_clicked(move |_| {
            if let Some(ui) = ui.upgrade() {
                ui.clear_entry();
                ui.users.unselect_all();
                ui.pages.set_visible_child_name("name");
                ui.typed_name.set_text("");
                ui.typed_name.grab_focus();
                (ui.send)(Input::Leave);
            }
        });
        let ui = Rc::downgrade(self);
        back.connect_clicked(move |_| {
            if let Some(ui) = ui.upgrade() {
                ui.back();
            }
        });
        let ui = Rc::downgrade(self);
        self.typed_name.connect_activate(move |typed| {
            let Some(ui) = ui.upgrade() else { return };
            let name = typed.text().trim().to_owned();
            if usable_name(&name) {
                ui.pages.set_visible_child_name("prompt");
                (ui.send)(Input::Show(name));
                ui.entry.grab_focus();
            }
        });

        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let ui = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, _| {
            let Some(ui) = ui.upgrade() else {
                return glib::Propagation::Proceed;
            };
            ui.activity();
            let resting = !ui.stage.is_open();
            ui.open();
            if resting && halfling_screen::only_wakes(key) {
                return glib::Propagation::Stop;
            }
            if key != gdk::Key::Escape {
                return glib::Propagation::Proceed;
            }
            let focus = gtk::prelude::GtkWindowExt::focus(&ui.window);
            let in_widget = |widget: &gtk::Widget| {
                focus
                    .as_ref()
                    .is_some_and(|focus| focus == widget || focus.is_ancestor(widget))
            };
            if in_widget(ui.entry.upcast_ref()) {
                if ui.entry.text().is_empty() && ui.unused() {
                    ui.stage.set_open(false);
                }
                (ui.send)(Input::Escape {
                    empty: ui.entry.text().is_empty(),
                });
                glib::Propagation::Stop
            } else if in_widget(ui.typed_name.upcast_ref()) && !ui.accounts.is_empty() {
                ui.back();
                glib::Propagation::Stop
            } else {
                // Menus close themselves.
                glib::Propagation::Proceed
            }
        });
        self.window.add_controller(keys);

        let click = gtk::GestureClick::new();
        click.set_button(0);
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let ui = Rc::downgrade(self);
        click.connect_pressed(move |_, _, _, _| {
            if let Some(ui) = ui.upgrade() {
                ui.activity();
                ui.open();
            }
        });
        self.window.add_controller(click);
        let motion = gtk::EventControllerMotion::new();
        let ui = Rc::downgrade(self);
        let from = Cell::new(None::<(f64, f64)>);
        motion.connect_motion(move |_, x, y| {
            // The first event only says where the pointer already was.
            let moved = from
                .replace(Some((x, y)))
                .is_some_and(|(a, b)| (a - x).abs() + (b - y).abs() > 1.0);
            if moved && let Some(ui) = ui.upgrade() {
                ui.last_input.set(Instant::now());
                ui.activity();
            }
        });
        self.window.add_controller(motion);

        for (power, row) in &self.power.rows {
            let power = *power;
            let ui = Rc::downgrade(self);
            row.connect_clicked(move |_| {
                let Some(ui) = ui.upgrade() else { return };
                let now = ui.change_power(|menu| menu.choose(power, Instant::now()));
                match now {
                    Some(power) => {
                        ui.power.button.popdown();
                        (ui.send)(Input::Power(power));
                    }
                    // The safe answer is the one Enter gives.
                    None => {
                        ui.power.confirmation.cancel.grab_focus();
                    }
                }
            });
        }
        let ui = Rc::downgrade(self);
        self.power.confirmation.cancel.connect_clicked(move |_| {
            let Some(ui) = ui.upgrade() else { return };
            let asked = ui.change_power(PowerMenu::cancel);
            if let Some((_, row)) = ui.power.rows.iter().find(|(p, _)| Some(*p) == asked) {
                row.grab_focus();
            }
        });
        let ui = Rc::downgrade(self);
        self.power.confirmation.confirm.connect_clicked(move |_| {
            let Some(ui) = ui.upgrade() else { return };
            if let Some(power) = ui.change_power(|menu| menu.confirm(Instant::now())) {
                ui.power.button.popdown();
                (ui.send)(Input::Power(power));
            }
        });
        if let Some(popover) = self.power.button.popover() {
            let ui = Rc::downgrade(self);
            popover.connect_show(move |_| {
                if let Some(ui) = ui.upgrade() {
                    ui.change_power(|menu| *menu = PowerMenu::Open);
                    if let Some((_, row)) = ui.power.rows.first() {
                        row.grab_focus();
                    }
                }
            });
        }
    }

    /// The clock makes way for logging in.
    fn open(&self) {
        self.last_input.set(Instant::now());
        self.stage.set_open(true);
    }

    /// Whether nothing is going on that somebody would want to see.
    fn unused(&self) -> bool {
        let view = self.view.borrow();
        !view.checking
            && !view.starting
            && !view.confirm
            && self.entry.text().is_empty()
            && self.typed_name.text().is_empty()
            && !self.power.button.is_active()
    }

    fn activity(&self) {
        if !self.active.replace(true) {
            (self.send)(Input::Activity);
        }
    }

    fn change_power<T>(&self, change: impl FnOnce(&mut PowerMenu<Power>) -> T) -> T {
        let mut state = self.power.state.get();
        let result = change(&mut state);
        self.power.state.set(state);
        match state {
            PowerMenu::Confirming(power, _) => {
                self.power.confirmation.ask(power.question(), power.name());
                self.power.menu.set_visible(false);
                self.power.confirmation.root.set_visible(true);
            }
            PowerMenu::Open | PowerMenu::Closed => {
                self.power.confirmation.root.set_visible(false);
                self.power.menu.set_visible(true);
            }
        }
        result
    }

    /// From typing a name to the list, and the user that was picked there.
    fn back(&self) {
        self.pages.set_visible_child_name("prompt");
        let row = self
            .users
            .selected_row()
            .or_else(|| self.users.row_at_index(0));
        if let Some(row) = row {
            row.activate();
        }
    }

    pub fn present(self: &Rc<Self>, type_a_name: bool) {
        self.window.fullscreen();
        self.window.present();
        if type_a_name {
            self.pages.set_visible_child_name("name");
            self.typed_name.grab_focus();
            self.show_system();
        } else {
            self.entry.grab_focus();
        }
    }

    /// The listed account of that name, or one that was typed.
    pub fn account(&self, name: &str) -> Account {
        self.accounts
            .iter()
            .find(|account| account.name == name)
            .cloned()
            .unwrap_or_else(|| Account::named(name))
    }

    /// The listed user's wallpaper and accent, or else the system's. Only for
    /// an account that is listed: for a typed name it would tell that the name
    /// exists.
    fn show_looks(self: &Rc<Self>, name: Option<&str>) {
        let listed = name.filter(|name| self.accounts.iter().any(|a| a.name == *name));
        let own = listed.and_then(|name| Some((backdrop::login_directory(name)?, uid_of(name)?)));
        let accent = own.as_ref().and_then(|(directory, uid)| {
            backdrop::read_accent(&directory.join(backdrop::LOGIN_ACCENT), Some(*uid))
        });
        self.accent.set(accent);
        let accent = accent.unwrap_or(self.system.accent);
        if let Some(logo) = &self.logo {
            logo.set_accent(accent);
        }
        let Some(backdrop) = &self.backdrop else {
            return;
        };
        let said = own.as_ref().and_then(|(directory, uid)| {
            backdrop::read_source(&directory.join(backdrop::LOGIN_SOURCE), Some(*uid))
        });
        let copy = own.as_ref().and_then(|(directory, uid)| {
            backdrop::read(&directory.join(backdrop::LOGIN_FILE), Some(*uid))
        });
        let shown = behind(said, copy.is_some(), self.system.seed);
        let seed = match shown {
            Behind::Generated(seed) => Some(seed),
            Behind::Copy | Behind::Nothing => None,
        };
        self.generated.set(seed.map(|seed| (seed, accent)));
        // halfling's own is dark in both styles, and what stands on it has to
        // be read.
        let style = adw::StyleManager::default();
        if seed.is_some() {
            style.set_color_scheme(adw::ColorScheme::ForceDark);
            self.window.add_css_class("halfling-generated");
            self.draw_generated();
        } else {
            style.set_color_scheme(self.style);
            self.window.remove_css_class("halfling-generated");
            backdrop.show(copy.filter(|_| shown == Behind::Copy).as_ref());
        }
        self.show_logo();
    }

    /// Before a user is chosen.
    fn show_system(self: &Rc<Self>) {
        self.show_looks(None);
    }

    /// On a narrow screen the corner reaches under the middle column, where
    /// the password is typed: it is drawn closer together, long session names
    /// are cut short, and the keyboard layout goes to the other corner.
    fn fit_corner(&self, width: i32) {
        let chars = session_chars(width);
        if self.session_chars.replace(chars) != chars {
            self.session.set_factory(Some(&short_names(chars)));
        }
        let narrow = is_narrow(width);
        if self.narrow.replace(narrow) == narrow {
            return;
        }
        self.corner.set_spacing(if narrow { 6 } else { 18 });
        self.corner.set_margin_end(if narrow { 12 } else { 24 });
        if narrow {
            self.corner.remove(&self.layout);
            self.other_corner.append(&self.layout);
        } else {
            self.other_corner.remove(&self.layout);
            self.corner.prepend(&self.layout);
        }
    }

    /// The small logo, where there is room and the wallpaper has none.
    fn show_logo(&self) {
        if let Some(logo) = &self.logo {
            let fits = self
                .shape
                .get()
                .is_some_and(|((_, height), _)| logo_fits(height));
            logo.widget
                .set_visible(fits && self.generated.get().is_none());
        }
    }

    /// Puts halfling's own up, drawing it off the main loop if it is not at
    /// hand.
    fn draw_generated(self: &Rc<Self>) {
        let (Some(spec), Some(backdrop)) = (self.spec(), &self.backdrop) else {
            return;
        };
        let drawn = self.drawn.borrow();
        if let Some((_, texture)) = drawn.iter().find(|(known, _)| *known == spec) {
            backdrop.show_generated(texture);
            return;
        }
        drop(drawn);
        let ui = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let canvas = gio::spawn_blocking(move || generated::render(&spec)).await;
            let Some(ui) = ui.upgrade() else { return };
            let Some(canvas) = canvas.ok().flatten() else {
                log::warn!("cannot draw the wallpaper");
                return;
            };
            let texture = canvas.texture();
            let mut drawn = ui.drawn.borrow_mut();
            if drawn.len() >= DRAWN {
                drawn.remove(0);
            }
            drawn.push((spec, texture.clone()));
            drop(drawn);
            // Another user may have been picked meanwhile.
            if ui.spec() == Some(spec)
                && let Some(backdrop) = &ui.backdrop
            {
                backdrop.show_generated(&texture);
            }
        });
    }

    fn spec(&self) -> Option<generated::Spec> {
        let (seed, accent) = self.generated.get()?;
        let (size, scale) = self.shape.get()?;
        let size = generated::physical(size, scale);
        Some(generated::Spec::new(size, scale, seed, accent).clear_of_the_prompt())
    }

    pub fn set_user(self: &Rc<Self>, account: &Account) {
        self.show_looks(Some(&account.name));
        self.name.set_text(&account.real_name);
        self.avatar.set_text(Some(&account.real_name));
        self.avatar.set_custom_image(picture(account).as_ref());
        let row = self
            .accounts
            .iter()
            .position(|listed| listed.name == account.name)
            .and_then(|at| self.users.row_at_index(at as i32));
        match row {
            Some(row) => self.users.select_row(Some(&row)),
            None => self.users.unselect_all(),
        }
        self.window.announce(
            &format!("Logging in {}", account.real_name),
            gtk::AccessibleAnnouncementPriority::Medium,
        );
    }

    pub fn session(&self) -> usize {
        self.session.selected() as usize
    }

    pub fn set_session(&self, at: usize) {
        self.session.set_selected(at as u32);
    }

    pub fn clear_entry(&self) {
        self.entry.set_text("");
    }

    pub fn too_long(&self) {
        self.clear_entry();
        self.note
            .replace(Some("That is too long for a password".into()));
        self.draw();
        halfling_screen::shake(&self.entry);
    }

    pub fn failed(&self, what: &str) {
        self.note.replace(Some(what.into()));
        self.draw();
        self.open();
        self.window
            .announce(what, gtk::AccessibleAnnouncementPriority::Medium);
    }

    pub fn shake(&self, factor: Option<Factor>) {
        match factor {
            None => halfling_screen::shake(&self.entry),
            Some(Factor::Fingerprint) => halfling_screen::shake(&self.finger.row),
            Some(Factor::Face) => halfling_screen::shake(&self.face.row),
        }
    }

    pub fn show(&self, view: View) {
        if *self.view.borrow() == view {
            return;
        }
        let old = self.view.replace(view.clone());
        self.draw();
        // Somebody at the reader or the camera has touched no key yet.
        if speaks_up(&old.fingerprint, &view.fingerprint)
            || speaks_up(&old.face, &view.face)
            || (view.confirm && !old.confirm)
            || (view.starting && !old.starting)
            || (view.error.is_some() && view.error != old.error)
        {
            self.open();
        }
        self.announce(&old, &view);
        // Typing is what comes next, whenever it may.
        let ready = !view.checking && !view.starting;
        if ready && (old.checking || old.starting) {
            self.entry.grab_focus();
        }
    }

    fn announce(&self, old: &View, new: &View) {
        let mut said = Vec::new();
        if new.checking && !old.checking {
            said.push("Checking".to_owned());
        }
        if new.starting && !old.starting {
            said.push("Starting the session".to_owned());
        }
        if let Some(error) = &new.error
            && old.error.as_ref() != Some(error)
        {
            said.push(error.clone());
        }
        said.extend(
            new.info
                .iter()
                .filter(|line| !old.info.contains(line))
                .cloned(),
        );
        if let Some((prompt, _)) = &new.prompt
            && old.prompt.as_ref().map(|p| &p.0) != Some(prompt)
        {
            said.push(prompt.clone());
        }
        for (before, now) in [(&old.fingerprint, &new.fingerprint), (&old.face, &new.face)] {
            if let Some(now) = now
                && before.as_ref() != Some(now)
            {
                said.push(now.text.clone());
            }
        }
        if !said.is_empty() {
            self.window.announce(
                &said.join(". "),
                gtk::AccessibleAnnouncementPriority::Medium,
            );
        }
    }

    pub fn set_keyboard(&self, caps_lock: bool, layout: Option<String>) {
        if caps_lock && !self.caps.is_visible() {
            self.window.announce(
                "Caps Lock is on",
                gtk::AccessibleAnnouncementPriority::Medium,
            );
        }
        self.caps.set_visible(caps_lock);
        self.layout.set_visible(layout.is_some());
        if let Some(layout) = layout {
            self.layout.set_text(&layout);
            self.layout
                .update_property(&[gtk::accessible::Property::Label(&format!(
                    "Keyboard layout: {layout}"
                ))]);
        }
    }

    /// Once a second: the clock, and back to it alone when nobody is there.
    pub fn tick(&self) {
        self.clock.tick(self.time_format);
        if self.last_input.get().elapsed() > PATIENCE && self.unused() {
            self.stage.set_open(false);
        }
    }

    fn draw(&self) {
        let view = self.view.borrow();
        let busy = view.checking || view.starting;
        self.entry.set_editable(!busy);
        let placeholder = match &view.prompt {
            // "Password: "
            Some((prompt, _)) => prompt.trim_end().trim_end_matches(':'),
            None => "Password",
        };
        self.entry.set_placeholder_text(Some(placeholder));
        self.entry
            .update_property(&[gtk::accessible::Property::Label(placeholder)]);
        // An answer that may be echoed, such as a one-time code, is. Only at
        // a change, so that the reveal button is left alone otherwise.
        let echo = view.prompt.as_ref().is_some_and(|(_, visible)| *visible);
        if self.echo.replace(echo) != echo
            && let Some(text) = self.entry.first_child().and_downcast::<gtk::Text>()
        {
            text.set_visibility(echo);
        }

        let note = self.note.borrow();
        let error = view.error.as_deref().or(note.as_deref());
        let status = if view.starting {
            "Logging in…".to_owned()
        } else if view.checking {
            "Checking…".to_owned()
        } else {
            error
                .into_iter()
                .chain(view.info.iter().map(String::as_str))
                .collect::<Vec<_>>()
                .join("\n")
        };
        halfling_screen::show_status(&self.status, &status);
        if error.is_some() && !busy {
            self.status.add_css_class("error");
        } else {
            self.status.remove_css_class("error");
        }
        self.confirm.set_visible(view.confirm);
        self.confirm
            .set_label(if view.starting || view.face.is_none() {
                "Log In"
            } else {
                "Confirm Face Login"
            });
        self.finger.show(view.fingerprint.as_ref());
        self.face.show(view.face.as_ref());
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_corner_is_drawn_together_only_where_it_would_meet_the_entry() {
        for width in [640, 731, 853] {
            assert!(super::is_narrow(width));
        }
        for width in [960, 1280, 1920] {
            assert!(!super::is_narrow(width));
        }
    }

    #[test]
    fn a_session_name_is_cut_to_the_room_there_is() {
        let chars = [320, 640, 731, 853, 960, 3840].map(super::session_chars);
        assert_eq!(chars, [8, 8, 13, 21, 24, 24]);
    }
}
