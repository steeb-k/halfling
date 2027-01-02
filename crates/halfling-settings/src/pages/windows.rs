//! Windows and layout: the parts of the layout and its neighbors that are a
//! matter of taste.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use halfling_config::Config;
use halfling_config::edit::{Edit, Scalar};
use halfling_config::niri::{CenterFocusedColumn, ColumnDisplay, DefaultWidth, PresetWidth};
use halfling_niri::Niri;

use super::View;
use crate::bind::{Group, Kind, Options, Setting, overridden, unless_written};
use crate::settle::{self, Settle};
use crate::shell::background;
use crate::store::Store;

macro_rules! setting {
    ($title:expr, $subtitle:expr, $kind:expr, $($key:expr),+) => {
        Setting {
            key: &[$($key),+],
            title: $title,
            subtitle: $subtitle,
            kind: $kind,
        }
    };
}

macro_rules! space {
    ($title:expr, $subtitle:expr, $max:expr, $get:expr, $($key:expr),+) => {
        setting!(
            $title,
            $subtitle,
            Kind::Number {
                min: 0,
                max: $max,
                step: 1,
                get: $get
            },
            $($key),+
        )
    };
}

pub const SPACE: &[Setting] = &[
    space!(
        "Gaps",
        "Space around windows, in pixels",
        200,
        |c| c.niri.layout.gaps,
        "niri",
        "layout",
        "gaps"
    ),
    space!(
        "Extra space at the left",
        "Kept free at the edge of the screen, in pixels",
        400,
        |c| c.niri.layout.struts.left,
        "niri",
        "layout",
        "struts",
        "left"
    ),
    space!(
        "Extra space at the right",
        "",
        400,
        |c| c.niri.layout.struts.right,
        "niri",
        "layout",
        "struts",
        "right"
    ),
    space!(
        "Extra space at the top",
        "",
        400,
        |c| c.niri.layout.struts.top,
        "niri",
        "layout",
        "struts",
        "top"
    ),
    space!(
        "Extra space at the bottom",
        "",
        400,
        |c| c.niri.layout.struts.bottom,
        "niri",
        "layout",
        "struts",
        "bottom"
    ),
];

pub const COLUMNS: &[Setting] = &[
    setting!(
        "Center the focused column",
        "",
        Kind::Choice {
            options: Options::Fixed(&[
                ("never", "Never"),
                ("always", "Always"),
                ("on-overflow", "When it does not fit"),
            ]),
            get: center,
        },
        "niri",
        "layout",
        "center_focused_column"
    ),
    setting!(
        "Center a lone column",
        "",
        Kind::Switch {
            get: |c| c.niri.layout.always_center_single_column
        },
        "niri",
        "layout",
        "always_center_single_column"
    ),
    setting!(
        "Empty workspace above the first",
        "",
        Kind::Switch {
            get: |c| c.niri.layout.empty_workspace_above_first
        },
        "niri",
        "layout",
        "empty_workspace_above_first"
    ),
    setting!(
        "New columns show windows",
        "",
        Kind::Choice {
            options: Options::Fixed(&[("normal", "Stacked"), ("tabbed", "As tabs"),]),
            get: display,
        },
        "niri",
        "layout",
        "default_column_display"
    ),
];

macro_rules! ring {
    ($name:ident, $section:ident, $key:literal) => {
        pub const $name: &[Setting] = &[
            setting!(
                "Show",
                "",
                Kind::Switch {
                    get: |c| c.niri.layout.$section.enabled
                },
                "niri",
                "layout",
                $key,
                "enabled"
            ),
            setting!(
                "Width",
                "In pixels",
                Kind::Slider {
                    min: 1.0,
                    max: 12.0,
                    step: 1.0,
                    digits: 0,
                    unit: "",
                    get: |c| f64::from(c.niri.layout.$section.width)
                },
                "niri",
                "layout",
                $key,
                "width"
            ),
        ];
    };
}
ring!(FOCUS_RING, focus_ring, "focus_ring");
ring!(BORDER, border, "border");

pub const SHADOW: &[Setting] = &[setting!(
    "Shadows",
    "",
    Kind::Switch {
        get: |c| c.niri.layout.shadow.enabled
    },
    "niri",
    "layout",
    "shadow",
    "enabled"
)];

