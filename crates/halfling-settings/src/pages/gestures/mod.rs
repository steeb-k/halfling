//! Gestures: what three and four fingers do, the per-app sideways swipes of a
//! patched niri, and niri's touchpad settings.

mod editor;
mod test_area;
mod touchpad;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use halfling_config::edit::{self, Edit, Scalar, change_gesture_apps};
use halfling_config::gestures::{
    DISTANCE_RANGE, GestureApp, GestureLayout, Gestures, bound_chord, unique_name,
};
use halfling_config::rules::{TextKind, TextMatch, shorten};
use halfling_config::{Config, Paths};
use halfling_ipc::rules::RulesAction;
use halfling_ipc::{Request, Response};
use halfling_niri::gestures::{check_with_niri, rejected};
use halfling_niri::{Niri, Outcome, apply, validate_with_niri};

use self::editor::{Editor, Refuse};
use self::test_area::TestArea;
use crate::bind::spin_row;
use crate::settle::Settle;
use crate::shell;
use crate::store::Store;

/// What the page was last drawn from: the patches, the lock group and whether
/// it works with gestures off.
type Shown = (Option<bool>, bool, bool, Gestures);

/// The two ways round.
const LAYOUTS: [GestureLayout; 2] = [GestureLayout::ThreeWindow, GestureLayout::FourWindow];

/// What the fingers of each count do.
fn layout_text(layout: GestureLayout) -> String {
    format!(
        "{} fingers: columns and workspaces\n\
         {} fingers: overview (up,\u{a0}down), app (left,\u{a0}right)",
        layout.window_fingers(),
        layout.app_fingers()
    )
}

/// The fixed swipes, as title and subtitle.
fn fixed(layout: Option<GestureLayout>) -> Vec<(String, &'static str)> {
    let (window, app) = match layout {
        Some(layout) => (layout.window_fingers(), Some(layout.app_fingers())),
        None => (3, None),
    };
    let mut rows = vec![
        (
            format!("{window} fingers, left or right"),
            "Move through the columns",
        ),
        (format!("{window} fingers, up or down"), "Change workspace"),
    ];
    match app {
        Some(app) => {
            rows.push((
                format!("{app} fingers, up or down"),
                "Open or close the overview",
            ));
            rows.push((
                format!("{app} fingers, left or right"),
                "The focused app, as below",
            ));
        }
        None => rows.push(("4 fingers, up or down".into(), "Open or close the overview")),
    }
    rows
}

/// Why a chord is refused, from the config as it is now.
fn refuser(config: Config) -> Refuse {
    Rc::new(move |chord| bound_chord(&config.niri, chord))
}

/// Writes the list and brings niri's files up to it. `Ok` may carry something
/// to tell. Blocks.
fn save(paths: &Paths, old: &[GestureApp], new: &[GestureApp]) -> Result<Option<String>, String> {
    change_gesture_apps(paths, old, new).map_err(|error| error.to_string())?;
    let loaded = halfling_config::load(paths);
    let report = apply(
        &loaded,
        paths,
        "halfling-settings",
        halfling_niri::Request::default(),
    );
    Ok(match report.outcome {
        Outcome::Installed { .. } | Outcome::Disabled => None,
        Outcome::UserError { .. } => Some("user.kdl has an error and is left out".into()),
        Outcome::Unmanaged => Some("Saved. niri's config is not halfling's".into()),
        Outcome::RulesRejected { rejected, .. } => rejected
            .first()
            .map(|rule| format!("niri refuses \"{}\": {}", rule.name, rule.error)),
        Outcome::Failed { error, .. } => Some(format!("niri's files were not written: {error}")),
        Outcome::Kept { errors } => Some(format!("niri's files were not written: {errors}")),
    })
}

/// The entry a new one for this app starts as.
fn for_app(app_id: &str, apps: &[GestureApp]) -> GestureApp {
    GestureApp {
        name: unique_name(apps, &shorten(app_id, 60)),
        app_id: Some(TextMatch::new(TextKind::Is, app_id)),
        ..GestureApp::default()
    }
}

/// A row that only says something.
fn row(title: &str, subtitle: &str) -> adw::ActionRow {
    let row = adw::ActionRow::new();
    row.set_use_markup(false);
    row.set_title(title);
    row.set_subtitle(subtitle);
    row.set_title_lines(2);
    row.set_subtitle_lines(3);
    row
}

