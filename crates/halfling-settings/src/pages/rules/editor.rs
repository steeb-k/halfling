//! The editor of one rule, in a dialog. It works on a copy: nothing is written
//! before Apply, and Cancel writes nothing.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, glib};
use halfling_config::rules::{
    CONDITIONS, Candidate, Match, RELATIVE_TO, TextKind, TextMatch, Timing, WindowRule, shorten,
};
use halfling_niri::OpenWindow;
use toml::Value;

use super::fields::{Field, Kind, SECTIONS, Suggest};

/// How the editor was opened.
pub struct Opened {
    pub heading: &'static str,
    pub rule: WindowRule,
    /// The window a new rule was made from.
    pub window: Option<OpenWindow>,
}

/// What names a control can offer.
#[derive(Debug, Clone, Default)]
pub struct Names {
    pub outputs: Vec<String>,
    pub workspaces: Vec<String>,
}

/// Changes one field of the draft.
type Set = Rc<dyn Fn(Option<Value>)>;

pub struct Editor {
    pub dialog: adw::Dialog,
    draft: RefCell<WindowRule>,
    window: Option<OpenWindow>,
    windows: RefCell<Result<Vec<Candidate>, ()>>,
    names: Names,
    apply: gtk::Button,
    cancel: gtk::Button,
    error: adw::Banner,
    suggestions: gtk::Box,
    matches: gtk::Box,
    count: adw::ActionRow,
    properties: gtk::Box,
    /// The name entry, which says what the rule is called.
    name: adw::EntryRow,
}

fn clear(container: &gtk::Box) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}

fn combo(title: &str, labels: &[&str], selected: usize) -> adw::ComboRow {
    let row = adw::ComboRow::new();
    row.set_use_markup(false);
    row.set_title(title);
    row.set_model(Some(&gtk::StringList::new(labels)));
    row.set_selected(selected as u32);
    row
}

fn named(widget: &impl IsA<gtk::Accessible>, name: &str) {
    // A button with a text is named after that unless told otherwise.
    widget.reset_relation(gtk::AccessibleRelation::LabelledBy);
    widget.update_property(&[gtk::accessible::Property::Label(name)]);
}

/// Has scrolling over a spin button scroll the page, not change the number.
fn let_scroll_past(spin: &gtk::SpinButton) {
    let controllers = spin.observe_controllers();
    let scrolling: Vec<_> = (0..controllers.n_items())
        .filter_map(|at| controllers.item(at))
        .filter_map(|c| c.downcast::<gtk::EventControllerScroll>().ok())
        .collect();
    for controller in scrolling {
        spin.remove_controller(&controller);
    }
}

/// A number with its own unset state: a Set button, or a spin button and a
/// button that unsets it again.
struct NumberRow {
    row: adw::ActionRow,
    spin: gtk::SpinButton,
    unset: gtk::Button,
}

impl NumberRow {
    fn new(
        title: &str,
        subtitle: &str,
        (min, max, step, digits, start): (f64, f64, f64, u32, f64),
        value: Option<f64>,
        set: Rc<dyn Fn(Option<f64>)>,
    ) -> Self {
        let row = adw::ActionRow::new();
        row.set_use_markup(false);
        row.set_title(title);
        row.set_subtitle(subtitle);
        let add = gtk::Button::with_label("Set");
        add.set_valign(gtk::Align::Center);
        named(&add, &format!("Set {title}"));
        let spin = gtk::SpinButton::with_range(min, max, step);
        let_scroll_past(&spin);
        spin.set_digits(digits);
        spin.set_valign(gtk::Align::Center);
        spin.set_value(value.unwrap_or(start));
        named(&spin, title);
        let unset = gtk::Button::from_icon_name("edit-clear-symbolic");
        unset.set_valign(gtk::Align::Center);
        named(&unset, &format!("Unset {title}"));
        row.add_suffix(&add);
        row.add_suffix(&spin);
        row.add_suffix(&unset);
        let shown = {
            let (add, spin, unset) = (add.clone(), spin.clone(), unset.clone());
            move |on: bool| {
                add.set_visible(!on);
                spin.set_visible(on);
                unset.set_visible(on);
            }
        };
        shown(value.is_some());
        let (show, to, from) = (shown.clone(), set.clone(), spin.downgrade());
        add.connect_clicked(move |_| {
            let Some(spin) = from.upgrade() else { return };
            show(true);
            spin.grab_focus();
            to(Some(spin.value()));
        });
        let to = set.clone();
        unset.connect_clicked(move |_| {
            shown(false);
            to(None);
        });
        spin.connect_value_changed(move |spin| {
            if spin.is_visible() {
                set(Some(spin.value()));
            }
        });
        Self { row, spin, unset }
    }
}