pub const WINDOWS: &[Setting] = &[
    setting!(
        "Corner radius",
        "In pixels; 0 leaves corners as apps draw them",
        Kind::Slider {
            min: 0.0,
            max: 40.0,
            step: 1.0,
            digits: 0,
            unit: "",
            get: |c| f64::from(c.niri.window.corner_radius)
        },
        "niri",
        "window",
        "corner_radius"
    ),
    setting!(
        "Remember window sizes",
        "Apps open at the size, and floating at the position, you last gave them",
        Kind::Switch {
            get: |c| c.niri.window.remember_size
        },
        "niri",
        "window",
        "remember_size"
    ),
];

pub const MOTION: &[Setting] = &[
    setting!(
        "Animations",
        "",
        Kind::Switch {
            get: |c| c.niri.animations.enabled
        },
        "niri",
        "animations",
        "enabled"
    ),
    setting!(
        "Animation speed",
        "",
        Kind::Marks {
            marks: &[("Slow", 2.0), ("Normal", 1.0), ("Fast", 0.5)],
            digits: 1,
            get: |c| c.niri.animations.slowdown
        },
        "niri",
        "animations",
        "slowdown"
    ),
    setting!(
        "Size of workspaces in the overview",
        "",
        Kind::Marks {
            marks: &[("Small", 0.3), ("Medium", 0.5), ("Large", 0.7)],
            digits: 2,
            get: |c| c.niri.overview.zoom
        },
        "niri",
        "overview",
        "zoom"
    ),
    setting!(
        "Hot corner",
        "The pointer in the top left corner opens the overview",
        Kind::Switch {
            get: |c| c.niri.misc.hot_corners
        },
        "niri",
        "misc",
        "hot_corners"
    ),
];

pub const DEFAULT_WIDTH: &[&str] = &["niri", "layout", "default_column_width"];
pub const PRESET_WIDTHS: &[&str] = &["niri", "layout", "preset_column_widths"];
pub const PRESET_HEIGHTS: &[&str] = &["niri", "layout", "preset_window_heights"];

fn center(config: &Config) -> String {
    match config.niri.layout.center_focused_column {
        CenterFocusedColumn::Never => "never",
        CenterFocusedColumn::Always => "always",
        CenterFocusedColumn::OnOverflow => "on-overflow",
    }
    .into()
}

fn display(config: &Config) -> String {
    match config.niri.layout.default_column_display {
        ColumnDisplay::Normal => "normal",
        ColumnDisplay::Tabbed => "tabbed",
    }
    .into()
}

pub fn settings() -> impl Iterator<Item = &'static Setting> {
    [SPACE, COLUMNS, FOCUS_RING, BORDER, SHADOW, WINDOWS, MOTION]
        .into_iter()
        .flatten()
}

/// A width as the file writes it.
pub fn scalar(width: PresetWidth) -> Scalar {
    match width {
        PresetWidth::Proportion(p) => Scalar::Float((p * 100_000.0).round() / 100_000.0),
        PresetWidth::Fixed(px) => Scalar::Text(format!("{px}px")),
    }
}

/// One width in a row: what it is a measure of, and how much.
struct Width {
    row: adw::PreferencesRow,
    /// The second line: the controls, and room for one more at its end.
    controls: gtk::Box,
    note: gtk::Label,
    kind: gtk::DropDown,
    spin: gtk::SpinButton,
}

fn width_row(title: &str, value: PresetWidth) -> Width {
    // Two lines: in one, the controls are wider than a small window leaves.
    let row = adw::PreferencesRow::new();
    row.set_title(title);
    row.set_activatable(false);
    let body = gtk::Box::new(gtk::Orientation::Vertical, 6);
    body.set_margin_top(8);
    body.set_margin_bottom(8);
    body.set_margin_start(12);
    // With a button at the end this just fits the narrowest window.
    body.set_margin_end(2);
    let name = gtk::Label::new(Some(title));
    name.set_xalign(0.0);
    name.set_wrap(true);
    let note = gtk::Label::new(None);
    note.set_xalign(0.0);
    note.set_wrap(true);
    note.add_css_class("caption");
    note.add_css_class("dim-label");
    note.set_visible(false);
    let controls = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    body.append(&name);
    body.append(&note);
    body.append(&controls);
    row.set_child(Some(&body));
    let kind = gtk::DropDown::from_strings(&["Percent", "Pixels"]);
    kind.set_valign(gtk::Align::Center);
    let label = format!("{title}: measured in");
    crate::bind::named(&kind, &label);
    let spin = gtk::SpinButton::with_range(1.0, 100.0, 1.0);
    spin.connect_input(|spin| unless_written(&spin.text(), spin.value()));
    crate::bind::let_scroll_past(&spin);
    spin.set_valign(gtk::Align::Center);
    spin.set_width_chars(4);
    let label = format!("{title}: amount");
    spin.update_property(&[gtk::accessible::Property::Label(&label)]);
    match value {
        PresetWidth::Proportion(p) => {
            kind.set_selected(0);
            spin.set_range(1.0, 100.0_f64.max(p * 100.0));
            spin.set_value(p * 100.0);
        }
        PresetWidth::Fixed(px) => {
            kind.set_selected(1);
            spin.set_range(1.0, 8000.0);
            spin.set_value(px.into());
        }
    }
    controls.append(&kind);
    controls.append(&spin);
    Width {
        row,
        controls,
        note,
        kind,
        spin,
    }
}