fn boxed() -> gtk::ListBox {
    let list = gtk::ListBox::new();
    list.add_css_class("boxed-list");
    list.set_selection_mode(gtk::SelectionMode::None);
    list
}

/// The keys with a control on this page.
pub fn keys() -> Vec<Vec<&'static str>> {
    let own = [
        "enabled",
        "layout",
        "distance",
        "swap_directions",
        "indicator",
        "lock_volume",
        "lock_repeat_distance",
        "apps",
    ];
    let mut keys: Vec<Vec<&'static str>> = own.map(|key| vec!["gestures", key]).into();
    keys.extend(touchpad::keys().map(|key| vec!["niri", "input", "touchpad", key]));
    keys
}

pub struct Page {
    pub widget: adw::ToastOverlay,
    store: Rc<Store>,
    written: Rc<dyn Fn()>,
    /// Whether niri has the patches; `None` until it has been asked, and when
    /// it cannot be.
    patched: Cell<Option<bool>>,
    /// Whether it can also ignore swipes on a locked session.
    locks: Cell<bool>,
    /// And keeps the lock screen's while gesture settings are off.
    lock_only: Cell<bool>,
    unpatched: adw::PreferencesGroup,
    layout: adw::PreferencesGroup,
    layouts: [gtk::ToggleButton; 2],
    fixed: gtk::ListBox,
    options: adw::PreferencesGroup,
    enabled: adw::SwitchRow,
    swap: adw::SwitchRow,
    distance: adw::SpinRow,
    indicator: adw::SwitchRow,
    lock: adw::PreferencesGroup,
    lock_volume: adw::SwitchRow,
    lock_distance: adw::SpinRow,
    apps: adw::PreferencesGroup,
    buttons: gtk::Box,
    own: gtk::ListBox,
    test: Rc<TestArea>,
    touchpad: Rc<touchpad::Group>,
    /// What the lists were made from.
    shown: RefCell<Option<Shown>>,
    syncing: Cell<bool>,
    /// The swipe length, until it has stopped changing.
    waiting: Settle,
    /// The same for the lock screen's.
    lock_waiting: Settle,
    /// A change is being written; the list waits for it.
    busy: Cell<bool>,
}

