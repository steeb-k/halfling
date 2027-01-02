//! The keyboard: layouts, what the special keys do, and typing. The names come
//! from the rules of xkeyboard-config.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use halfling_config::edit::{Edit, Scalar};
use halfling_config::xkb::{self, Chosen, Rules};

use super::View;
use crate::bind::{Group, Kind, Setting, overridden};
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

pub const TYPING: &[Setting] = &[
    setting!(
        "Delay before keys repeat",
        "In milliseconds",
        Kind::Number {
            min: 100,
            max: 5000,
            step: 50,
            get: |c| c.niri.input.keyboard.repeat_delay,
        },
        "niri",
        "input",
        "keyboard",
        "repeat_delay"
    ),
    setting!(
        "Repeats per second",
        "How fast a held key repeats; 0 turns repeating off",
        Kind::Number {
            min: 0,
            max: 200,
            step: 1,
            get: |c| c.niri.input.keyboard.repeat_rate,
        },
        "niri",
        "input",
        "keyboard",
        "repeat_rate"
    ),
    setting!(
        "Start with Num Lock on",
        "For keyboards with a number pad",
        Kind::Switch {
            get: |c| c.niri.input.keyboard.numlock
        },
        "niri",
        "input",
        "keyboard",
        "numlock"
    ),
];

pub const ADVANCED: &[Setting] = &[
    setting!(
        "Key option codes",
        "Codes from the list of key options, separated by commas",
        Kind::Text {
            get: |c| c.niri.input.keyboard.options.clone()
        },
        "niri",
        "input",
        "keyboard",
        "options"
    ),
    setting!(
        "Keyboard model",
        "Leave empty unless some keys type the wrong thing",
        Kind::Text {
            get: |c| c.niri.input.keyboard.model.clone()
        },
        "niri",
        "input",
        "keyboard",
        "model"
    ),
];

pub const LAYOUT: &[&str] = &["niri", "input", "keyboard", "layout"];
pub const VARIANT: &[&str] = &["niri", "input", "keyboard", "variant"];
const OPTIONS: &[&str] = &["niri", "input", "keyboard", "options"];

/// The option groups with a row of their own: the group, its title, what it
/// is for, and what the row says when none is chosen.
const CHOICES: &[(&str, &str, &str, &str)] = &[
    (
        "grp",
        "Switch layouts with",
        "Only matters with more than one layout",
        "Nothing",
    ),
    (
        "caps",
        "Caps Lock key",
        "What pressing it does instead",
        "Works as usual",
    ),
    (
        "compose",
        "Compose key",
        "Press it, then two other keys, to type an accent or a symbol",
        "Nothing",
    ),
];

fn no_rules(rules: &Rules) -> Option<&'static str> {
    rules
        .layouts
        .is_empty()
        .then_some("The list of layouts was not found, so layouts cannot be added here.")
}

/// The layouts the computer is set to, as far as it says.
fn computer_layouts() -> Vec<Chosen> {
    halfling_niri::computer_keyboard()
        .map(|computer| xkb::chosen(&computer.layout, &computer.variant))
        .unwrap_or_default()
}

pub fn settings() -> impl Iterator<Item = &'static Setting> {
    [TYPING, ADVANCED].into_iter().flatten()
}

/// The layout, variant and options on the page, whether `user.kdl` has its own,
/// and whether Caps Lock is the terminal's.
type Shown = (String, String, String, bool, bool);

struct Page {
    store: Rc<Store>,
    written: Rc<dyn Fn()>,
    rules: Rc<Rules>,
    layouts: adw::PreferencesGroup,
    special: adw::PreferencesGroup,
    /// The computer's layouts, shown until the user has their own.
    computer: Vec<Chosen>,
    rows: RefCell<Vec<gtk::Widget>>,
    choices: Vec<adw::ComboRow>,
    shown: RefCell<Option<Shown>>,
    syncing: Cell<bool>,
}

impl Page {
    fn config(&self) -> (String, String, String) {
        let loaded = self.store.loaded();
        let keyboard = &loaded.config.niri.input.keyboard;
        (
            keyboard.layout.clone(),
            keyboard.variant.clone(),
            keyboard.options.clone(),
        )
    }