/// What the two controls of a width row say.
fn read_width(kind: &gtk::DropDown, spin: &gtk::SpinButton) -> PresetWidth {
    if kind.selected() == 0 {
        PresetWidth::Proportion(spin.value() / 100.0)
    } else {
        PresetWidth::Fixed(spin.value().round().clamp(1.0, 65535.0) as u32)
    }
}

/// The width of a new column: a slider from a quarter of the screen to all of
/// it, in steps of 5 percent.
fn default_row(percent: f64) -> (adw::ActionRow, gtk::Scale) {
    let title = "Width of a new column";
    let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 25.0, 100.0, 5.0);
    scale.set_draw_value(false);
    scale.set_round_digits(0);
    scale.set_valign(gtk::Align::Center);
    scale.set_width_request(200);
    scale.set_value(percent);
    crate::bind::let_scroll_past(&scale);
    scale.update_property(&[gtk::accessible::Property::Label(title)]);
    let label = gtk::Label::new(None);
    label.add_css_class("dim-label");
    label.add_css_class("numeric");
    label.set_width_chars(5);
    label.set_xalign(1.0);
    label.set_valign(gtk::Align::Center);
    let row = adw::ActionRow::new();
    row.set_use_markup(false);
    row.set_title(title);
    // Clicking the row is no reason to move the slider.
    row.set_activatable(false);
    row.add_suffix(&label);
    row.add_suffix(&scale);
    let text = move |scale: &gtk::Scale| {
        let text = format!("{:.0}%", scale.value());
        label.set_text(&text);
        scale.update_property(&[gtk::accessible::Property::ValueText(&text)]);
    };
    text(&scale);
    scale.connect_value_changed(text);
    (row, scale)
}

/// The widths as last shown, and which of them `user.kdl` sets.
type Shown = (DefaultWidth, Vec<PresetWidth>, Vec<PresetWidth>, [bool; 3]);

/// The column widths and window heights, which are lists or need two controls.
struct Widths {
    store: Rc<Store>,
    written: Rc<dyn Fn()>,
    default: adw::PreferencesGroup,
    widths: adw::PreferencesGroup,
    heights: adw::PreferencesGroup,
    rows: RefCell<Vec<(adw::PreferencesGroup, gtk::Widget)>>,
    shown: RefCell<Option<Shown>>,
    syncing: Cell<bool>,
}

#[derive(Clone, Copy, PartialEq)]
enum List {
    Widths,
    Heights,
}

impl List {
    fn key(self) -> &'static [&'static str] {
        match self {
            Self::Widths => PRESET_WIDTHS,
            Self::Heights => PRESET_HEIGHTS,
        }
    }

    fn of(self, config: &Config) -> Vec<PresetWidth> {
        match self {
            Self::Widths => config.niri.layout.preset_column_widths.clone(),
            Self::Heights => config.niri.layout.preset_window_heights.clone(),
        }
    }
}

impl Widths {
    fn write(self: &Rc<Self>, key: &[&str], value: Scalar) {
        match self.store.change(&[Edit::set(key.iter().copied(), value)]) {
            Ok(()) => {
                self.default.set_description(None);
                (self.written)();
            }
            Err(error) => {
                self.default
                    .set_description(Some(&glib::markup_escape_text(&error)));
                self.shown.replace(None);
            }
        }
        self.fill();
    }

    fn write_list(self: &Rc<Self>, list: List, widths: &[PresetWidth]) {
        self.write(
            list.key(),
            Scalar::List(widths.iter().copied().map(scalar).collect()),
        );
    }