impl Page {
    pub fn new(store: &Rc<Store>, written: Rc<dyn Fn()>) -> Rc<Self> {
        let body = gtk::Box::new(gtk::Orientation::Vertical, 18);
        body.set_margin_top(12);
        body.set_margin_bottom(18);
        body.set_margin_start(12);
        body.set_margin_end(12);
        let group = |title: &str, description: &str| {
            let group = adw::PreferencesGroup::new();
            group.set_title(title);
            group.set_description((!description.is_empty()).then_some(description));
            body.append(&group);
            group
        };

        let unpatched = group(
            "niri's own gestures",
            "Choosing what fingers do, and swipes for apps, need halfling's patched niri \
             (programs.halfling.niri.patched). The touchpad settings below work without it.",
        );

        let layout = group("Layout", "");
        let choices = gtk::Box::new(gtk::Orientation::Vertical, 8);
        let layouts = LAYOUTS.map(|layout| {
            let label = gtk::Label::new(Some(&layout_text(layout)));
            label.set_wrap(true);
            label.set_justify(gtk::Justification::Center);
            label.set_margin_top(8);
            label.set_margin_bottom(8);
            let button = gtk::ToggleButton::new();
            button.set_child(Some(&label));
            button.update_property(&[gtk::accessible::Property::Label(&layout_text(layout))]);
            choices.append(&button);
            button
        });
        layouts[1].set_group(Some(&layouts[0]));
        layout.add(&choices);

        let fixed_group = group("Swipes", "");
        let fixed = boxed();
        fixed_group.add(&fixed);

        let options = group("", "");
        let enabled = adw::SwitchRow::new();
        enabled.set_title("Gesture settings");
        enabled.set_subtitle("Off, niri's own gestures");
        let swap = adw::SwitchRow::new();
        swap.set_title("Swap left and right");
        swap.set_subtitle("For the app swipes only");
        let distance = spin_row(
            (*DISTANCE_RANGE.start()).into(),
            (*DISTANCE_RANGE.end()).into(),
        );
        distance.adjustment().set_step_increment(10.0);
        distance.set_title("Swipe length");
        distance.set_subtitle("Travel before an app swipe triggers");
        options.add(&enabled);
        options.add(&swap);
        options.add(&distance);
        let indicator = adw::SwitchRow::new();
        indicator.set_title("Show marks during app swipes");
        indicator.set_subtitle("At the bottom of the screen, for the apps below that send keys");
        options.add(&indicator);

        let lock = group(
            "Lock screen",
            "Every other swipe does nothing while the screen is locked.",
        );
        let lock_volume = adw::SwitchRow::new();
        lock_volume.set_title("Swipe for volume");
        lock_volume.set_subtitle("Three fingers up or down, in either layout");
        let lock_distance = spin_row(
            (*DISTANCE_RANGE.start()).into(),
            (*DISTANCE_RANGE.end()).into(),
        );
        lock_distance.adjustment().set_step_increment(10.0);
        lock_distance.set_title("Repeat every");
        lock_distance.set_subtitle("Travel for each further step");
        lock.add(&lock_volume);
        lock.add(&lock_distance);

        let apps = group(
            "Apps",
            "The first entry that matches the focused window decides.",
        );
        let buttons = gtk::Box::new(gtk::Orientation::Vertical, 8);
        buttons.set_margin_bottom(12);
        let choose = gtk::Button::with_label("Choose a window…");
        choose.add_css_class("suggested-action");
        choose.add_css_class("pill");
        let list = gtk::Button::with_label("From a list…");
        list.add_css_class("pill");
        let typed = gtk::Button::with_label("By app ID");
        typed.add_css_class("pill");
        let others = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        others.set_homogeneous(true);
        for button in [&list, &typed] {
            button.set_hexpand(true);
            others.append(button);
        }
        buttons.append(&choose);
        buttons.append(&others);
        apps.add(&buttons);
        let own = boxed();
        apps.add(&own);

        let test = TestArea::new();
        body.append(&test.widget);
        let touchpad = touchpad::Group::new(store, written.clone());
        body.append(&touchpad.widget);

        let clamp = adw::Clamp::new();
        clamp.set_child(Some(&body));
        let scrolled = gtk::ScrolledWindow::new();
        scrolled.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scrolled.set_child(Some(&clamp));
        let widget = adw::ToastOverlay::new();
        widget.set_child(Some(&scrolled));

        let page = Rc::new(Self {
            widget,
            store: store.clone(),
            written,
            patched: Cell::default(),
            locks: Cell::default(),
            lock_only: Cell::default(),
            unpatched,
            layout,
            layouts,
            fixed,
            options,
            enabled,
            swap,
            distance,
            indicator,
            lock,
            lock_volume,
            lock_distance,
            apps,
            buttons,
            own,
            test,
            touchpad,
            shown: RefCell::default(),
            syncing: Cell::default(),
            waiting: Settle::default(),
            lock_waiting: Settle::default(),
            busy: Cell::default(),
        });
        page.fill();
        page.connect(&choose, &list, &typed);
        page
    }

