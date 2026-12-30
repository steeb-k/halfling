//! Displays. Changes are staged in the rows, then applied together by the
//! shell, which takes them back unless they are kept.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::os::unix::net::UnixStream;
use std::rc::{Rc, Weak};
use std::time::Duration;

use adw::prelude::*;
use gtk::glib;
use halfling_config::niri::Output;
use halfling_ipc::display::{ChangeEnd, Display, DisplayMode, OutputChange};
use halfling_ipc::{Request, Response};
use halfling_niri::{Entry, Niri};

use crate::bind::spin_row;
use crate::model::{self, Choice, ORIENTATIONS};
use crate::shell;
use crate::store::Store;

/// How often the countdown is asked after.
const POLL: Duration = Duration::from_millis(500);
/// How long niri may take to catch up with the files, during which the two
/// differing says nothing.
const SETTLE: Duration = Duration::from_secs(3);
/// The furthest a display can be placed from the origin.
const POSITIONS: f64 = 32767.0;
const QUESTION: &str = "Keep these display settings?";

/// The rows of one display.
struct Panel {
    display: Display,
    group: adw::PreferencesGroup,
    enabled: adw::SwitchRow,
    resolution: adw::ComboRow,
    refresh: adw::ComboRow,
    scale: adw::ComboRow,
    orientation: adw::ComboRow,
    vrr: Option<adw::SwitchRow>,
    /// Offered with more than one display.
    position: Option<(adw::SpinRow, adw::SpinRow)>,
    /// What the entries of the three lists stand for.
    sizes: Vec<(u16, u16)>,
    rates: RefCell<Vec<DisplayMode>>,
    scales: RefCell<Vec<f64>>,
    /// The mode the rows were last given.
    mode: Cell<Option<DisplayMode>>,
}

fn combo(title: &str, labels: &[String]) -> adw::ComboRow {
    let row = adw::ComboRow::new();
    row.set_title(title);
    set_labels(&row, labels);
    row
}

fn set_labels(row: &adw::ComboRow, labels: &[String]) {
    let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
    row.set_model(Some(&gtk::StringList::new(&labels)));
}

fn switch(title: &str) -> adw::SwitchRow {
    let row = adw::SwitchRow::new();
    row.set_title(title);
    row
}

fn spin(title: &str) -> adw::SpinRow {
    let row = spin_row(-POSITIONS, POSITIONS);
    row.set_title(title);
    row
}

impl Panel {
    fn new(display: &Display, with_position: bool) -> Self {
        let group = adw::PreferencesGroup::new();
        group.set_title(&glib::markup_escape_text(&display.name));
        let sizes = model::resolutions(&display.modes);
        let enabled = switch("Enabled");
        let size_labels: Vec<_> = sizes
            .iter()
            .map(|&size| model::resolution_label(size))
            .collect();
        let resolution = combo("Resolution", &size_labels);
        let refresh = combo("Refresh rate", &[]);
        let scale = combo("Scale", &[]);
        let names: Vec<_> = ORIENTATIONS
            .iter()
            .map(|(_, name)| (*name).to_owned())
            .collect();
        let orientation = combo("Orientation", &names);
        let vrr = display
            .vrr_supported
            .then(|| switch("Variable refresh rate"));
        let position = with_position.then(|| (spin("X Position"), spin("Y Position")));

        group.add(&enabled);
        group.add(&resolution);
        group.add(&refresh);
        group.add(&scale);
        group.add(&orientation);
        if let Some(vrr) = &vrr {
            group.add(vrr);
        }
        if let Some((x, y)) = &position {
            group.add(x);
            group.add(y);
        }
        Self {
            display: display.clone(),
            group,
            enabled,
            resolution,
            refresh,
            scale,
            orientation,
            vrr,
            position,
            sizes,
            rates: RefCell::default(),
            scales: RefCell::default(),
            mode: Cell::default(),
        }
    }