    /// Has the controls of a row write after they stop changing.
    fn connect(self: &Rc<Self>, width: &Width, changed: impl Fn(&Rc<Self>, PresetWidth) + 'static) {
        let changed = Rc::new(changed);
        let settle = Settle::default();
        let waiting = settle.clone();
        let weak = Rc::downgrade(self);
        let (kind, spin) = (width.kind.clone(), width.spin.clone());
        let now = changed.clone();
        let spin_kind = spin.clone();
        width.kind.connect_selected_notify(move |kind| {
            let Some(page) = weak.upgrade() else { return };
            if page.syncing.get() {
                return;
            }
            // Another measure starts somewhere sensible, and an amount of the
            // old one still on its way is not of this one.
            waiting.cancel();
            page.syncing.set(true);
            if kind.selected() == 1 {
                spin_kind.set_range(1.0, 8000.0);
                spin_kind.set_value(800.0);
            } else {
                spin_kind.set_range(1.0, 100.0);
                spin_kind.set_value(50.0);
            }
            page.syncing.set(false);
            // The row is made again by this, and its list is still using itself.
            let (weak, now) = (weak.clone(), now.clone());
            let value = read_width(kind, &spin_kind);
            glib::idle_add_local_once(move || {
                if let Some(page) = weak.upgrade() {
                    now(&page, value);
                }
            });
        });
        let weak = Rc::downgrade(self);
        spin.connect_value_changed(move |spin| {
            let Some(page) = weak.upgrade() else { return };
            if page.syncing.get() {
                return;
            }
            let value = read_width(&kind, spin);
            let (weak, changed) = (Rc::downgrade(&page), changed.clone());
            settle.put(move || {
                if let Some(page) = weak.upgrade() {
                    changed(&page, value);
                }
            });
        });
    }

    fn fill(self: &Rc<Self>) {
        let (default, widths, heights) = {
            let config = self.store.loaded();
            let layout = &config.config.niri.layout;
            (
                layout.default_column_width,
                layout.preset_column_widths.clone(),
                layout.preset_window_heights.clone(),
            )
        };
        let theirs = [DEFAULT_WIDTH, PRESET_WIDTHS, PRESET_HEIGHTS]
            .map(|key| overridden(&self.store.user_kdl(), key).is_some());
        let now = (default, widths.clone(), heights.clone(), theirs);
        if self.shown.borrow().as_ref() == Some(&now) {
            return;
        }
        self.shown.replace(Some(now));
        self.syncing.set(true);
        for (group, row) in self.rows.take() {
            group.remove(&row);
        }
        let mut rows = Vec::new();
        let note = |width: &Width, at: usize| {
            if theirs[at] {
                width.note.set_label("Set in user.kdl, which wins");
                width.note.set_visible(true);
                width.row.set_sensitive(false);
            }
        };

        // A width in pixels, or the window's own, is the usual half.
        let percent = match default {
            DefaultWidth::Width(PresetWidth::Proportion(p)) => (p * 100.0 / 5.0).round() * 5.0,
            _ => 50.0,
        };
        let (row, scale) = default_row(percent);
        if theirs[0] {
            row.set_subtitle("Set in user.kdl, which wins");
            row.set_sensitive(false);
        }
        let (weak, settle) = (Rc::downgrade(self), Settle::default());
        scale.connect_value_changed(move |scale| {
            let Some(page) = weak.upgrade() else { return };
            if page.syncing.get() {
                return;
            }
            let (weak, percent) = (weak.clone(), scale.value());
            settle.put(move || {
                if let Some(page) = weak.upgrade() {
                    page.write(DEFAULT_WIDTH, Scalar::Float(percent / 100.0));
                }
            });
        });
        self.default.add(&row);
        rows.push((self.default.clone(), row.upcast()));

        for (at, (list, group, widths, name)) in [
            (List::Widths, &self.widths, &widths, "Width"),
            (List::Heights, &self.heights, &heights, "Height"),
        ]
        .into_iter()
        .enumerate()
        {
            for (index, value) in widths.iter().enumerate() {
                let width = width_row(&format!("{name} {}", index + 1), *value);
                note(&width, at + 1);
                self.connect(&width, move |page, width| {
                    let mut all = list.of(&page.store.loaded().config);
                    if let Some(slot) = all.get_mut(index) {
                        *slot = width;
                        page.write_list(list, &all);
                    }
                });
                let remove = gtk::Button::from_icon_name("user-trash-symbolic");
                remove.set_valign(gtk::Align::Center);
                remove.add_css_class("flat");
                let label = format!("Remove {name} {}", index + 1);
                remove.update_property(&[gtk::accessible::Property::Label(&label)]);
                let weak = Rc::downgrade(self);
                remove.connect_clicked(move |_| {
                    if let Some(page) = weak.upgrade() {
                        // An amount still on its way counts from the list as
                        // it is, not as it will be.
                        settle::flush();
                        let mut all = list.of(&page.store.loaded().config);
                        if index < all.len() {
                            all.remove(index);
                            page.write_list(list, &all);
                        }
                    }
                });
                remove.set_hexpand(true);
                remove.set_halign(gtk::Align::End);
                width.controls.append(&remove);
                group.add(&width.row);
                rows.push((group.clone(), width.row.upcast()));
            }
            let add = adw::ButtonRow::new();
            add.set_title(match list {
                List::Widths => "Add a column width",
                List::Heights => "Add a window height",
            });
            add.set_start_icon_name(Some("list-add-symbolic"));
            add.set_sensitive(!theirs[at + 1]);
            let weak = Rc::downgrade(self);
            add.connect_activated(move |_| {
                if let Some(page) = weak.upgrade() {
                    let mut all = list.of(&page.store.loaded().config);
                    all.push(PresetWidth::Proportion(0.5));
                    page.write_list(list, &all);
                }
            });
            group.add(&add);
            rows.push((group.clone(), add.upcast()));
        }
        self.rows.replace(rows);
        self.syncing.set(false);
    }
}