/// A spin button's value as the file has it, without the tail of a float.
fn float(value: f64) -> Value {
    Value::Float((value * 1000.0).round() / 1000.0)
}

fn as_number(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Float(f) => Some(*f),
        Value::Integer(i) => Some(*i as f64),
        _ => None,
    }
}

/// A color as text, with a button that chooses one. Empty is unset.
fn color_row(title: &str, value: &str, set: Rc<dyn Fn(String)>) -> adw::EntryRow {
    let row = adw::EntryRow::new();
    row.set_use_markup(false);
    row.set_title(title);
    row.set_text(value);
    row.connect_changed(move |row| set(row.text().trim().to_owned()));
    let button = gtk::ColorDialogButton::new(Some(gtk::ColorDialog::new()));
    if let Ok(color) = gdk::RGBA::parse(value) {
        button.set_rgba(&color);
    }
    button.set_valign(gtk::Align::Center);
    named(&button, &format!("Choose {title}"));
    let entry = row.downgrade();
    button.connect_rgba_notify(move |button| {
        if let Some(entry) = entry.upgrade() {
            let color = button.rgba();
            let byte = |part: f32| (part.clamp(0.0, 1.0) * 255.0).round() as u8;
            let mut text = format!(
                "#{:02x}{:02x}{:02x}",
                byte(color.red()),
                byte(color.green()),
                byte(color.blue())
            );
            if byte(color.alpha()) != 255 {
                text += &format!("{:02x}", byte(color.alpha()));
            }
            entry.set_text(&text);
        }
    });
    row.add_suffix(&button);
    row
}

fn expander(title: &str, subtitle: &str) -> adw::ExpanderRow {
    let row = adw::ExpanderRow::new();
    row.set_use_markup(false);
    row.set_title(title);
    row.set_subtitle(subtitle);
    row
}

const COLOR_SPACES: [&str; 7] = [
    "srgb",
    "srgb-linear",
    "oklab",
    "oklch shorter hue",
    "oklch longer hue",
    "oklch increasing hue",
    "oklch decreasing hue",
];

fn gradient_row(title: &str, note: &str, value: Option<&Value>, set: Set) -> adw::ExpanderRow {
    let row = expander(title, note);
    let table = Rc::new(RefCell::new(
        value.and_then(Value::as_table).cloned().unwrap_or_default(),
    ));
    row.set_expanded(value.is_some());
    // niri needs both ends; without them, it is unset.
    let change = {
        let table = table.clone();
        Rc::new(move |key: &'static str, value: Option<Value>| {
            let mut table = table.borrow_mut();
            match value {
                Some(value) => table.insert(key.into(), value),
                None => table.remove(key),
            };
            let both = table.contains_key("from") && table.contains_key("to");
            set(both.then(|| Value::Table(table.clone())));
        })
    };
    let text = |key: &str| {
        table
            .borrow()
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    for (key, label) in [("from", "From"), ("to", "To")] {
        let change = change.clone();
        row.add_row(&color_row(
            label,
            &text(key),
            Rc::new(move |text| {
                change(key, Some(text).filter(|t| !t.is_empty()).map(Value::String))
            }),
        ));
    }
    let angle = as_number(table.borrow().get("angle"));
    let to = change.clone();
    let angle = NumberRow::new(
        "Angle",
        "Degrees",
        (-360.0, 360.0, 5.0, 0, 180.0),
        angle,
        Rc::new(move |value| to("angle", value.map(|v| Value::Integer(v.round() as i64)))),
    );
    row.add_row(&angle.row);
    for (key, label, options) in [
        ("relative_to", "Across", &["window", "workspace-view"][..]),
        ("in", "Color Space", &COLOR_SPACES[..]),
    ] {
        let current = text(key);
        let mut labels = vec!["Not Set"];
        labels.extend(options);
        // A value written by hand is kept and shown.
        if !current.is_empty() && !options.contains(&current.as_str()) {
            labels.push(&current);
        }
        let at = labels.iter().position(|l| *l == current).unwrap_or(0);
        let choice = combo(label, &labels, at);
        let values: Vec<String> = labels.iter().map(|&l| l.to_owned()).collect();
        let to = change.clone();
        choice.connect_selected_notify(move |row| {
            let at = row.selected() as usize;
            let value = (at > 0).then(|| values.get(at).cloned()).flatten();
            to(key, value.map(Value::String));
        });
        row.add_row(&choice);
    }
    row
}

