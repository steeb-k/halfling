//! The quick settings panel: a layer surface of its own beside the status
//! button, after GNOME's. It only shows state and sends what was asked for to
//! the shell, which gives it the result.

mod choices;
mod lists;
mod model;
mod power;
mod widgets;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk::accessible::Property;
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;
use halfling_config::Config;
use halfling_ipc::SettingsPage;
use halfling_screen::prompt::{self, Question};
use halfling_screen::streams::StreamList;
use halfling_services::Secret;
use halfling_services::{
    Subscription, airplane, audio, bluetooth, brightness, network, power_profile,
};
use relm4::adw;

pub use choices::{
    NetworkPick, Rescan, double_press, pick_network, rescan, still_there, title as network_title,
};
pub use lists::List;
pub use model::{StatusClick, corner};

use crate::app::Msg;
use crate::app::system::SystemMsg;
use crate::bar::Update;
use crate::bar::status::{battery_indicator, volume_icon};
use crate::layer::{self, Edge, KeyboardMode, Layer, Zone};
use crate::session::SessionAction;
use lists::Lists;
use model::Pill;
use power::PowerSection;
use widgets::{SliderRow, Tile, icon_button};

const NAMESPACE: &str = "halfling-quick-settings";
/// Between the surface and the screen edges or bar; the card has its own margin
/// for its shadow.
const MARGIN: i32 = 4;
const WIDTH: i32 = 400;
/// The least a button is wide and tall, for a finger.
const TARGET: i32 = 44;

/// What the panel asks of the shell.
#[derive(Debug, Clone)]
pub enum PanelMsg {
    /// 0 to 1.5.
    Volume(f64),
    Muted(bool),
    /// 0 to 1.
    Brightness(f64),
    Wifi(bool),
    Bluetooth(bool),
    Airplane(bool),
    /// Start or stop the saved hotspot.
    Hotspot,
    /// Open or close the list under a switch.
    List(List),
    /// The row with this key was pressed.
    Pick(List, String),
    DarkStyle,
    DoNotDisturb(bool),
    KeepAwake(bool),
    Session(SessionAction),
    /// Open the settings application, at a page.
    Settings(Option<SettingsPage>),
    /// The keyboard focus went elsewhere.
    FocusLost,
    Close,
    /// Show the current state again.
    Sync,
}

/// The switches, in the order they fill the grid.
const WIFI: usize = 0;
const WIRED: usize = 1;
const BLUETOOTH: usize = 2;
const POWER_MODE: usize = 3;
const DARK: usize = 4;
const DND: usize = 5;
const KEEP_AWAKE: usize = 6;
const AIRPLANE: usize = 7;
const HOTSPOT: usize = 8;
/// How many there are.
const PILLS: usize = 9;

/// The switch a list belongs to.
fn pill_of(list: List) -> usize {
    match list {
        List::Networks => WIFI,
        List::Devices => BLUETOOTH,
        List::PowerModes => POWER_MODE,
    }
}

pub struct QuickSettings {
    window: gtk::Window,
    battery: gtk::Box,
    battery_icon: gtk::Image,
    battery_text: gtk::Label,
    power: Rc<PowerSection>,
    mute: gtk::ToggleButton,
    /// Where a password or a pairing is asked, and what is being asked.
    question: gtk::Box,
    asked: RefCell<Option<(u64, Question)>>,
    /// Where the keyboard was when it was asked.
    asked_from: glib::WeakRef<gtk::Widget>,
    /// Why the last switch did nothing.
    message: gtk::Label,
    /// The last one shown of airplane mode.
    airplane_error: RefCell<Option<String>>,
    volume: SliderRow,
    /// The programs' own volumes, under a button that opens them.
    applications: Applications,
    /// Holds the whole panel, which scrolls where the screen is too low.
    scroller: gtk::ScrolledWindow,
    brightness: SliderRow,
    grid: gtk::Grid,
    /// What a switch opens under it.
    lists: Lists,
    /// The row of the grid it is in.
    list_row: Cell<Option<i32>>,
    power_profile: power_profile::State,
    pills: Rc<[Tile; PILLS]>,
    /// Which switches the grid holds now.
    placed: Cell<[bool; PILLS]>,
    shown: RefCell<[bool; PILLS]>,
    /// Whether the window has had the keyboard since it was shown.
    had_focus: Rc<Cell<bool>>,
    audio: audio::State,
    backlight: brightness::State,
    /// `audio.max` and `brightness.min`, in percent.
    volume_max: u32,
    brightness_min: u32,
    /// The bar's thickness.
    bar: u32,
}