    /// Puts `choice` in the rows. The lists follow the size chosen.
    fn show(&self, choice: &Choice) {
        self.enabled.set_active(choice.enabled);
        self.mode.set(choice.mode);
        let size = choice.mode.map(|mode| (mode.width, mode.height));
        if let Some(at) = self.sizes.iter().position(|known| Some(*known) == size) {
            self.resolution.set_selected(at as u32);
        }
        let rates = size.map_or_else(Vec::new, |size| model::refreshes(&self.display.modes, size));
        if *self.rates.borrow() != rates {
            let labels: Vec<_> = rates
                .iter()
                .map(|&mode| model::refresh_label(mode))
                .collect();
            set_labels(&self.refresh, &labels);
            self.rates.replace(rates);
        }
        let rate = choice.mode.map(|mode| mode.refresh);
        if let Some(at) = self
            .rates
            .borrow()
            .iter()
            .position(|mode| Some(mode.refresh) == rate)
        {
            self.refresh.set_selected(at as u32);
        }
        let scales = model::scales(choice.mode, choice.scale);
        if *self.scales.borrow() != scales {
            let labels: Vec<_> = scales
                .iter()
                .map(|&scale| model::scale_label(scale))
                .collect();
            set_labels(&self.scale, &labels);
            self.scales.replace(scales);
        }
        if let Some(at) = self
            .scales
            .borrow()
            .iter()
            .position(|&scale| model::same_scale(scale, choice.scale))
        {
            self.scale.set_selected(at as u32);
        }
        if let Some(at) = ORIENTATIONS
            .iter()
            .position(|(value, _)| *value == choice.transform)
        {
            self.orientation.set_selected(at as u32);
        }
        if let Some(vrr) = &self.vrr {
            vrr.set_active(choice.vrr);
        }
        if let Some((x, y)) = &self.position {
            x.set_value(choice.position.0.into());
            y.set_value(choice.position.1.into());
        }
        for row in [
            &self.resolution,
            &self.refresh,
            &self.scale,
            &self.orientation,
        ] {
            row.set_sensitive(choice.enabled);
        }
        if let Some(vrr) = &self.vrr {
            vrr.set_sensitive(choice.enabled);
        }
        if let Some((x, y)) = &self.position {
            x.set_sensitive(choice.enabled);
            y.set_sensitive(choice.enabled);
        }
    }

    /// What the rows say now.
    fn choice(&self) -> Choice {
        let before = self.mode.get();
        let size = self.sizes.get(self.resolution.selected() as usize).copied();
        let mode = match (size, before) {
            (Some(size), Some(before)) if (before.width, before.height) != size => {
                model::mode_for(&self.display.modes, size, before.refresh)
            }
            _ => self
                .rates
                .borrow()
                .get(self.refresh.selected() as usize)
                .copied()
                .or(before),
        };
        let shown = model::shown(&self.display);
        Choice {
            enabled: self.enabled.is_active(),
            mode,
            scale: self
                .scales
                .borrow()
                .get(self.scale.selected() as usize)
                .copied()
                .unwrap_or(shown.scale),
            transform: ORIENTATIONS
                .get(self.orientation.selected() as usize)
                .map_or(shown.transform, |(value, _)| (*value).to_owned()),
            vrr: self.vrr.as_ref().map_or(shown.vrr, |vrr| vrr.is_active()),
            position: self.position.as_ref().map_or(shown.position, |(x, y)| {
                (x.value().round() as i32, y.value().round() as i32)
            }),
        }
    }
}

/// A change that is on screen and waiting to be kept.
struct Waiting {
    dialog: adw::AlertDialog,
    /// Closing this makes the shell revert.
    _lease: UnixStream,
    warning: Option<String>,
}

#[derive(Default)]
struct State {
    displays: Vec<Display>,
    user_blocks: Vec<String>,
    configured: BTreeMap<String, Output>,
    staged: BTreeMap<String, OutputChange>,
    /// Why niri could not be asked.
    unreachable: Option<String>,
    /// What became of the last Apply, if it needs saying.
    message: Option<String>,
    shell: bool,
    /// Between Apply and the answer, and while waiting to be kept.
    busy: bool,
    /// A change has just ended.
    settling: bool,
    /// Why the shell could not yet revert a change.
    revert_waiting: Option<String>,
    fetched: bool,
}

pub struct Displays {
    root: adw::ToolbarView,
    page: adw::PreferencesPage,
    status: gtk::Label,
    apply: gtk::Button,
    reset: gtk::Button,
    /// Shown while a revert waits, with the way to call it off.
    banner: adw::Banner,
    store: Rc<Store>,
    state: RefCell<State>,
    panels: RefCell<Vec<Rc<Panel>>>,
    /// Groups on the page that are not a display's.
    notice: RefCell<Option<adw::PreferencesGroup>>,
    waiting: RefCell<Option<Waiting>>,
    /// Rows are being filled in; that is not the user changing them.
    syncing: Cell<bool>,
    fetching: Cell<bool>,
    this: Weak<Displays>,
}