/// A proportion, a fixed size, the window's own, or unset.
fn size_rows(title: &str, note: &str, value: Option<&Value>, set: Set) -> Vec<gtk::Widget> {
    let pixels = value
        .and_then(Value::as_str)
        .and_then(|s| s.strip_suffix("px")?.parse::<f64>().ok());
    let part = as_number(value).map(|p| p * 100.0);
    let at = match (value, pixels, part) {
        (None, ..) => 0,
        (_, Some(_), _) => 3,
        (_, _, Some(_)) => 2,
        _ => 1,
    };
    let choice = combo(
        title,
        &["Not Set", "Window Decides", "Part of the Screen", "Fixed"],
        at,
    );
    choice.set_subtitle(note);
    let to = set.clone();
    let percent = NumberRow::new(
        &format!("{title}, Percent"),
        "",
        (5.0, 1000.0, 5.0, 0, 50.0),
        Some(part.unwrap_or(50.0)),
        Rc::new(move |v| to(v.map(|v| float(v / 100.0)))),
    );
    let to = set.clone();
    let fixed = NumberRow::new(
        &format!("{title}, Pixels"),
        "Logical pixels",
        (1.0, 65535.0, 10.0, 0, 600.0),
        Some(pixels.unwrap_or(600.0)),
        Rc::new(move |v| to(v.map(|v| Value::String(format!("{}px", v.round()))))),
    );
    percent.row.set_visible(at == 2);
    fixed.row.set_visible(at == 3);
    // Unsetting is the choice above.
    percent.unset.set_visible(false);
    fixed.unset.set_visible(false);
    let widgets = vec![
        choice.clone().upcast(),
        percent.row.clone().upcast(),
        fixed.row.clone().upcast(),
    ];
    choice.connect_selected_notify(move |choice| {
        let at = choice.selected();
        percent.row.set_visible(at == 2);
        fixed.row.set_visible(at == 3);
        set(match at {
            1 => Some(Value::String("auto".into())),
            2 => Some(float(percent.spin.value() / 100.0)),
            3 => Some(Value::String(format!("{}px", fixed.spin.value().round()))),
            _ => None,
        });
    });
    widgets
}

/// A choice, and numbers shown according to it, whose values go together.
/// `value` makes the whole from the two, `shown` says how many numbers.
fn combined(
    choice: adw::ComboRow,
    numbers: &[(&str, f64)],
    (min, max): (f64, f64),
    value: impl Fn(u32, &[f64]) -> Option<Value> + 'static,
    shown: impl Fn(u32) -> usize + 'static,
    set: Set,
) -> Vec<gtk::Widget> {
    let values = Rc::new(RefCell::new(
        numbers.iter().map(|(_, v)| *v).collect::<Vec<_>>(),
    ));
    let chosen = Rc::new(Cell::new(choice.selected()));
    let update = {
        let (values, chosen) = (values.clone(), chosen.clone());
        Rc::new(move || set(value(chosen.get(), &values.borrow())))
    };
    let rows: Vec<adw::ActionRow> = numbers
        .iter()
        .enumerate()
        .map(|(at, &(title, number))| {
            let (values, update) = (values.clone(), update.clone());
            let row = NumberRow::new(
                title,
                "",
                (min, max, 1.0, 0, 0.0),
                Some(number),
                Rc::new(move |v| {
                    if let Some(v) = v {
                        values.borrow_mut()[at] = v;
                        update();
                    }
                }),
            );
            row.unset.set_visible(false);
            row.row.set_visible(at < shown(chosen.get()));
            row.row
        })
        .collect();
    let mut widgets: Vec<gtk::Widget> = vec![choice.clone().upcast()];
    widgets.extend(rows.iter().map(|row| row.clone().upcast::<gtk::Widget>()));
    choice.connect_selected_notify(move |choice| {
        chosen.set(choice.selected());
        for (at, row) in rows.iter().enumerate() {
            row.set_visible(at < shown(choice.selected()));
        }
        update();
    });
    widgets
}

fn pair(x: f64, y: f64) -> toml::Table {
    toml::Table::from_iter([
        ("x".to_owned(), Value::Float(x)),
        ("y".to_owned(), Value::Float(y)),
    ])
}

