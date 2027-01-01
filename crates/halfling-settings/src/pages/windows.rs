//! Windows and layout: the parts of niri's `layout` and its neighbors that are
//! a matter of taste. What is left unsaid stays niri's.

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

pub const SPACE: &[Setting] = &[
    setting!(
        "Gaps",
        "Space around windows, in logical pixels",
        Kind::Number {
            min: 0,
            max: 200,
            step: 1,
            get: |c| c.niri.layout.gaps
        },
        "niri",
        "layout",
        "gaps"
    ),
    setting!(
        "Extra space at the left",
        "Negative takes the gap away",
        Kind::Signed {
            min: -200,
            max: 400,
            step: 4,
            get: |c| c.niri.layout.struts.left
        },
        "niri",
        "layout",
        "struts",
        "left"
    ),
    setting!(
        "Extra space at the right",
        "",
        Kind::Signed {
            min: -200,
            max: 400,
            step: 4,
            get: |c| c.niri.layout.struts.right
        },
        "niri",
        "layout",
        "struts",
        "right"
    ),
    setting!(
        "Extra space at the top",
        "",
        Kind::Signed {
            min: -200,
            max: 400,
            step: 4,
            get: |c| c.niri.layout.struts.top
        },
        "niri",
        "layout",
        "struts",
        "top"
    ),
    setting!(
        "Extra space at the bottom",
        "",
        Kind::Signed {
            min: -200,
            max: 400,
            step: 4,
            get: |c| c.niri.layout.struts.bottom
        },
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
            options: Options::Fixed(&[
                ("default", "niri's default"),
                ("normal", "Stacked"),
                ("tabbed", "As tabs"),
            ]),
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
                "",
                Kind::Number {
                    min: 0,
                    max: 64,
                    step: 1,
                    get: |c| c.niri.layout.$section.width
                },
                "niri",
                "layout",
                $key,
                "width"
            ),
            setting!(
                "Focused color",
                "",
                Kind::Color {
                    get: |c| c.niri.layout.$section.active_color.clone()
                },
                "niri",
                "layout",
                $key,
                "active_color"
            ),
            setting!(
                "Unfocused color",
                "",
                Kind::Color {
                    get: |c| c.niri.layout.$section.inactive_color.clone()
                },
                "niri",
                "layout",
                $key,
                "inactive_color"
            ),
            setting!(
                "Color when asking for attention",
                "",
                Kind::Color {
                    get: |c| c.niri.layout.$section.urgent_color.clone()
                },
                "niri",
                "layout",
                $key,
                "urgent_color"
            ),
        ];
    };
}
ring!(FOCUS_RING, focus_ring, "focus_ring");
ring!(BORDER, border, "border");

pub const ACCENT: &[Setting] = &[setting!(
    "Follow accent color",
    "For the focused window's ring and border, in place of the colors below",
    Kind::Switch {
        get: |c| {
            let ring = &c.niri.layout.focus_ring.active_color;
            c.niri
                .layout
                .follow_accent
                .unwrap_or(*ring == halfling_config::niri::Ring::default().active_color)
        }
    },
    "niri",
    "layout",
    "follow_accent"
)];