impl Displays {
    pub fn new(store: &Rc<Store>) -> Rc<Self> {
        let root = adw::ToolbarView::new();
        let page = adw::PreferencesPage::new();
        root.set_content(Some(&page));

        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        bar.add_css_class("toolbar");
        let status = gtk::Label::new(None);
        status.set_wrap(true);
        status.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        status.set_xalign(0.0);
        status.set_hexpand(true);
        let reset = gtk::Button::with_label("Discard");
        reset.set_tooltip_text(Some("Forget the changes that were not applied"));
        reset.set_valign(gtk::Align::Center);
        let apply = gtk::Button::with_label("Apply");
        apply.set_valign(gtk::Align::Center);
        apply.add_css_class("suggested-action");
        bar.append(&status);
        bar.append(&reset);
        bar.append(&apply);
        root.add_bottom_bar(&bar);
        let banner = adw::Banner::new("");
        banner.set_use_markup(false);
        banner.set_button_label(Some("Keep changes"));
        banner.set_visible(false);
        root.add_top_bar(&banner);

        let displays = Rc::new_cyclic(|this| Self {
            root,
            page,
            status,
            apply,
            reset,
            banner,
            store: store.clone(),
            state: RefCell::default(),
            panels: RefCell::default(),
            notice: RefCell::default(),
            waiting: RefCell::default(),
            syncing: Cell::default(),
            fetching: Cell::default(),
            this: this.clone(),
        });

        let this = displays.this.clone();
        displays.apply.connect_clicked(move |_| {
            if let Some(this) = this.upgrade() {
                this.send_changes();
            }
        });
        let this = displays.this.clone();
        displays.banner.connect_button_clicked(move |_| {
            let this = this.clone();
            shell::background(
                || shell::ask(&Request::DisplayKeep),
                move |answer| {
                    let Some(this) = this.upgrade() else { return };
                    this.state.borrow_mut().message = match answer {
                        Ok(Response::Error { message }) => Some(message),
                        Ok(_) => None,
                        Err(error) => Some(error),
                    };
                    this.show_status();
                    this.fetch();
                },
            );
        });
        let this = displays.this.clone();
        displays.reset.connect_clicked(move |_| {
            if let Some(this) = this.upgrade() {
                let mut state = this.state.borrow_mut();
                state.staged.clear();
                state.message = None;
                drop(state);
                this.fill();
            }
        });
        displays.fill();
        displays
    }

    pub fn widget(&self) -> &gtk::Widget {
        self.root.upcast_ref()
    }

    pub fn set_shell(&self, running: bool) {
        let changed = {
            let mut state = self.state.borrow_mut();
            std::mem::replace(&mut state.shell, running) != running
        };
        if changed {
            self.fill();
        }
    }

    /// Asks niri again, and redraws if anything is different.
    pub fn fetch(&self) {
        if self.fetching.replace(true) {
            return;
        }
        let paths = self.store.paths().clone();
        let this = self.this.clone();
        shell::background(
            move || {
                let displays = Niri::from_env().displays();
                // Read with niri's answer, so that the two are of one time.
                let configured = halfling_config::load(&paths).config.niri.outputs;
                let blocks = paths
                    .niri
                    .map(|dir| dir.join(halfling_niri::USER))
                    .as_deref()
                    .map(halfling_niri::user_output_names)
                    .unwrap_or_default();
                let waiting = match shell::ask(&Request::DisplayStatus) {
                    Ok(Response::DisplayStatus { revert_waiting, .. }) => revert_waiting,
                    _ => None,
                };
                (
                    displays.map_err(|error| error.to_string()),
                    configured,
                    blocks,
                    waiting,
                )
            },
            move |(displays, configured, blocks, waiting)| {
                if let Some(this) = this.upgrade() {
                    this.fetching.set(false);
                    this.show_waiting(waiting);
                    this.fetched(displays, configured, blocks);
                }
            },
        );
    }

    fn show_waiting(&self, waiting: Option<String>) {
        if self.state.borrow().revert_waiting == waiting {
            return;
        }
        if let Some(reason) = &waiting {
            self.banner.set_title(&format!(
                "A display change is waiting to be reverted: {reason}"
            ));
        }
        // Hidden altogether, so that a screen reader does not read it.
        self.banner.set_visible(waiting.is_some());
        self.banner.set_revealed(waiting.is_some());
        self.state.borrow_mut().revert_waiting = waiting;
        // The displays' notes depend on it.
        if self.state.borrow().fetched {
            self.fill();
        }
    }