/// Starts over with the remembered sizes.
fn forget_row() -> adw::ActionRow {
    let row = adw::ActionRow::new();
    row.set_title("Forget window sizes");
    row.set_subtitle("Apps open at their own size again");
    let button = gtk::Button::with_label("Forget…");
    button.set_valign(gtk::Align::Center);
    crate::bind::named(&button, "Forget window sizes");
    row.add_suffix(&button);
    let weak = row.downgrade();
    button.connect_clicked(move |button| {
        let dialog = adw::AlertDialog::new(
            Some("Forget window sizes?"),
            Some(
                "The sizes and positions of all apps are forgotten. Open windows stay as they are.",
            ),
        );
        dialog.add_response("cancel", "Cancel");
        dialog.add_response("forget", "Forget");
        dialog.set_response_appearance("forget", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        super::focus_first(&dialog, "Cancel");
        let weak = weak.clone();
        dialog.connect_response(Some("forget"), move |_, _| {
            let weak = weak.clone();
            background(
                || Niri::from_env().forget_window_sizes(),
                move |done| {
                    let Some(row) = weak.upgrade() else { return };
                    row.set_subtitle(&match done {
                        Ok(()) => "Forgotten".into(),
                        Err(error) => glib::markup_escape_text(&format!("Not forgotten: {error}")),
                    });
                },
            );
        });
        dialog.present(Some(button));
    });
    row
}

pub fn build(store: &Rc<Store>, written: Rc<dyn Fn()>) -> View {
    let page = adw::PreferencesPage::new();
    let mut groups = Vec::new();
    let mut group = |title: &str, description: &str, settings: &[Setting]| {
        let group = Group::new(store, title, written.clone());
        if !description.is_empty() {
            group.widget.set_description(Some(description));
        }
        group.add_all(settings);
        page.add(&group.widget);
        groups.push(group.clone());
        group
    };
    group("Spacing", "", SPACE);
    group("Columns", "", COLUMNS);

    let plain = |title: &str, description: &str| {
        let group = adw::PreferencesGroup::new();
        group.set_title(title);
        group.set_description((!description.is_empty()).then_some(description));
        page.add(&group);
        group
    };
    let default = plain("Column width", "");
    let widths = plain(
        "Column widths to step through",
        "Mod+R steps through these. With none, a third, half and two thirds.",
    );
    let heights = plain(
        "Window heights to step through",
        "Mod+Alt+R steps through these. With none, a third, half and two thirds.",
    );

    group(
        "Focus ring",
        "A line around the focused window, in your accent color",
        FOCUS_RING,
    );
    group(
        "Border",
        "A line around every window, which takes space",
        BORDER,
    );
    group("Shadows", "", SHADOW);
    group("Windows and workspaces", "", WINDOWS)
        .widget
        .add(&forget_row());
    group("Motion and overview", "", MOTION);

    let widths = Rc::new(Widths {
        store: store.clone(),
        written,
        default,
        widths,
        heights,
        rows: RefCell::default(),
        shown: RefCell::default(),
        syncing: Cell::default(),
    });
    widths.fill();

    let mut view = View::groups(&page, groups);
    view.also_apply(move || widths.fill());
    view
}