pub const SHADOW: &[Setting] = &[
    setting!(
        "Window shadows",
        "",
        Kind::Toggle {
            get: |c| c.niri.layout.shadow.enabled
        },
        "niri",
        "layout",
        "shadow",
        "enabled"
    ),
    setting!(
        "Softness",
        "How far the edge is blurred",
        Kind::Optional {
            min: 0.0,
            max: 100.0,
            step: 1.0,
            digits: 0,
            rest: 30.0,
            get: |c| c.niri.layout.shadow.softness,
        },
        "niri",
        "layout",
        "shadow",
        "softness"
    ),
    setting!(
        "Spread",
        "How far it reaches past the window",
        Kind::Optional {
            min: -50.0,
            max: 50.0,
            step: 1.0,
            digits: 0,
            rest: 5.0,
            get: |c| c.niri.layout.shadow.spread,
        },
        "niri",
        "layout",
        "shadow",
        "spread"
    ),
    setting!(
        "Sideways offset",
        "",
        Kind::Optional {
            min: -100.0,
            max: 100.0,
            step: 1.0,
            digits: 0,
            rest: 0.0,
            get: |c| c.niri.layout.shadow.offset_x,
        },
        "niri",
        "layout",
        "shadow",
        "offset_x"
    ),
    setting!(
        "Downward offset",
        "",
        Kind::Optional {
            min: -100.0,
            max: 100.0,
            step: 1.0,
            digits: 0,
            rest: 5.0,
            get: |c| c.niri.layout.shadow.offset_y,
        },
        "niri",
        "layout",
        "shadow",
        "offset_y"
    ),
    setting!(
        "Shadow color",
        "Such as #00000070; empty is niri's",
        Kind::Color {
            get: |c| c.niri.layout.shadow.color.clone()
        },
        "niri",
        "layout",
        "shadow",
        "color"
    ),
    setting!(
        "Draw behind windows",
        "For windows with see-through corners that are drawn wrong",
        Kind::Switch {
            get: |c| c.niri.layout.shadow.draw_behind_window
        },
        "niri",
        "layout",
        "shadow",
        "draw_behind_window"
    ),
];

pub const WINDOWS: &[Setting] = &[
    setting!(
        "Corner radius",
        "0 leaves corners as apps draw them",
        Kind::Number {
            min: 0,
            max: 40,
            step: 1,
            get: |c| c.niri.window.corner_radius
        },
        "niri",
        "window",
        "corner_radius"
    ),
    setting!(
        "Ask apps not to draw title bars",
        "Applies to apps started afterwards",
        Kind::Switch {
            get: |c| c.niri.window.prefer_no_csd
        },
        "niri",
        "window",
        "prefer_no_csd"
    ),
    setting!(
        "Maximizing keeps the border",
        "For a double-clicked title bar or a maximize button. Off fills the screen edge to edge. Needs halfling’s niri",
        Kind::Switch {
            get: |c| c.niri.window.maximize_keeps_border
        },
        "niri",
        "window",
        "maximize_keeps_border"
    ),
    setting!(
        "Return to the previous workspace",
        "Asking for the workspace already shown goes back",
        Kind::Switch {
            get: |c| c.niri.input.workspace_auto_back_and_forth
        },
        "niri",
        "input",
        "workspace_auto_back_and_forth"
    ),
    setting!(
        "Remember window sizes",
        "Apps open at the size, and floating at the position, you last gave them. Window rules go first. Needs halfling’s niri",
        Kind::Switch {
            get: |c| c.niri.window.remember_size
        },
        "niri",
        "window",
        "remember_size"
    ),
];

pub const BACKGROUND: &[Setting] = &[setting!(
    "Workspace background color",
    "Seen without a wallpaper. With one, halfling makes workspaces see-through so that the picture shows",
    Kind::Color {
        get: |c| c.niri.layout.background_color.clone()
    },
    "niri",
    "layout",
    "background_color"
)];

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
        "Animation slowdown",
        "Above 1 is slower, below is faster",
        Kind::Optional {
            min: 0.1,
            max: 5.0,
            step: 0.1,
            digits: 2,
            rest: 1.0,
            get: |c| c.niri.animations.slowdown,
        },
        "niri",
        "animations",
        "slowdown"
    ),
    setting!(
        "Overview zoom",
        "How large workspaces are in the overview",
        Kind::Optional {
            min: 0.1,
            max: 0.75,
            step: 0.05,
            digits: 2,
            rest: 0.5,
            get: |c| c.niri.overview.zoom,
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
        ColumnDisplay::Default => "default",
        ColumnDisplay::Normal => "normal",
        ColumnDisplay::Tabbed => "tabbed",
    }
    .into()
}