    fn write(self: &Rc<Self>, edits: &[Edit]) -> Result<(), String> {
        let written = self.store.change(edits);
        match &written {
            Ok(()) => {
                self.layouts.set_description(no_rules(&self.rules));
                (self.written)();
            }
            Err(error) => {
                self.layouts
                    .set_description(Some(&glib::markup_escape_text(error)));
                self.shown.replace(None);
            }
        }
        self.fill();
        written
    }

    fn write_layouts(self: &Rc<Self>, chosen: &[Chosen]) {
        let (layout, variant) = xkb::joined(chosen);
        // The page says why, if it is refused.
        let _ = self.write(&[
            Edit::set(LAYOUT.iter().copied(), Scalar::Text(layout)),
            Edit::set(VARIANT.iter().copied(), Scalar::Text(variant)),
        ]);
    }

    /// What a layout and variant are called.
    fn name(&self, chosen: &Chosen) -> (String, String) {
        let layout = self
            .rules
            .layout_label(&chosen.layout)
            .map_or_else(|| chosen.layout.clone(), str::to_owned);
        let variant = if chosen.variant.is_empty() {
            chosen.layout.clone()
        } else {
            let label = self
                .rules
                .variants_of(&chosen.layout)
                .find(|v| v.name == chosen.variant)
                .map_or_else(|| chosen.variant.clone(), |v| v.label.clone());
            format!("{}: {label}", chosen.layout)
        };
        (layout, variant)
    }

    fn fill(self: &Rc<Self>) {
        let (layout, variant, options) = self.config();
        let theirs = overridden(&self.store.user_kdl(), LAYOUT);
        let terminal = self.store.loaded().config.terminal.takes_caps_lock();
        let now = (
            layout.clone(),
            variant.clone(),
            options.clone(),
            theirs.is_some(),
            terminal,
        );
        if self.shown.borrow().as_ref() == Some(&now) {
            return;
        }
        self.shown.replace(Some(now));
        self.syncing.set(true);
        let chosen = xkb::chosen(&layout, &variant);
        for row in self.rows.take() {
            self.layouts.remove(&row);
        }
        let mut rows: Vec<gtk::Widget> = Vec::new();
        // Without layouts of their own, the computer's are used; it says so.
        let own = !chosen.is_empty();
        if !own {
            let row = adw::ActionRow::new();
            row.set_use_markup(false);
            row.set_title("The computer\u{2019}s layout");
            row.set_subtitle(&match (&theirs, self.computer.is_empty()) {
                (Some(line), _) => format!("user.kdl sets the layout: {line}"),
                (None, true) => "Add a layout to use your own".to_owned(),
                (None, false) => self
                    .computer
                    .iter()
                    .map(|one| self.name(one).0)
                    .collect::<Vec<_>>()
                    .join(", "),
            });
            self.layouts.add(&row);
            rows.push(row.upcast());
        }
        for (at, one) in chosen.iter().enumerate() {
            let row = adw::ActionRow::new();
            row.set_use_markup(false);
            let (title, subtitle) = self.name(one);
            row.set_title(&title);
            row.set_subtitle(&subtitle);
            row.set_sensitive(theirs.is_none());
            for (icon, verb, to) in [
                ("go-up-symbolic", "Move up", at.checked_sub(1)),
                (
                    "go-down-symbolic",
                    "Move down",
                    (at + 1 < chosen.len()).then_some(at + 1),
                ),
                ("user-trash-symbolic", "Remove", None),
            ] {
                let remove = verb == "Remove";
                let button = gtk::Button::from_icon_name(icon);
                button.set_valign(gtk::Align::Center);
                button.add_css_class("flat");
                button.set_sensitive(remove || to.is_some());
                let label = format!("{verb} {title}");
                button.update_property(&[gtk::accessible::Property::Label(&label)]);
                let weak = Rc::downgrade(self);
                let chosen = chosen.clone();
                button.connect_clicked(move |_| {
                    let Some(page) = weak.upgrade() else { return };
                    let mut chosen = chosen.clone();
                    match to {
                        Some(to) => chosen.swap(at, to),
                        None => {
                            chosen.remove(at);
                        }
                    }
                    page.write_layouts(&chosen);
                });
                row.add_suffix(&button);
            }
            self.layouts.add(&row);
            rows.push(row.upcast());
        }
        let add = adw::ButtonRow::new();
        add.set_title("Add a layout");
        add.set_start_icon_name(Some("list-add-symbolic"));
        // xkb holds four groups.
        add.set_sensitive(theirs.is_none() && chosen.len() < 4 && !self.rules.layouts.is_empty());
        let weak = Rc::downgrade(self);
        add.connect_activated(move |add| {
            if let Some(page) = weak.upgrade() {
                page.pick_layout(add);
            }
        });
        self.layouts.add(&add);
        rows.push(add.upcast());
        self.rows.replace(rows);

        let set = xkb::split_options(&options);
        for (row, &(group, _, _, none)) in self.choices.iter().zip(CHOICES) {
            let names: Vec<_> = self.rules.options_of(group).collect();
            let chosen: Vec<&String> = set
                .iter()
                .filter(|o| o.split_once(':').is_some_and(|(g, _)| g == group))
                .collect();
            let at = chosen
                .first()
                .and_then(|one| names.iter().position(|entry| entry.name == **one));
            // Several of one group, or one unknown here: shown, not guessed.
            let mixed = chosen.len() > 1 || (!chosen.is_empty() && at.is_none());
            let mut labels = vec![if mixed {
                "Several, see More key options"
            } else {
                none
            }];
            labels.extend(names.iter().map(|entry| entry.label.as_str()));
            let taken = terminal && group == "caps";
            if taken {
                labels[0] = "Opens the dropdown terminal";
            }
            row.set_model(Some(&gtk::StringList::new(&labels)));
            row.set_selected(at.filter(|_| !taken).map_or(0, |at| at as u32 + 1));
            row.set_sensitive(theirs.is_none() && !taken);
            row.set_visible(!names.is_empty());
            if group == "grp" {
                let taken = chosen.iter().any(|o| *o == "grp:win_space_toggle");
                self.special.set_description(
                    taken.then_some("Mod+Space opens the launcher, so it cannot switch layouts"),
                );
            }
        }
        self.syncing.set(false);
    }