    fn fetched(
        &self,
        displays: Result<Vec<Display>, String>,
        configured: BTreeMap<String, Output>,
        user_blocks: Vec<String>,
    ) {
        let rebuild = {
            let mut state = self.state.borrow_mut();
            let (displays, unreachable) = match displays {
                Ok(displays) => (displays, None),
                Err(error) => (Vec::new(), Some(error)),
            };
            let same = state.fetched
                && state.displays == displays
                && state.unreachable == unreachable
                && state.user_blocks == user_blocks
                && state.configured == configured;
            state.fetched = true;
            state.configured = configured;
            state.user_blocks = user_blocks;
            state.unreachable = unreachable;
            if !same {
                state.staged = model::rebase(&state.staged, &displays);
                state.displays = displays;
            }
            !same
        };
        if rebuild {
            self.fill();
        }
    }

    /// Brings the page up to the state: makes rows for displays that came or
    /// changed, and fills them in.
    fn fill(&self) {
        self.syncing.set(true);
        self.make_panels();
        self.make_notice();
        let state = self.state.borrow();
        for panel in self.panels.borrow().iter() {
            let name = &panel.display.name;
            panel.show(&model::staged(&panel.display, state.staged.get(name)));
            panel.enabled.set_visible(model::can_switch(
                &panel.display,
                &state.displays,
                &state.staged,
            ));
            let mut description = format!("{} {}", panel.display.make, panel.display.model);
            // While a change is being tried, niri and the files differ.
            if !state.busy
                && !state.settling
                && let Some(note) = model::override_note(
                    &panel.display,
                    &state.configured,
                    &state.user_blocks,
                    state.revert_waiting.is_some(),
                )
            {
                description = format!("{description}\n⚠ {note}");
            }
            panel
                .group
                .set_description(Some(&glib::markup_escape_text(&description)));
            panel.group.set_sensitive(!state.busy);
        }
        drop(state);
        self.syncing.set(false);
        self.show_status();
    }

    /// Rows are made anew only when the display they are for is different, so
    /// that the keyboard focus otherwise stays put.
    fn make_panels(&self) {
        let displays = self.state.borrow().displays.clone();
        let with_position = displays.len() > 1;
        let current = self.panels.borrow().clone();
        let still_fits = current.len() == displays.len()
            && current.iter().zip(&displays).all(|(panel, display)| {
                panel.display == *display && panel.position.is_some() == with_position
            });
        if still_fits {
            return;
        }
        for panel in &current {
            self.page.remove(&panel.group);
        }
        let panels: Vec<_> = displays
            .iter()
            .map(|display| {
                let panel = Rc::new(Panel::new(display, with_position));
                panel.show(&model::shown(display));
                self.connect(&panel);
                self.page.add(&panel.group);
                panel
            })
            .collect();
        self.panels.replace(panels);
    }

    fn make_notice(&self) {
        if let Some(notice) = self.notice.take() {
            self.page.remove(&notice);
        }
        let state = self.state.borrow();
        let text = match &state.unreachable {
            Some(error) => format!("Cannot ask niri about the displays: {error}"),
            None if !state.fetched => "Asking niri…".into(),
            None if state.displays.is_empty() => "niri reports no displays.".into(),
            None => return,
        };
        let notice = adw::PreferencesGroup::new();
        notice.set_description(Some(&glib::markup_escape_text(&text)));
        self.page.add(&notice);
        self.notice.replace(Some(notice));
    }

    fn connect(&self, panel: &Panel) {
        let this = self.this.clone();
        let name = panel.display.name.clone();
        let edited: Rc<dyn Fn()> = Rc::new(move || {
            if let Some(this) = this.upgrade() {
                this.edited(&name);
            }
        });
        for row in [&panel.enabled].into_iter().chain(&panel.vrr) {
            let edited = edited.clone();
            row.connect_active_notify(move |_| edited());
        }
        for row in [
            &panel.resolution,
            &panel.refresh,
            &panel.scale,
            &panel.orientation,
        ] {
            let edited = edited.clone();
            row.connect_selected_notify(move |_| edited());
        }
        if let Some((x, y)) = &panel.position {
            for row in [x, y] {
                let edited = edited.clone();
                row.connect_value_notify(move |_| edited());
            }
        }
    }