fn position_rows(title: &str, note: &str, value: Option<&Value>, set: Set) -> Vec<gtk::Widget> {
    let table = value.and_then(Value::as_table);
    let part = |key: &str| as_number(table.and_then(|t| t.get(key))).unwrap_or(0.0);
    let anchor = table.map(|t| {
        t.get("relative_to")
            .and_then(Value::as_str)
            .unwrap_or("top-left")
            .to_owned()
    });
    let mut labels = vec!["Not Set"];
    labels.extend(RELATIVE_TO);
    let at = anchor
        .and_then(|anchor| labels.iter().position(|l| *l == anchor))
        .unwrap_or(0);
    let choice = combo(title, &labels, at);
    choice.set_subtitle(note);
    combined(
        choice,
        &[("Position X", part("x")), ("Position Y", part("y"))],
        (-65535.0, 65535.0),
        |at, v| {
            let anchor = RELATIVE_TO.get((at as usize).checked_sub(1)?)?;
            let mut table = pair(v[0], v[1]);
            table.insert("relative_to".into(), Value::String((*anchor).into()));
            Some(Value::Table(table))
        },
        |at| if at == 0 { 0 } else { 2 },
        set,
    )
}

fn corner_rows(title: &str, note: &str, value: Option<&Value>, set: Set) -> Vec<gtk::Widget> {
    let (at, radii) = match value {
        Some(Value::Array(each)) => {
            let part = |i: usize| as_number(each.get(i)).unwrap_or(0.0);
            (2, [part(0), part(1), part(2), part(3)])
        }
        Some(all) => (1, [as_number(Some(all)).unwrap_or(0.0); 4]),
        None => (0, [12.0; 4]),
    };
    let choice = combo(title, &["Not Set", "All Corners", "Each Corner"], at);
    choice.set_subtitle(note);
    let titles = ["Top Left", "Top Right", "Bottom Right", "Bottom Left"];
    let numbers: Vec<_> = titles.into_iter().zip(radii).collect();
    let widgets = combined(
        choice.clone(),
        &numbers,
        (0.0, 1000.0),
        |at, v| match at {
            1 => Some(Value::Float(v[0])),
            2 => Some(Value::Array(v.iter().map(|&r| Value::Float(r)).collect())),
            _ => None,
        },
        |at| match at {
            0 => 0,
            1 => 1,
            _ => 4,
        },
        set,
    );
    // The first number is the radius of them all, or of one corner.
    if let Some(first) = widgets
        .get(1)
        .and_then(|widget| widget.downcast_ref::<adw::ActionRow>())
    {
        let first = first.clone();
        let name = move |choice: &adw::ComboRow| {
            first.set_title(if choice.selected() == 1 {
                "Radius"
            } else {
                titles[0]
            });
        };
        name(&choice);
        choice.connect_selected_notify(name);
    }
    widgets
}

fn offset_rows(title: &str, note: &str, value: Option<&Value>, set: Set) -> Vec<gtk::Widget> {
    let table = value.and_then(Value::as_table);
    let part = |key: &str| as_number(table.and_then(|t| t.get(key))).unwrap_or(0.0);
    let choice = combo(title, &["Not Set", "Set"], usize::from(value.is_some()));
    choice.set_subtitle(note);
    combined(
        choice,
        &[("Offset X", part("x")), ("Offset Y", part("y"))],
        (-65535.0, 65535.0),
        |at, v| (at == 1).then(|| Value::Table(pair(v[0], v[1]))),
        |at| if at == 0 { 0 } else { 2 },
        set,
    )
}