    fn pick_layout(self: &Rc<Self>, parent: &impl IsA<gtk::Widget>) {
        let mut items = Vec::new();
        for layout in &self.rules.layouts {
            items.push((
                layout.label.clone(),
                layout.name.clone(),
                Chosen {
                    layout: layout.name.clone(),
                    variant: String::new(),
                },
            ));
            for variant in self.rules.variants_of(&layout.name) {
                items.push((
                    variant.label.clone(),
                    format!("{}: {}", layout.name, variant.name),
                    Chosen {
                        layout: layout.name.clone(),
                        variant: variant.name.clone(),
                    },
                ));
            }
        }
        let shown: Vec<(String, String)> = items
            .iter()
            .map(|(title, subtitle, _)| (title.clone(), subtitle.clone()))
            .collect();
        let weak = Rc::downgrade(self);
        super::pick(parent, "Add a layout", shown, move |at| {
            let Some(page) = weak.upgrade() else { return };
            let (layout, variant, _) = page.config();
            let mut chosen = xkb::chosen(&layout, &variant);
            // Adding to the computer's layout keeps it.
            if chosen.is_empty() {
                chosen = page.computer.clone();
            }
            if let Some((_, _, one)) = items.get(at)
                && !chosen.contains(one)
            {
                chosen.push(one.clone());
                page.write_layouts(&chosen);
            }
        });
    }