/// The button under the volume slider, and what it opens.
struct Applications {
    button: gtk::ToggleButton,
    revealer: gtk::Revealer,
    list: StreamList,
    _playing: Subscription,
}

impl Applications {
    fn new(audio: &audio::Audio) -> Self {
        let button = gtk::ToggleButton::new();
        button.add_css_class("flat");
        button.set_height_request(TARGET);
        button.update_property(&[Property::Label("Application volumes")]);
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let label = gtk::Label::new(Some("Applications"));
        label.set_xalign(0.0);
        label.set_hexpand(true);
        let arrow = gtk::Image::from_icon_name("pan-end-symbolic");
        line.append(&label);
        line.append(&arrow);
        button.set_child(Some(&line));
        let list = StreamList::new(audio, false);
        let revealer = gtk::Revealer::new();
        revealer.set_child(Some(list.widget()));
        // Closed, it takes no spacing either.
        revealer.set_visible(false);
        revealer.connect_child_revealed_notify(|revealer| {
            if !revealer.reveals_child() {
                revealer.set_visible(false);
            }
        });
        let opened = revealer.clone();
        button.connect_toggled(move |button| {
            let open = button.is_active();
            arrow.set_icon_name(Some(if open {
                "pan-down-symbolic"
            } else {
                "pan-end-symbolic"
            }));
            if open {
                opened.set_visible(true);
            }
            opened.set_reveal_child(open);
        });
        button.set_visible(!list.is_empty());
        let (shown, expander, open) = (list.clone(), button.clone(), revealer.clone());
        let playing = audio.subscribe_streams(move |_| {
            shown.show();
            expander.set_visible(!shown.is_empty());
            if shown.is_empty() {
                expander.set_active(false);
                open.set_reveal_child(false);
            }
        });
        Self {
            button,
            revealer,
            list,
            _playing: playing,
        }
    }

    fn close(&self) {
        self.button.set_active(false);
        self.list.release();
    }
}

/// The most the panel may be tall on the lowest screen there is, leaving room
/// for the bar and margins.
fn tallest(bar: u32) -> Option<i32> {
    let monitors = gdk::Display::default()?.monitors();
    let lowest = (0..monitors.n_items())
        .filter_map(|at| monitors.item(at).and_downcast::<gdk::Monitor>())
        .map(|monitor| monitor.geometry().height())
        .min()?;
    let taken = i32::try_from(bar).unwrap_or(0) + 4 * MARGIN + 16;
    Some((lowest - taken).max(200))
}

/// Scrolls down to all of `shown`, or as much as fits, once it has its size.
fn bring_into_view(view: &gtk::ScrolledWindow, shown: &impl IsA<gtk::Widget>) {
    let (view, shown) = (view.downgrade(), shown.as_ref().downgrade());
    glib::timeout_add_local_once(Duration::from_millis(50), move || {
        let (Some(view), Some(shown)) = (view.upgrade(), shown.upgrade()) else {
            return;
        };
        if let Some(bounds) = shown.compute_bounds(&view) {
            let at = view.vadjustment();
            let top = f64::from(bounds.y());
            let below = top + f64::from(bounds.height()) + 12.0 - at.page_size();
            if below > 0.0 {
                at.set_value(at.value() + below.min(top));
            }
        }
    });
}

/// Fails only during shutdown.
fn send(shell: &relm4::Sender<Msg>, message: PanelMsg) {
    let _ = shell.send(Msg::Panel(message));
}