impl Editor {
    /// Builds the dialog. `applied` is given the rule when Apply is pressed;
    /// the dialog stays until the caller closes it or calls [`Self::refuse`].
    pub fn new(
        opened: Opened,
        names: Names,
        applied: impl Fn(&Rc<Editor>, WindowRule) + 'static,
    ) -> Rc<Self> {
        let dialog = adw::Dialog::new();
        dialog.set_title(opened.heading);
        dialog.set_content_width(560);
        dialog.set_content_height(720);

        let header = adw::HeaderBar::new();
        header.set_show_start_title_buttons(false);
        header.set_show_end_title_buttons(false);
        let cancel = gtk::Button::with_label("Cancel");
        let apply = gtk::Button::with_label("Apply");
        apply.add_css_class("suggested-action");
        header.pack_start(&cancel);
        header.pack_end(&apply);
        let error = adw::Banner::new("");
        error.set_use_markup(false);
        error.set_visible(false);

        let body = gtk::Box::new(gtk::Orientation::Vertical, 18);
        body.set_margin_top(12);
        body.set_margin_bottom(18);
        body.set_margin_start(12);
        body.set_margin_end(12);
        let name = adw::EntryRow::new();
        name.set_title("Name");
        name.set_text(&opened.rule.name);
        let naming = gtk::ListBox::new();
        naming.add_css_class("boxed-list");
        naming.set_selection_mode(gtk::SelectionMode::None);
        naming.append(&name);
        body.append(&naming);
        let section = || gtk::Box::new(gtk::Orientation::Vertical, 18);
        let (suggestions, matches, properties) = (section(), section(), section());
        body.append(&suggestions);
        body.append(&matches);
        let count = adw::ActionRow::new();
        count.set_use_markup(false);
        let counted = adw::PreferencesGroup::new();
        counted.add(&count);
        body.append(&counted);
        body.append(&properties);

        let clamp = adw::Clamp::new();
        clamp.set_child(Some(&body));
        let scrolled = gtk::ScrolledWindow::new();
        scrolled.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scrolled.set_child(Some(&clamp));
        let view = adw::ToolbarView::new();
        view.add_top_bar(&header);
        view.add_top_bar(&error);
        view.set_content(Some(&scrolled));
        dialog.set_child(Some(&view));

        let editor = Rc::new(Self {
            dialog,
            draft: RefCell::new(opened.rule),
            window: opened.window,
            windows: RefCell::new(Err(())),
            names,
            apply,
            cancel: cancel.clone(),
            error,
            suggestions,
            matches,
            count,
            properties,
            name,
        });

        let dialog = editor.dialog.downgrade();
        cancel.connect_clicked(move |_| {
            if let Some(dialog) = dialog.upgrade() {
                dialog.close();
            }
        });
        // Keeps the editor as long as the dialog is up.
        let kept = RefCell::new(Some(editor.clone()));
        editor.dialog.connect_closed(move |_| {
            kept.borrow_mut().take();
        });
        let weak = Rc::downgrade(&editor);
        editor.apply.connect_clicked(move |_| {
            if let Some(editor) = weak.upgrade() {
                let rule = editor.finished();
                editor.error.set_visible(false);
                // Nothing is to be canceled that is already being written.
                editor.busy(true);
                applied(&editor, rule);
            }
        });

        editor.build_suggestions();
        editor.build_matches();
        editor.build_properties();
        editor.count();
        editor
    }

    /// The draft as it is to be written: conditions left blank are dropped.
    fn finished(&self) -> WindowRule {
        let mut rule = self.draft.borrow().clone();
        rule.name = self.name.text().trim().to_owned();
        for list in [&mut rule.matches, &mut rule.excludes] {
            for found in list.iter_mut() {
                for text in [&mut found.app_id, &mut found.title] {
                    // An empty "contains" would hold for everything.
                    if text
                        .as_ref()
                        .is_some_and(|t| t.text.is_empty() && t.kind != TextKind::Is)
                    {
                        *text = None;
                    }
                }
            }
            list.retain(|found| !found.is_empty());
        }
        rule
    }

    fn busy(&self, busy: bool) {
        self.apply.set_sensitive(!busy);
        self.cancel.set_sensitive(!busy);
        self.dialog.set_can_close(!busy);
    }

    /// Says why the rule was not written, and stays open.
    pub fn refuse(&self, message: &str) {
        self.busy(false);
        self.say(message);
    }

    /// Says something over the rule.
    pub fn say(&self, message: &str) {
        self.error.set_title(message);
        self.error.set_visible(true);
        self.error.set_revealed(true);
        self.dialog
            .announce(message, gtk::AccessibleAnnouncementPriority::High);
    }

    /// The open windows, or that niri did not say.
    pub fn set_desktop(&self, windows: Result<Vec<Candidate>, ()>) {
        if *self.windows.borrow() != windows {
            *self.windows.borrow_mut() = windows;
            self.count();
        }
    }

    fn count(&self) {
        let draft = self.finished();
        let windows = self.windows.borrow();
        let everything = if draft.matches.is_empty() {
            "No conditions: the rule applies to every window. "
        } else {
            ""
        };
        let (title, subtitle) = match &*windows {
            Err(()) => match draft.expression_error() {
                Some(error) => ("Matches Nothing".to_owned(), error),
                None => (
                    "Open Windows".to_owned(),
                    "niri does not say which are open".into(),
                ),
            },
            Ok(windows) => match draft.matching(windows) {
                Err(error) => (
                    "Matches Nothing".into(),
                    format!("Not a valid expression: {error}"),
                ),
                Ok(matched) => {
                    let count = matched.windows.len();
                    let title = match count {
                        1 => "Matches 1 Open Window".to_owned(),
                        n => format!("Matches {n} Open Windows"),
                    };
                    let text = |t: &Option<String>| shorten(t.as_deref().unwrap_or("(none)"), 40);
                    let mut lines: Vec<String> = matched
                        .windows
                        .iter()
                        .take(8)
                        .filter_map(|&at| windows.get(at))
                        .map(|w| format!("{}: {}", text(&w.app_id), text(&w.title)))
                        .collect();
                    if count > 8 {
                        lines.push(format!("and {} more", count - 8));
                    }
                    lines.extend(matched.notes);
                    (title, lines.join("\n"))
                }
            },
        };
        self.count.set_title(&title);
        self.count.set_subtitle(&format!("{everything}{subtitle}"));
    }