    /// Every option of every group, each with a switch.
    fn all_options(self: &Rc<Self>, parent: &impl IsA<gtk::Widget>) {
        let dialog = adw::Dialog::new();
        dialog.set_title("More key options");
        dialog.set_content_width(520);
        dialog.set_content_height(600);
        let page = adw::PreferencesPage::new();
        let set = xkb::split_options(&self.config().2);
        for group in &self.rules.groups {
            let names: Vec<_> = self.rules.options_of(&group.name).collect();
            if names.is_empty() {
                continue;
            }
            let expander = adw::ExpanderRow::new();
            expander.set_use_markup(false);
            expander.set_title(&group.label);
            let on = names.iter().filter(|o| set.contains(&o.name)).count();
            if on > 0 {
                expander.set_subtitle(&format!("{on} turned on"));
            }
            for option in names {
                let row = adw::SwitchRow::new();
                row.set_use_markup(false);
                row.set_title(&option.label);
                row.set_active(set.contains(&option.name));
                let weak = Rc::downgrade(self);
                let name = option.name.clone();
                row.connect_active_notify(move |row| {
                    let Some(page) = weak.upgrade() else { return };
                    let set = page.config().2;
                    let on = row.is_active();
                    // As when it is put back below.
                    if xkb::split_options(&set).contains(&name) == on {
                        return;
                    }
                    let options = xkb::with_option(&set, &name, on);
                    let edit = Edit::set(OPTIONS.iter().copied(), Scalar::Text(options));
                    match page.write(&[edit]) {
                        Ok(()) => row.set_subtitle(""),
                        Err(error) => {
                            row.set_subtitle(&format!("Not changed: {error}"));
                            row.set_active(!on);
                        }
                    }
                });
                expander.add_row(&row);
            }
            let holder = adw::PreferencesGroup::new();
            holder.add(&expander);
            page.add(&holder);
        }
        let view = adw::ToolbarView::new();
        view.add_top_bar(&adw::HeaderBar::new());
        view.set_content(Some(&page));
        dialog.set_child(Some(&view));
        dialog.present(Some(parent));
    }
}

pub fn build(store: &Rc<Store>, written: Rc<dyn Fn()>) -> View {
    let rules = Rc::new(xkb::read(&xkb::rules_path()).unwrap_or_default());
    let page = adw::PreferencesPage::new();

    let layouts = adw::PreferencesGroup::new();
    layouts.set_title("Layouts");
    layouts.set_description(no_rules(&rules));
    page.add(&layouts);

    let special = adw::PreferencesGroup::new();
    special.set_title("Special keys");
    special.set_description(Some("Change what some keys do"));
    let choices: Vec<_> = CHOICES
        .iter()
        .map(|&(_, title, subtitle, _)| {
            let row = adw::ComboRow::new();
            row.set_title(title);
            row.set_subtitle(subtitle);
            // The names are long.
            row.set_use_subtitle(true);
            super::whole_names(&row);
            special.add(&row);
            row
        })
        .collect();
    let all = adw::ButtonRow::new();
    all.set_title("More key options");
    all.set_end_icon_name(Some("go-next-symbolic"));
    all.set_sensitive(!rules.groups.is_empty());
    special.add(&all);
    page.add(&special);

    let typing = Group::new(store, "Typing", written.clone());
    typing.add_all(TYPING);
    page.add(&typing.widget);
    let advanced = Group::new(store, "Advanced", written.clone());
    advanced.add_all(ADVANCED);
    page.add(&advanced.widget);

    let keyboard = Rc::new(Page {
        store: store.clone(),
        written,
        rules,
        layouts,
        special,
        computer: computer_layouts(),
        rows: RefCell::default(),
        choices,
        shown: RefCell::default(),
        syncing: Cell::default(),
    });

    for (row, &(group, _, _, _)) in keyboard.choices.iter().zip(CHOICES) {
        let weak = Rc::downgrade(&keyboard);
        row.connect_selected_notify(move |row| {
            let Some(page) = weak.upgrade() else { return };
            if page.syncing.get() {
                return;
            }
            let weak = weak.clone();
            let choice = (row.selected() as usize)
                .checked_sub(1)
                .and_then(|at| page.rules.options_of(group).nth(at))
                .map(|entry| entry.name.clone());
            // The list may be made again by this, and is still using itself.
            glib::idle_add_local_once(move || {
                let Some(page) = weak.upgrade() else { return };
                let options = xkb::with_choice(&page.config().2, group, choice.as_deref());
                let _ = page.write(&[Edit::set(OPTIONS.iter().copied(), Scalar::Text(options))]);
            });
        });
    }
    let weak = Rc::downgrade(&keyboard);
    all.connect_activated(move |all| {
        if let Some(page) = weak.upgrade() {
            page.all_options(all);
        }
    });
    keyboard.fill();

    let mut view = View::groups(&page, vec![typing, advanced]);
    view.also_apply(move || keyboard.fill());
    view
}