impl QuickSettings {
    /// Builds the panel, hidden.
    pub fn new(shell: &relm4::Sender<Msg>, sound: &audio::Audio) -> Self {
        // Over fullscreen windows too, as it can be opened from the keyboard.
        // No zone of its own, and clear of the bar's.
        let window = layer::window(
            NAMESPACE,
            Layer::Overlay,
            KeyboardMode::OnDemand,
            Zone::Clear,
        );
        window.add_css_class("halfling-quick-settings");
        window.set_title(Some("halfling quick settings"));
        window.update_property(&[Property::Label("Quick settings")]);
        layer::margin(&window, &layer::ALL, MARGIN);
        // So that it shrinks again when the power menu closes.
        window.set_resizable(false);
        // The compositor closes it when its monitor goes; it is used again.
        window.set_hide_on_close(true);

        // The power menu brings its own space, so that none is left when it is
        // closed.
        let surface = gtk::Box::new(gtk::Orientation::Vertical, 0);
        surface.add_css_class("qs-content");
        surface.set_width_request(WIDTH);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
        surface.append(&content);

        // Header: the battery, then the buttons.
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let battery = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let battery_icon = gtk::Image::new();
        let battery_text = gtk::Label::new(None);
        battery_text.set_ellipsize(gtk::pango::EllipsizeMode::End);
        battery_text.set_max_width_chars(24);
        battery.append(&battery_icon);
        battery.append(&battery_text);
        battery.set_visible(false);
        header.append(&battery);
        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        header.append(&spacer);
        let settings = icon_button("emblem-system-symbolic", "Settings");
        let to_shell = shell.clone();
        settings.connect_clicked(move |_| send(&to_shell, PanelMsg::Settings(None)));
        header.append(&settings);
        let lock = icon_button("system-lock-screen-symbolic", "Lock");
        let to_shell = shell.clone();
        lock.connect_clicked(move |_| {
            send(&to_shell, PanelMsg::Session(SessionAction::Lock));
        });
        header.append(&lock);
        let power = PowerSection::new(shell);
        header.append(&power.button);
        content.append(&header);
        let question = gtk::Box::new(gtk::Orientation::Vertical, 0);
        question.set_visible(false);
        content.append(&question);

        let mute = gtk::ToggleButton::new();
        mute.add_css_class("circular");
        mute.add_css_class("flat");
        mute.set_size_request(TARGET, TARGET);
        mute.set_tooltip_text(Some("Mute"));
        mute.update_property(&[Property::Label("Mute")]);
        let to_shell = shell.clone();
        mute.connect_clicked(move |mute| send(&to_shell, PanelMsg::Muted(mute.is_active())));
        let volume = SliderRow::new(&mute, "Volume", shell, |percent| {
            PanelMsg::Volume(percent / 100.0)
        });
        content.append(&volume.row);
        let applications = Applications::new(sound);
        content.append(&applications.button);
        content.append(&applications.revealer);

        let sun = gtk::Image::from_icon_name("display-brightness-symbolic");
        // As wide as the mute button, so that the sliders line up.
        sun.set_size_request(TARGET, -1);
        let brightness = SliderRow::new(&sun, "Brightness", shell, |percent| {
            PanelMsg::Brightness(percent / 100.0)
        });
        content.append(&brightness.row);

        let grid = gtk::Grid::new();
        grid.set_column_homogeneous(true);
        grid.set_row_spacing(8);
        grid.set_column_spacing(8);
        let pills: Rc<[Tile; PILLS]> = Rc::new([
            Tile::split(List::Networks),
            Tile::button(),
            Tile::split(List::Devices),
            Tile::opener(),
            Tile::toggle(),
            Tile::toggle(),
            Tile::toggle(),
            Tile::toggle(),
            Tile::toggle(),
        ]);
        pills[WIFI].on_toggle(shell, PanelMsg::Wifi);
        pills[BLUETOOTH].on_toggle(shell, PanelMsg::Bluetooth);
        pills[WIRED].on_click(shell, PanelMsg::Settings(Some(SettingsPage::Network)));
        for list in List::ALL {
            pills[pill_of(list)].on_open(shell, list);
        }
        let lists = Lists::new(shell);
        pills[DARK].on_click(shell, PanelMsg::DarkStyle);
        pills[DND].on_toggle(shell, PanelMsg::DoNotDisturb);
        pills[KEEP_AWAKE].on_toggle(shell, PanelMsg::KeepAwake);
        pills[AIRPLANE].on_toggle(shell, PanelMsg::Airplane);
        pills[HOTSPOT].on_click(shell, PanelMsg::Hotspot);
        content.append(&grid);
        let message = gtk::Label::new(None);
        message.add_css_class("error");
        message.set_wrap(true);
        message.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        message.set_xalign(0.0);
        // Wraps to the panel's width rather than widening it.
        message.set_max_width_chars(30);
        message.set_lines(6);
        message.set_ellipsize(gtk::pango::EllipsizeMode::End);
        message.set_visible(false);
        content.append(&message);
        surface.append(&power.revealer);

        let scroller = gtk::ScrolledWindow::new();
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_propagate_natural_height(true);
        scroller.set_propagate_natural_width(true);
        scroller.set_child(Some(&surface));
        // The card is the part that stays: cut off by its own corners.
        scroller.add_css_class("qs-card");
        scroller.set_overflow(gtk::Overflow::Hidden);
        window.set_child(Some(&scroller));
        // What was just opened is brought into view, on a screen too low.
        for opened in [&lists.widget, &power.revealer] {
            let view = scroller.downgrade();
            opened.connect_child_revealed_notify(move |opened| {
                if opened.is_child_revealed()
                    && let Some(view) = view.upgrade()
                {
                    bring_into_view(&view, opened);
                }
            });
        }
        window.set_application(Some(&relm4::main_application()));

        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let to_shell = shell.clone();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape {
                send(&to_shell, PanelMsg::Close);
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        window.add_controller(keys);

        // A question on it is then told in a notification, or dropped.
        let to_shell = shell.clone();
        window.connect_hide(move |_| {
            let _ = to_shell.send(Msg::System(SystemMsg::Asked));
        });

        // niri gives a newly mapped on-demand surface the keyboard, and takes
        // it away on a click or a focus change elsewhere; GTK shows that here.
        let had_focus = Rc::new(Cell::new(false));
        let had = had_focus.clone();
        let to_shell = shell.clone();
        window.connect_is_active_notify(move |window| {
            if window.is_active() {
                had.set(true);
            } else if had.replace(false) && window.is_visible() {
                send(&to_shell, PanelMsg::FocusLost);
            }
        });

        let panel = Self {
            window,
            battery,
            battery_icon,
            battery_text,
            power,
            mute,
            question,
            asked: RefCell::default(),
            asked_from: glib::WeakRef::new(),
            message,
            airplane_error: RefCell::default(),
            volume,
            applications,
            scroller,
            bar: 32,
            brightness,
            grid,
            lists,
            list_row: Cell::default(),
            power_profile: power_profile::State::default(),
            pills,
            placed: Cell::default(),
            shown: RefCell::default(),
            had_focus,
            audio: audio::State::default(),
            backlight: brightness::State::default(),
            volume_max: 100,
            brightness_min: 1,
        };

        // Follows the switch itself, the desktop's preference and the config.
        let pills = Rc::downgrade(&panel.pills);
        adw::StyleManager::default().connect_dark_notify(move |style| {
            if let Some(pills) = pills.upgrade() {
                pills[DARK].show(&model::dark_style(style.is_dark()));
            }
        });
        panel.show_dark_style();
        panel.volume.row.set_visible(false);
        panel.brightness.row.set_visible(false);
        panel
    }

    /// Takes up what the config says about placement and slider ranges.
    pub fn configure(&mut self, config: &Config) {
        let corner = model::corner(config.bar.position);
        let vertical = if corner.top { Edge::Top } else { Edge::Bottom };
        let horizontal = if corner.right {
            Edge::Right
        } else {
            Edge::Left
        };
        layer::anchor(&self.window, &[vertical, horizontal]);
        self.volume_max = config.audio.max;
        self.applications.list.set_max(config.audio.max);
        self.bar = config.bar.size;
        self.brightness_min = config.brightness.min;
        self.show_volume();
        self.show_brightness();
    }

    /// Airplane mode and the hotspot, which the bar shows nothing of.
    pub fn show_radios(
        &self,
        airplane: &airplane::State,
        hotspot: Option<&network::hotspot::Saved>,
    ) {
        self.set_pill(AIRPLANE, model::airplane(airplane));
        self.set_pill(HOTSPOT, model::hotspot(hotspot));
        // Said once, not at every change of a radio.
        let before = self.airplane_error.replace(airplane.error.clone());
        if let Some(error) = &airplane.error
            && before != airplane.error
        {
            self.show_message(error);
        }
    }

    pub fn show_keep_awake(&self, on: bool) {
        self.set_pill(KEEP_AWAKE, Some(model::keep_awake(on)));
    }

    /// Also puts the switch right after a click that changed nothing.
    pub fn show_dark_style(&self) {
        let dark = adw::StyleManager::default().is_dark();
        self.set_pill(DARK, Some(model::dark_style(dark)));
    }

    pub fn visible(&self) -> bool {
        self.window.is_visible()
    }

    /// Opens the panel, on the output niri has focused, or with `power` also
    /// expands the power menu of an open one.
    pub fn show(&mut self, power: bool) {
        if !self.visible() {
            self.power.close();
            self.message.set_visible(false);
            self.had_focus.set(false);
            self.applications.close();
            self.close_list();
            if let Some(height) = tallest(self.bar) {
                self.scroller.set_max_content_height(height);
            }
            self.scroller.vadjustment().set_value(0.0);
            self.volume.reset();
            self.brightness.reset();
            self.show_volume();
            self.show_brightness();
            self.window.present();
            // Nothing is highlighted until Tab is pressed.
            gtk::prelude::GtkWindowExt::set_focus(&self.window, None::<&gtk::Widget>);
            // But what is asked for can be typed at once.
            if self.question.is_visible() {
                self.question.child_focus(gtk::DirectionType::TabForward);
            }
        }
        if power {
            self.power.open();
        }
    }

    pub fn hide(&mut self) {
        // Before hiding, so that it does not count as losing the focus.
        self.had_focus.set(false);
        self.window.set_visible(false);
        self.power.close();
        self.applications.close();
        self.close_list();
        self.volume.reset();
        self.brightness.reset();
    }

    /// Shows `question` above the switches, or takes it away. The same one
    /// again, by its `key`, is left as it is, with what has been typed.
    pub fn ask(
        &self,
        key: u64,
        question: Option<&Question>,
        chosen: impl Fn(&'static str, Option<Secret>) + 'static,
    ) {
        let asked = question.map(|question| (key, question.clone()));
        if *self.asked.borrow() == asked {
            return;
        }
        let was_asked = self.asked.replace(asked).is_some();
        let focus = gtk::prelude::GtkWindowExt::focus(&self.window);
        let answering = focus
            .as_ref()
            .is_some_and(|focus| focus.is_ancestor(&self.question));
        if !was_asked {
            self.asked_from.set(focus.as_ref());
        }
        // Before the box that has it goes: GTK otherwise loses track, and Tab
        // does nothing from then on.
        if answering {
            gtk::prelude::GtkWindowExt::set_focus(&self.window, None::<&gtk::Widget>);
        }
        while let Some(child) = self.question.first_child() {
            self.question.remove(&child);
        }
        if let Some(question) = question {
            self.question.append(&prompt::card(question, chosen));
        }
        self.question.set_visible(question.is_some());
        // It may have come of a press further down. What is to be typed takes
        // the keyboard by itself.
        if question.is_some() {
            self.scroller.vadjustment().set_value(0.0);
        } else if answering
            && self.visible()
            && let Some(from) = self.asked_from.upgrade()
        {
            // Back to the row that was pressed, which also brings it in view.
            from.grab_focus();
        }
    }

    /// Says why a switch did nothing, until the panel is opened again.
    pub fn show_message(&self, message: &str) {
        self.message.set_label(message);
        // The whole of it, where it does not fit.
        self.message.set_tooltip_text(Some(message));
        self.message.set_visible(true);
        bring_into_view(&self.scroller, &self.message);
    }

    pub fn update(&mut self, update: &Update) {
        match update {
            Update::Audio(state) => {
                self.audio = state.clone();
                self.show_volume();
            }
            Update::Brightness(state) => {
                self.backlight = state.clone();
                self.show_brightness();
            }
            Update::Battery(state) => {
                let indicator = battery_indicator(state);
                if let Some(indicator) = &indicator {
                    self.battery_icon.set_icon_name(Some(&indicator.icon));
                    self.battery_text.set_label(&indicator.text);
                }
                self.battery.set_visible(indicator.is_some());
            }
            Update::Network(state) => {
                self.set_pill(WIFI, model::wifi(state));
                self.set_pill(WIRED, model::wired(state));
            }
            Update::Bluetooth(state) => self.set_pill(BLUETOOTH, model::bluetooth(state)),
            Update::PowerProfile(state) => {
                self.power_profile = state.clone();
                self.set_pill(POWER_MODE, model::power_mode(state));
                self.lists
                    .show(List::PowerModes, choices::power_modes(state));
            }
            Update::Notifications(indicator) => {
                self.set_pill(DND, Some(model::do_not_disturb(indicator.do_not_disturb)));
            }
            Update::Niri(_) | Update::Recording(_) => {}
        }
    }

    fn show_volume(&self) {
        let state = &self.audio;
        self.volume.row.set_visible(state.available);
        if !state.available {
            return;
        }
        let icon = volume_icon(state.volume, state.muted);
        self.mute.set_icon_name(icon);
        self.mute.set_active(state.muted);
        self.volume.set(
            0.0,
            f64::from(self.volume_max),
            (state.volume * 100.0).round(),
        );
    }

    fn show_brightness(&self) {
        let state = &self.backlight;
        self.brightness.row.set_visible(state.available);
        if state.available {
            self.brightness.set(
                f64::from(self.brightness_min),
                100.0,
                (state.level * 100.0).round(),
            );
        }
    }

    /// The list that is open, and seen: the compositor can take the window
    /// away, with its monitor.
    pub fn list(&self) -> Option<List> {
        self.lists.current().filter(|_| self.visible())
    }

    /// Opens `list` under its switch, or closes it if it is open.
    pub fn toggle_list(&self, list: List) {
        let was = self.lists.current();
        self.close_list();
        if was == Some(list) {
            return;
        }
        // First, as moving it would cut the sliding short.
        self.place_list(list);
        self.lists.open(list);
        self.pills[pill_of(list)].show_open(true);
        self.lists
            .show(List::PowerModes, choices::power_modes(&self.power_profile));
    }

    fn close_list(&self) {
        if let Some(list) = self.lists.current() {
            self.pills[pill_of(list)].show_open(false);
            self.lists.close();
        }
    }

    pub fn show_networks(&self, snapshot: &network::Snapshot) {
        self.lists.show(List::Networks, choices::networks(snapshot));
    }

    pub fn show_devices(&self, snapshot: &bluetooth::Snapshot) {
        self.lists.show(List::Devices, choices::devices(snapshot));
    }

    /// Puts the list in the row left free under its switch.
    fn place_list(&self, list: List) {
        let before = self.placed.get()[..pill_of(list)]
            .iter()
            .filter(|placed| **placed)
            .count();
        let row = i32::try_from(before / 2).unwrap_or(0) * 2 + 1;
        if self.list_row.replace(Some(row)) == Some(row) {
            return;
        }
        if self.lists.widget.parent().is_some() {
            self.grid.remove(&self.lists.widget);
        }
        self.grid.attach(&self.lists.widget, 0, row, 2, 1);
    }

    /// Shows or removes one switch.
    fn set_pill(&self, at: usize, pill: Option<Pill>) {
        if let Some(pill) = &pill {
            self.pills[at].show(pill);
        }
        self.shown.borrow_mut()[at] = pill.is_some();
        let shown = *self.shown.borrow();
        if self.placed.get() == shown {
            return;
        }
        // Two to a row, with no holes. Only when a switch comes or goes, so
        // that the keyboard focus otherwise stays put.
        for (pill, placed) in self.pills.iter().zip(self.placed.get()) {
            if placed {
                self.grid.remove(&pill.widget);
            }
        }
        let present = self.pills.iter().zip(shown).filter(|(_, shown)| *shown);
        for (index, (pill, _)) in (0_i32..).zip(present) {
            // Every other row is for the list.
            self.grid
                .attach(&pill.widget, index % 2, index / 2 * 2, 1, 1);
        }
        self.placed.set(shown);
        match self.lists.current() {
            // Its switch is gone.
            Some(list) if !shown[pill_of(list)] => self.close_list(),
            Some(list) => self.place_list(list),
            None => {}
        }
    }
}