pub fn settings() -> impl Iterator<Item = &'static Setting> {
    [
        SPACE, COLUMNS, ACCENT, FOCUS_RING, BORDER, SHADOW, WINDOWS, BACKGROUND, MOTION,
    ]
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

/// `kinds` are what the list offers; the first of three is "each window's own".
fn width_row(title: &str, auto: bool, value: Option<PresetWidth>) -> Width {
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
    let mut kinds = vec!["Percent", "Pixels"];
    if auto {
        kinds.insert(0, "Window's own");
    }
    let kind = gtk::DropDown::from_strings(&kinds);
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
    let skip = u32::from(auto);
    match value {
        Some(PresetWidth::Proportion(p)) => {
            kind.set_selected(skip);
            spin.set_range(1.0, 100.0_f64.max(p * 100.0));
            spin.set_value(p * 100.0);
        }
        Some(PresetWidth::Fixed(px)) => {
            kind.set_selected(skip + 1);
            spin.set_range(1.0, 8000.0);
            spin.set_value(px.into());
        }
        None => {
            kind.set_selected(0);
            spin.set_visible(false);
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
fn read_width(kind: &gtk::DropDown, spin: &gtk::SpinButton, auto: bool) -> Option<PresetWidth> {
    let selected = kind.selected().checked_sub(u32::from(auto))?;
    Some(if selected == 0 {
        PresetWidth::Proportion(spin.value() / 100.0)
    } else {
        PresetWidth::Fixed(spin.value().round().clamp(1.0, 65535.0) as u32)
    })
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
    fn connect(
        self: &Rc<Self>,
        width: &Width,
        auto: bool,
        changed: impl Fn(&Rc<Self>, Option<PresetWidth>) + 'static,
    ) {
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
            let selected = kind.selected().checked_sub(u32::from(auto));
            spin_kind.set_visible(selected.is_some());
            if selected == Some(1) {
                spin_kind.set_range(1.0, 8000.0);
                spin_kind.set_value(800.0);
            } else {
                spin_kind.set_range(1.0, 100.0);
                spin_kind.set_value(50.0);
            }
            page.syncing.set(false);
            // The row is made again by this, and its list is still using itself.
            let (weak, now) = (weak.clone(), now.clone());
            let value = read_width(kind, &spin_kind, auto);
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
            let value = read_width(&kind, spin, auto);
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

        let value = match default {
            DefaultWidth::Auto => None,
            DefaultWidth::Width(width) => Some(width),
        };
        let width = width_row("Width of a new column", true, value);
        note(&width, 0);
        self.connect(&width, true, |page, width| {
            let value = width.map_or_else(|| Scalar::Text("auto".into()), scalar);
            page.write(DEFAULT_WIDTH, value);
        });
        self.default.add(&width.row);
        rows.push((self.default.clone(), width.row.upcast()));

        for (at, (list, group, widths, name)) in [
            (List::Widths, &self.widths, &widths, "Width"),
            (List::Heights, &self.heights, &heights, "Height"),
        ]
        .into_iter()
        .enumerate()
        {
            for (index, value) in widths.iter().enumerate() {
                let width = width_row(&format!("{name} {}", index + 1), false, Some(*value));
                note(&width, at + 1);
                self.connect(&width, false, move |page, width| {
                    let mut all = list.of(&page.store.loaded().config);
                    if let (Some(width), Some(slot)) = (width, all.get_mut(index)) {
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
        "Mod+R steps through these. With none, niri's own.",
    );
    let heights = plain(
        "Window heights to step through",
        "Mod+Alt+R steps through these. With none, niri's own.",
    );

    group("Focus color", "", ACCENT);
    group("Focus ring", "A line around the focused window", FOCUS_RING);
    group(
        "Border",
        "A line around every window, which takes space",
        BORDER,
    );
    group("Shadows", "", SHADOW);
    group("Windows and workspaces", "", WINDOWS)
        .widget
        .add(&forget_row());
    group("Background", "", BACKGROUND);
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