    /// Changes the draft's matches and recounts.
    fn change_match(&self, exclude: bool, at: usize, change: impl FnOnce(&mut Match)) {
        {
            let mut draft = self.draft.borrow_mut();
            let list = if exclude {
                &mut draft.excludes
            } else {
                &mut draft.matches
            };
            // The one blank match a rule without any is shown with.
            if at >= list.len() {
                list.resize(at + 1, Match::default());
            }
            change(&mut list[at]);
        }
        self.count();
    }

    fn build_suggestions(self: &Rc<Self>) {
        clear(&self.suggestions);
        let Some(window) = &self.window else { return };
        let list = adw::PreferencesGroup::new();
        list.set_title("From This Window");
        let offer = |title: String, apply: Box<dyn Fn(&mut WindowRule)>| {
            let row = adw::ActionRow::new();
            row.set_use_markup(false);
            row.set_title(&title);
            let button = gtk::Button::with_label("Use");
            button.set_valign(gtk::Align::Center);
            named(&button, &format!("Use: {title}"));
            let weak = Rc::downgrade(self);
            button.connect_clicked(move |button| {
                let Some(editor) = weak.upgrade() else { return };
                apply(&mut editor.draft.borrow_mut());
                button.set_sensitive(false);
                button.set_label("Used");
                editor.build_matches();
                editor.build_properties();
                editor.count();
            });
            row.add_suffix(&button);
            list.add(&row);
        };
        if let Some(title) = window.title.clone().filter(|t| !t.is_empty())
            && window.app_id.as_ref().is_some_and(|a| !a.is_empty())
        {
            offer(
                format!("Only With the Title \"{}\"", shorten(&title, 50)),
                Box::new(move |rule| {
                    if rule.matches.is_empty() {
                        rule.matches.push(Match::default());
                    }
                    rule.matches[0].title = Some(TextMatch::new(TextKind::Is, title.clone()));
                }),
            );
        }
        if window.is_floating {
            offer(
                "Open Floating".into(),
                Box::new(|rule| rule.open_floating = Some(true)),
            );
        }
        let (width, height) = window.size;
        if width > 0 && height > 0 {
            offer(
                format!("Open at {width} × {height}"),
                Box::new(move |rule| {
                    for (key, size) in [
                        ("default_column_width", width),
                        ("default_window_height", height),
                    ] {
                        let value = Value::String(format!("{size}px"));
                        if let Ok(with) = rule.with(key, Some(value)) {
                            *rule = with;
                        }
                    }
                }),
            );
        }
        if let Some(place) = &window.workspace {
            if let Some(output) = place.output.clone() {
                offer(
                    format!("Open on Output {output}"),
                    Box::new(move |rule| rule.open_on_output = Some(output.clone())),
                );
            }
            // Only a named workspace can be asked for.
            if let Some(name) = place.name.clone() {
                offer(
                    format!("Open on Workspace {}", shorten(&name, 40)),
                    Box::new(move |rule| rule.open_on_workspace = Some(name.clone())),
                );
            }
        }
        self.suggestions.append(&list);
    }