    /// The user changed a row: stage what differs from the display as it is.
    fn edited(&self, name: &str) {
        if self.syncing.get() {
            return;
        }
        let Some(panel) = self
            .panels
            .borrow()
            .iter()
            .find(|panel| panel.display.name == name)
            .cloned()
        else {
            return;
        };
        let change = model::change(&panel.display, &panel.choice());
        {
            let mut state = self.state.borrow_mut();
            state.message = None;
            if change.is_empty() {
                state.staged.remove(name);
            } else {
                state.staged.insert(name.to_owned(), change);
            }
        }
        // Filling in the lists from inside one of their signals is not safe.
        let this = self.this.clone();
        glib::idle_add_local_once(move || {
            if let Some(this) = this.upgrade() {
                this.fill();
            }
        });
    }

    /// Why Apply cannot be used at all.
    fn unavailable(&self) -> Option<&'static str> {
        if !self.state.borrow().shell {
            return Some("Apply is unavailable: the halfling shell is not running.");
        }
        if !self.store.loaded().config.niri.manage {
            return Some("Apply is unavailable: niri.manage is false.");
        }
        let foreign = self
            .store
            .paths()
            .niri
            .as_deref()
            .is_some_and(|dir| halfling_niri::entry_owner(dir) == Entry::Foreign);
        foreign.then_some("Apply is unavailable: niri's config.kdl is not halfling's.")
    }

    fn show_status(&self) {
        let unavailable = self.unavailable();
        let state = self.state.borrow();
        let text = state
            .message
            .clone()
            .or_else(|| unavailable.map(str::to_owned))
            .unwrap_or_default();
        self.status.set_label(&text);
        if state.message.is_some() {
            self.status.add_css_class("error");
        } else {
            self.status.remove_css_class("error");
        }
        self.apply
            .set_sensitive(unavailable.is_none() && !state.busy && !state.staged.is_empty());
        self.reset
            .set_sensitive(!state.busy && !state.staged.is_empty());
    }

    /// Takes the page's settings out of the file, after asking. As with every
    /// change here the shell takes it back unless it is kept: niri's own choice
    /// may be a mode that shows nothing.
    pub fn ask_reset(&self) {
        if let Some(why) = self.unavailable() {
            self.state.borrow_mut().message = Some(why.replace("Apply", "Reset"));
            return self.show_status();
        }
        if self.state.borrow().busy {
            return;
        }
        let dialog = adw::AlertDialog::new(
            Some("Reset Displays?"),
            Some(
                "What you have set for your displays is removed. You then have 15 seconds to \
                 keep the result.",
            ),
        );
        dialog.add_responses(&[("cancel", "Cancel"), ("reset", "Reset")]);
        dialog.set_response_appearance("reset", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        super::focus_first(&dialog, "Cancel");
        let this = self.this.clone();
        dialog.connect_response(Some("reset"), move |_, _| {
            let Some(this) = this.upgrade() else { return };
            {
                let mut state = this.state.borrow_mut();
                state.staged.clear();
                state.busy = true;
                state.message = None;
            }
            this.fill();
            this.request(Request::DisplayReset);
        });
        dialog.present(Some(&self.root));
    }

    fn send_changes(&self) {
        let changes = {
            let mut state = self.state.borrow_mut();
            if state.busy || state.staged.is_empty() {
                return;
            }
            state.busy = true;
            state.message = None;
            state.staged.values().cloned().collect()
        };
        self.fill();
        self.request(Request::DisplayApply { changes });
    }

    fn request(&self, request: Request) {
        let this = self.this.clone();
        shell::background(
            move || shell::hold(&request),
            move |answer| {
                if let Some(this) = this.upgrade() {
                    this.answered(answer);
                }
            },
        );
    }

    fn answered(&self, answer: Result<(Response, UnixStream), String>) {
        match answer {
            Ok((
                Response::DisplayPending {
                    seconds_left,
                    warning,
                },
                lease,
            )) => {
                self.state.borrow_mut().staged.clear();
                self.ask_to_keep(seconds_left, warning, lease);
                self.fetch();
            }
            Ok((Response::Ok, _)) => {
                self.state.borrow_mut().staged.clear();
                self.finish(None);
            }
            Ok((Response::Error { message } | Response::Unavailable { message }, _)) => {
                self.finish(Some(message));
            }
            Ok((response, _)) => self.finish(Some(format!("Unexpected answer: {response:?}"))),
            Err(error) => self.finish(Some(error)),
        }
    }

    fn ask_to_keep(&self, seconds: u32, warning: Option<String>, lease: UnixStream) {
        let dialog = adw::AlertDialog::new(Some(QUESTION), None);
        dialog.set_body(&countdown_text(seconds, warning.as_deref()));
        dialog.add_responses(&[("revert", "Revert"), ("keep", "Keep")]);
        dialog.set_response_appearance("keep", adw::ResponseAppearance::Suggested);
        // Enter pressed blind, on a screen that went wrong, must not keep it.
        dialog.set_default_response(Some("revert"));
        dialog.set_close_response("revert");
        super::focus_first(&dialog, "Revert");
        let this = self.this.clone();
        dialog.connect_response(None, move |_, response| {
            // Closing the dialog from here is a response too, but nobody's
            // answer: the change it asked about is already over.
            if this
                .upgrade()
                .is_none_or(|this| this.waiting.borrow().is_none())
            {
                return;
            }
            let request = if response == "keep" {
                Request::DisplayKeep
            } else {
                Request::DisplayRevert
            };
            let this = this.clone();
            shell::background(
                move || shell::ask(&request),
                move |answer| {
                    let Some(this) = this.upgrade() else { return };
                    let message = match answer {
                        Ok(Response::Error { message }) => Some(message),
                        Ok(_) => None,
                        Err(error) => Some(error),
                    };
                    this.finish(message);
                },
            );
        });
        dialog.present(Some(&self.root));
        self.waiting.replace(Some(Waiting {
            dialog,
            _lease: lease,
            warning,
        }));

        let this = self.this.clone();
        glib::timeout_add_local(POLL, move || {
            let Some(this) = this.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if this.waiting.borrow().is_none() {
                return glib::ControlFlow::Break;
            }
            this.poll();
            glib::ControlFlow::Continue
        });
    }

    fn poll(&self) {
        let this = self.this.clone();
        shell::background(
            || shell::ask(&Request::DisplayStatus),
            move |answer| {
                let Some(this) = this.upgrade() else { return };
                // Answered meanwhile.
                if this.waiting.borrow().is_none() {
                    return;
                }
                match answer {
                    Ok(Response::DisplayStatus {
                        pending: Some(seconds),
                        ..
                    }) => {
                        if let Some(waiting) = &*this.waiting.borrow() {
                            waiting
                                .dialog
                                .set_body(&countdown_text(seconds, waiting.warning.as_deref()));
                        }
                    }
                    Ok(Response::DisplayStatus { last, .. }) => this.finish(ended(last)),
                    _ => this.finish(Some(
                        "Lost contact with the shell. It reverts a change that was not kept."
                            .into(),
                    )),
                }
            },
        );
    }

    /// The change is over, one way or another.
    fn finish(&self, message: Option<String>) {
        if let Some(waiting) = self.waiting.take() {
            waiting.dialog.force_close();
        }
        {
            let mut state = self.state.borrow_mut();
            state.busy = false;
            state.message = message;
            state.settling = true;
        }
        self.fill();
        self.fetch();
        let this = self.this.clone();
        glib::timeout_add_local_once(SETTLE, move || {
            if let Some(this) = this.upgrade() {
                this.state.borrow_mut().settling = false;
                this.fill();
            }
        });
    }
}

fn countdown_text(seconds: u32, warning: Option<&str>) -> String {
    let unit = if seconds == 1 { "second" } else { "seconds" };
    let text = format!("Reverting in {seconds} {unit}.");
    match warning {
        Some(warning) => format!("{text}\n\n{warning}"),
        None => text,
    }
}

/// What to say about a change that ended without this window's doing.
fn ended(last: Option<ChangeEnd>) -> Option<String> {
    match last? {
        ChangeEnd::Kept => None,
        ChangeEnd::Reverted => Some("The change was reverted.".into()),
        ChangeEnd::TimedOut => Some("The change was not kept in time and was reverted.".into()),
        ChangeEnd::Disconnected => Some("The change was reverted.".into()),
        ChangeEnd::RevertFailed(reason) => Some(format!("Waiting to revert: {reason}")),
    }
}