    fn connect(self: &Rc<Self>, choose: &gtk::Button, list: &gtk::Button, typed: &gtk::Button) {
        for (button, layout) in self.layouts.iter().zip(LAYOUTS) {
            let weak = Rc::downgrade(self);
            button.connect_toggled(move |button| {
                if let Some(page) = weak.upgrade()
                    && button.is_active()
                {
                    page.set("layout", Scalar::Text(layout.key().into()));
                }
            });
        }
        for (row, key) in [
            (&self.enabled, "enabled"),
            (&self.swap, "swap_directions"),
            (&self.indicator, "indicator"),
            (&self.lock_volume, "lock_volume"),
        ] {
            let weak = Rc::downgrade(self);
            row.connect_active_notify(move |row| {
                if let Some(page) = weak.upgrade() {
                    page.set(key, Scalar::Bool(row.is_active()));
                }
            });
        }
        let weak = Rc::downgrade(self);
        self.distance.connect_value_notify(move |row| {
            let Some(page) = weak.upgrade() else { return };
            if page.syncing.get() {
                return;
            }
            let value = row.value().round() as i64;
            let weak = weak.clone();
            page.waiting.put(move || {
                if let Some(page) = weak.upgrade() {
                    page.set("distance", Scalar::Int(value));
                }
            });
        });
        let weak = Rc::downgrade(self);
        self.lock_distance.connect_value_notify(move |row| {
            let Some(page) = weak.upgrade() else { return };
            if page.syncing.get() {
                return;
            }
            let value = row.value().round() as i64;
            let weak = weak.clone();
            page.lock_waiting.put(move || {
                if let Some(page) = weak.upgrade() {
                    page.set("lock_repeat_distance", Scalar::Int(value));
                }
            });
        });
        let weak = Rc::downgrade(self);
        typed.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.edit("New entry", GestureApp::default(), None);
            }
        });
        for (button, list) in [(choose, false), (list, true)] {
            let weak = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(page) = weak.upgrade() {
                    page.choose(list);
                }
            });
        }
    }

    fn gestures(&self) -> Gestures {
        self.store.loaded().config.gestures.clone()
    }

    fn toast(&self, message: &str) {
        let toast = adw::Toast::new(&glib::markup_escape_text(message));
        toast.set_timeout(8);
        self.widget.add_toast(toast);
    }

    /// Writes one general setting; the shell follows the file.
    fn set(self: &Rc<Self>, key: &str, value: Scalar) {
        if self.syncing.get() {
            return;
        }
        match edit::apply(self.store.paths(), &[Edit::set(["gestures", key], value)]) {
            Ok(_) => {
                self.store.refresh();
                (self.written)();
            }
            Err(error) => self.toast(&error.to_string()),
        }
        self.fill();
    }

    /// Asks niri what it offers, and follows the files.
    pub fn refresh(self: &Rc<Self>) {
        self.fill();
        let weak = Rc::downgrade(self);
        shell::background(
            || {
                Niri::from_env()
                    .features()
                    .map(|f| (f.swipes, f.swipe_progress, f.swipe_lock, f.swipe_lock_only))
                    .ok()
            },
            move |features| {
                let Some(page) = weak.upgrade() else { return };
                page.patched.set(features.map(|f| f.0));
                page.locks.set(features.is_some_and(|f| f.2));
                page.lock_only.set(features.is_some_and(|f| f.3));
                if features.is_some_and(|f| f.1) {
                    page.test.watch();
                }
                page.fill();
            },
        );
    }

    /// Makes the page anew, if what it shows has changed.
    pub fn fill(self: &Rc<Self>) {
        self.touchpad.refresh();
        if self.busy.get() {
            return;
        }
        let patched = self.patched.get();
        let gestures = self.gestures();
        let locks = self.locks.get();
        let now = (patched, locks, self.lock_only.get(), gestures.clone());
        if self.shown.borrow().as_ref() == Some(&now) {
            return;
        }
        self.shown.replace(Some(now));

        // Only a niri known to be without the patches hides them.
        let patched = patched != Some(false);
        self.unpatched.set_visible(!patched);
        for group in [&self.layout, &self.options, &self.apps, &self.test.widget] {
            group.set_visible(patched);
        }

        self.lock.set_visible(locks);
        // Without `locked-only`, the section that holds the lock screen's
        // swipes back goes with the gesture settings.
        self.lock
            .set_sensitive(gestures.enabled || self.lock_only.get());
        self.lock_distance.set_sensitive(gestures.lock_volume);

        self.syncing.set(true);
        let at = usize::from(gestures.layout == GestureLayout::FourWindow);
        self.layouts[at].set_active(true);
        self.enabled.set_active(gestures.enabled);
        self.swap.set_active(gestures.swap_directions);
        self.distance.set_value(gestures.distance.into());
        self.indicator.set_active(gestures.indicator);
        self.lock_volume.set_active(gestures.lock_volume);
        self.lock_distance
            .set_value(gestures.lock_repeat_distance.into());
        self.syncing.set(false);
        self.layout.set_sensitive(gestures.enabled);
        self.test.set_fingers(gestures.layout.app_fingers());

        self.fixed.remove_all();
        let layout = (patched && gestures.enabled).then_some(gestures.layout);
        for (title, subtitle) in fixed(layout) {
            self.fixed.append(&row(&title, subtitle));
        }

        self.own.remove_all();
        if gestures.apps.is_empty() {
            self.own
                .append(&row("No entries", "Every app gets the swipe itself."));
        }
        for (at, app) in gestures.apps.iter().enumerate() {
            let line = self.app_row(at, &gestures.apps, app);
            self.own.append(&line);
        }
        self.mark_rejected(gestures);
    }

    /// Says on their rows which entries niri refuses.
    fn mark_rejected(self: &Rc<Self>, gestures: Gestures) {
        if gestures.apps.is_empty() {
            return;
        }
        let weak = Rc::downgrade(self);
        let asked = gestures.clone();
        shell::background(
            move || rejected(&asked, &validate_with_niri),
            move |refused| {
                let Some(page) = weak.upgrade() else { return };
                if page.gestures() != gestures {
                    return;
                }
                for (at, error) in refused {
                    if let Some(line) = page
                        .own
                        .row_at_index(at as i32)
                        .and_downcast::<adw::ActionRow>()
                    {
                        line.set_subtitle(&format!("Left out: {error}"));
                        line.add_css_class("error");
                    }
                }
            },
        );
    }

    fn app_row(
        self: &Rc<Self>,
        at: usize,
        apps: &[GestureApp],
        app: &GestureApp,
    ) -> adw::ActionRow {
        let title = app.title();
        // The row shows a line break as a space.
        let what = app.describe().replace('\n', "; ");
        let line = row(&title, &shorten(&what, 200));
        line.set_activatable(true);
        let weak = Rc::downgrade(self);
        let old = app.clone();
        line.connect_activated(move |_| {
            if let Some(page) = weak.upgrade() {
                page.edit("Edit entry", old.clone(), Some(at));
            }
        });

        let switch = gtk::Switch::new();
        switch.set_valign(gtk::Align::Center);
        switch.set_active(app.enabled);
        switch.update_property(&[gtk::accessible::Property::Label(&format!("Enable {title}"))]);
        let weak = Rc::downgrade(self);
        let list = apps.to_vec();
        switch.connect_active_notify(move |switch| {
            let Some(page) = weak.upgrade() else { return };
            let mut new = list.clone();
            new[at].enabled = switch.is_active();
            page.write(list.clone(), new, None);
        });
        line.add_suffix(&switch);

        let menu = gtk::MenuButton::new();
        menu.set_icon_name("view-more-symbolic");
        menu.set_valign(gtk::Align::Center);
        menu.add_css_class("flat");
        menu.update_property(&[gtk::accessible::Property::Label(&format!(
            "More for {title}"
        ))]);
        let popover = gtk::Popover::new();
        let choices = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let choice = |label: &str, new: Option<Vec<GestureApp>>, undo: bool| {
            let button = gtk::Button::with_label(label);
            button.add_css_class("flat");
            button.set_sensitive(new.is_some());
            button.set_height_request(36);
            choices.append(&button);
            let Some(new) = new else { return };
            let weak = Rc::downgrade(self);
            let popover = popover.downgrade();
            let old = apps.to_vec();
            button.connect_clicked(move |_| {
                if let Some(popover) = popover.upgrade() {
                    popover.popdown();
                }
                if let Some(page) = weak.upgrade() {
                    let back = undo.then(|| old.clone());
                    page.write(old.clone(), new.clone(), back);
                }
            });
        };
        let moved = |to: Option<usize>| {
            to.filter(|&to| to < apps.len()).map(|to| {
                let mut new = apps.to_vec();
                new.swap(at, to);
                new
            })
        };
        choice("Move up", moved(at.checked_sub(1)), false);
        choice("Move down", moved(Some(at + 1)), false);
        let mut without = apps.to_vec();
        without.remove(at);
        choice("Delete", Some(without), true);
        popover.set_child(Some(&choices));
        menu.set_popover(Some(&popover));
        line.add_suffix(&menu);
        line
    }

    /// Makes one change from the list; `undo` is offered to be put back.
    fn write(
        self: &Rc<Self>,
        old: Vec<GestureApp>,
        new: Vec<GestureApp>,
        undo: Option<Vec<GestureApp>>,
    ) {
        if self.busy.replace(true) {
            return;
        }
        self.buttons.set_sensitive(false);
        self.own.set_sensitive(false);
        let paths = self.store.paths().clone();
        let weak = Rc::downgrade(self);
        let written = new.clone();
        shell::background(
            move || save(&paths, &old, &new),
            move |saved| {
                let Some(page) = weak.upgrade() else { return };
                page.done();
                match saved {
                    Ok(note) => {
                        if let Some(note) = note {
                            page.toast(&note);
                        }
                        if let Some(back) = undo {
                            page.offer_undo(written, back);
                        }
                    }
                    Err(error) => page.toast(&error),
                }
            },
        );
    }

    fn done(self: &Rc<Self>) {
        self.busy.set(false);
        self.buttons.set_sensitive(true);
        self.own.set_sensitive(true);
        self.store.refresh();
        // A switch that was refused goes back.
        self.shown.replace(None);
        self.fill();
        (self.written)();
    }

    fn offer_undo(self: &Rc<Self>, now: Vec<GestureApp>, back: Vec<GestureApp>) {
        let toast = adw::Toast::new("Entry deleted");
        toast.set_button_label(Some("Undo"));
        toast.set_timeout(15);
        let weak = Rc::downgrade(self);
        toast.connect_button_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.write(now.clone(), back.clone(), None);
            }
        });
        self.widget.add_toast(toast);
    }

    /// Opens the editor; `at` is the entry that is being edited, and a new one
    /// goes to the top, so that it wins.
    fn edit(self: &Rc<Self>, heading: &str, app: GestureApp, at: Option<usize>) {
        let config = self.store.loaded().config.clone();
        let old = config.gestures.apps.clone();
        let general = config.gestures.distance;
        let weak = Rc::downgrade(self);
        let editor = Editor::new(
            heading,
            app,
            general,
            refuser(config),
            move |editor, mut app| {
                let Some(page) = weak.upgrade() else { return };
                let mut new = old.clone();
                let others: Vec<_> = old
                    .iter()
                    .enumerate()
                    .filter(|(other, _)| Some(*other) != at)
                    .map(|(_, app)| app.clone())
                    .collect();
                if app.name.is_empty() {
                    let base = app.app_id.as_ref().map_or("Every app", |id| &id.text);
                    app.name = unique_name(&others, &shorten(base, 60));
                } else if others.iter().any(|other| other.name == app.name) {
                    return editor.refuse("Another entry already has this name");
                }
                match at.and_then(|at| new.get_mut(at)) {
                    Some(entry) => *entry = app.clone(),
                    None => new.insert(0, app.clone()),
                }
                let paths = page.store.paths().clone();
                let (editor, old) = (editor.clone(), old.clone());
                let weak = Rc::downgrade(&page);
                shell::background(
                    move || {
                        check_with_niri(&app)?;
                        save(&paths, &old, &new)
                    },
                    move |saved| {
                        let Some(page) = weak.upgrade() else { return };
                        match saved {
                            Ok(note) => {
                                editor.dialog.force_close();
                                page.done();
                                if let Some(note) = note {
                                    page.toast(&note);
                                }
                            }
                            Err(error) => editor.refuse(&error),
                        }
                    },
                );
            },
        );
        editor.dialog.present(Some(&self.widget));
    }

    /// Gets out of the way while the shell has a window chosen, and then opens
    /// an entry for its app.
    fn choose(self: &Rc<Self>, list: bool) {
        let Some(window) = self.widget.root().and_downcast::<gtk::Window>() else {
            return;
        };
        window.set_visible(false);
        let weak = Rc::downgrade(self);
        shell::background(
            move || {
                let answer = shell::ask(&Request::Rules {
                    action: RulesAction::Pick { list, open: false },
                });
                let app_id = match &answer {
                    Ok(Response::Picked { window: Some(id) }) => {
                        Niri::from_env().desktop().ok().and_then(|desktop| {
                            desktop.windows.into_iter().find(|w| w.id == *id)?.app_id
                        })
                    }
                    _ => None,
                };
                (answer, app_id)
            },
            move |(answer, app_id)| {
                window.present();
                crate::window::focus();
                let Some(page) = weak.upgrade() else { return };
                match (answer, app_id) {
                    (Ok(Response::Picked { window: Some(_) }), Some(app_id)) => {
                        let app = for_app(&app_id, &page.gestures().apps);
                        page.edit("New entry", app, None);
                    }
                    (Ok(Response::Picked { window: Some(_) }), None) => {
                        page.toast("That window has no app ID, or has closed");
                    }
                    (Ok(Response::Picked { window: None }), _) => {}
                    (Ok(Response::Error { message } | Response::Unavailable { message }), _) => {
                        page.toast(&message);
                    }
                    (Ok(_), _) => page.toast("The shell gave an unexpected answer"),
                    (Err(error), _) => page.toast(&error),
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fixed_swipes_follow_the_layout() {
        let three = fixed(Some(GestureLayout::ThreeWindow));
        assert!(three[0].0.starts_with('3') && three[3].0.starts_with('4'));
        let four = fixed(Some(GestureLayout::FourWindow));
        assert!(four[0].0.starts_with('4') && four[3].0.starts_with('3'));
        assert_eq!(fixed(None).len(), 3);
    }

    #[test]
    fn a_new_entry_names_the_app_id() {
        let app = for_app("foot", &[]);
        assert_eq!(app.name, "foot");
        assert_eq!(for_app("foot", &[app]).name, "foot 2");
    }
}