    fn build_matches(self: &Rc<Self>) {
        clear(&self.matches);
        let draft = self.draft.borrow().clone();
        let blank = [Match::default()];
        let matches: &[Match] = if draft.matches.is_empty() {
            &blank
        } else {
            &draft.matches
        };
        for (at, found) in matches.iter().enumerate() {
            let title = if at == 0 { "Match" } else { "Or Match" };
            let removable = draft.matches.len() > at;
            self.matches
                .append(&self.match_group(title, false, at, found, removable));
        }
        for (at, found) in draft.excludes.iter().enumerate() {
            self.matches
                .append(&self.match_group("Except When", true, at, found, true));
        }
        let buttons = gtk::FlowBox::new();
        buttons.set_selection_mode(gtk::SelectionMode::None);
        buttons.set_max_children_per_line(2);
        for (label, exclude) in [("Add Another Match", false), ("Add an Exception", true)] {
            let button = gtk::Button::with_label(label);
            let weak = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                let Some(editor) = weak.upgrade() else { return };
                {
                    let mut draft = editor.draft.borrow_mut();
                    if exclude {
                        draft.excludes.push(Match::default());
                    } else {
                        let len = draft.matches.len().max(1);
                        draft.matches.resize(len + 1, Match::default());
                    }
                }
                // Not from inside the click on a button that goes away.
                glib::idle_add_local_once(move || editor.build_matches());
            });
            buttons.insert(&button, -1);
        }
        self.matches.append(&buttons);
    }

    fn match_group(
        self: &Rc<Self>,
        title: &str,
        exclude: bool,
        at: usize,
        found: &Match,
        removable: bool,
    ) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::new();
        group.set_title(title);
        if removable {
            let remove = gtk::Button::from_icon_name("user-trash-symbolic");
            remove.add_css_class("flat");
            named(&remove, &format!("Remove {title} {}", at + 1));
            let weak = Rc::downgrade(self);
            remove.connect_clicked(move |_| {
                let Some(editor) = weak.upgrade() else { return };
                {
                    let mut draft = editor.draft.borrow_mut();
                    let list = if exclude {
                        &mut draft.excludes
                    } else {
                        &mut draft.matches
                    };
                    if at < list.len() {
                        list.remove(at);
                    }
                }
                glib::idle_add_local_once(move || {
                    editor.build_matches();
                    editor.count();
                });
            });
            group.set_header_suffix(Some(&remove));
        }

        for (label, is_title, value) in [
            ("App ID", false, &found.app_id),
            ("Title", true, &found.title),
        ] {
            let mut labels = vec!["Any"];
            labels.extend(["Is", "Contains", "Starts With", "Regular Expression"]);
            let selected = value.as_ref().map_or(0, |v| {
                1 + TextKind::ALL.iter().position(|k| *k == v.kind).unwrap_or(0)
            });
            let choice = combo(label, &labels, selected);
            let entry = adw::EntryRow::new();
            entry.set_title(&format!("{label} Text"));
            entry.set_text(value.as_ref().map_or("", |v| &v.text));
            entry.set_visible(value.is_some());
            let change = {
                let weak = Rc::downgrade(self);
                let (choice, entry) = (choice.downgrade(), entry.downgrade());
                Rc::new(move || {
                    let (Some(editor), Some(choice), Some(entry)) =
                        (weak.upgrade(), choice.upgrade(), entry.upgrade())
                    else {
                        return;
                    };
                    let kind = (choice.selected() as usize)
                        .checked_sub(1)
                        .and_then(|at| TextKind::ALL.get(at).copied());
                    entry.set_visible(kind.is_some());
                    let value = kind.map(|kind| TextMatch::new(kind, entry.text()));
                    editor.change_match(exclude, at, |found| {
                        if is_title {
                            found.title = value;
                        } else {
                            found.app_id = value;
                        }
                    });
                })
            };
            let changed = change.clone();
            choice.connect_selected_notify(move |_| changed());
            entry.connect_changed(move |_| change());
            group.add(&choice);
            group.add(&entry);
        }

        let more = expander("More Conditions", "");
        for (key, label) in CONDITIONS {
            let selected = match found.condition(key) {
                None => 0,
                Some(true) => 1,
                Some(false) => 2,
            };
            if selected > 0 {
                more.set_expanded(true);
            }
            let choice = combo(label, &["Either", "Yes", "No"], selected);
            let weak = Rc::downgrade(self);
            choice.connect_selected_notify(move |choice| {
                let Some(editor) = weak.upgrade() else { return };
                let value = match choice.selected() {
                    1 => Some(true),
                    2 => Some(false),
                    _ => None,
                };
                editor.change_match(exclude, at, |found| found.set_condition(key, value));
            });
            more.add_row(&choice);
        }
        group.add(&more);
        group
    }

    fn set(&self, key: &str, value: Option<Value>) {
        let changed = self.draft.borrow().with(key, value);
        match changed {
            Ok(rule) => {
                self.draft.replace(rule);
                self.error.set_visible(false);
            }
            Err(error) => self.refuse(&error),
        }
    }

    fn build_properties(self: &Rc<Self>) {
        clear(&self.properties);
        let list = adw::PreferencesGroup::new();
        list.set_title("What the Rule Does");
        let draft = self.draft.borrow().clone();
        for section in SECTIONS {
            let set = section
                .fields
                .iter()
                .filter(|field| draft.get(field.key).is_some())
                .count();
            let summary = match set {
                0 => String::new(),
                n => format!("{n} set"),
            };
            let row = expander(section.title, &summary);
            for field in section.fields {
                for widget in self.control(field, draft.get(field.key)) {
                    row.add_row(&widget);
                }
            }
            row.set_expanded(set > 0);
            list.add(&row);
        }
        self.properties.append(&list);
    }

    fn control(self: &Rc<Self>, field: &Field, value: Option<Value>) -> Vec<gtk::Widget> {
        let (key, title) = (field.key, field.title);
        let note = Timing::of(key).note();
        let weak = Rc::downgrade(self);
        let set: Set = Rc::new(move |value| {
            if let Some(editor) = weak.upgrade() {
                editor.set(key, value);
            }
        });
        let value = value.as_ref();
        match field.kind {
            Kind::Flag => {
                let selected = match value.and_then(Value::as_bool) {
                    None => 0,
                    Some(true) => 1,
                    Some(false) => 2,
                };
                let row = combo(title, &["Not Set", "Yes", "No"], selected);
                row.set_subtitle(note);
                row.connect_selected_notify(move |row| {
                    set(match row.selected() {
                        1 => Some(Value::Boolean(true)),
                        2 => Some(Value::Boolean(false)),
                        _ => None,
                    });
                });
                vec![row.upcast()]
            }
            Kind::Choice(options) => {
                let mut labels = vec!["Not Set"];
                labels.extend(options.iter().map(|(_, label)| *label));
                let current = value.and_then(Value::as_str);
                let selected = current
                    .and_then(|c| options.iter().position(|(v, _)| *v == c))
                    .map_or(0, |at| at + 1);
                let row = combo(title, &labels, selected);
                row.set_subtitle(note);
                row.connect_selected_notify(move |row| {
                    let chosen = (row.selected() as usize)
                        .checked_sub(1)
                        .and_then(|at| options.get(at));
                    set(chosen.map(|(v, _)| Value::String((*v).into())));
                });
                vec![row.upcast()]
            }
            Kind::Whole { min, max, start } => {
                let row = NumberRow::new(
                    title,
                    note,
                    (min, max, 10.0, 0, start),
                    as_number(value),
                    Rc::new(move |v| set(v.map(|v| Value::Integer(v.round() as i64)))),
                );
                vec![row.row.upcast()]
            }
            Kind::Number {
                min,
                max,
                step,
                digits,
                start,
            } => {
                let row = NumberRow::new(
                    title,
                    note,
                    (min, max, step, digits, start),
                    as_number(value),
                    Rc::new(move |v| set(v.map(float))),
                );
                vec![row.row.upcast()]
            }
            Kind::Name(suggest) => {
                let row = adw::EntryRow::new();
                row.set_title(&if note.is_empty() {
                    title.to_owned()
                } else {
                    format!("{title} · {note}")
                });
                row.set_text(value.and_then(Value::as_str).unwrap_or_default());
                row.connect_changed(move |row| {
                    let text = row.text();
                    set((!text.is_empty()).then(|| Value::String(text.into())));
                });
                let names = match suggest {
                    Suggest::Outputs => &self.names.outputs,
                    Suggest::Workspaces => &self.names.workspaces,
                };
                if !names.is_empty() {
                    row.add_suffix(&offered(&row, title, names));
                }
                vec![row.upcast()]
            }
            Kind::Color => {
                let text = value.and_then(Value::as_str).unwrap_or_default();
                let row = color_row(
                    title,
                    text,
                    Rc::new(move |text| {
                        set(Some(text).filter(|t| !t.is_empty()).map(Value::String))
                    }),
                );
                vec![row.upcast()]
            }
            Kind::Gradient => vec![gradient_row(title, note, value, set).upcast()],
            Kind::Size => size_rows(title, note, value, set),
            Kind::Position => position_rows(title, note, value, set),
            Kind::Corners => corner_rows(title, note, value, set),
            Kind::Offset => offset_rows(title, note, value, set),
        }
    }
}

/// A button that offers names for an entry.
fn offered(entry: &adw::EntryRow, title: &str, names: &[String]) -> gtk::MenuButton {
    let button = gtk::MenuButton::new();
    button.set_icon_name("pan-down-symbolic");
    button.set_valign(gtk::Align::Center);
    named(&button, &format!("Choose for {title}"));
    let popover = gtk::Popover::new();
    let list = gtk::Box::new(gtk::Orientation::Vertical, 4);
    for name in names {
        let choice = gtk::Button::with_label(&shorten(name, 40));
        choice.add_css_class("flat");
        let (entry, popover, name) = (entry.downgrade(), popover.downgrade(), name.clone());
        choice.connect_clicked(move |_| {
            if let Some(entry) = entry.upgrade() {
                entry.set_text(&name);
            }
            if let Some(popover) = popover.upgrade() {
                popover.popdown();
            }
        });
        list.append(&choice);
    }
    let scrolled = gtk::ScrolledWindow::new();
    scrolled.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scrolled.set_propagate_natural_height(true);
    scrolled.set_max_content_height(220);
    scrolled.set_child(Some(&list));
    popover.set_child(Some(&scrolled));
    button.set_popover(Some(&popover));
    button
}
