//! Window rules: the list in the order niri applies them, what halfling and
//! `user.kdl` add to it, and the editor.

mod editor;
mod fields;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use halfling_config::Paths;
use halfling_config::edit::{RuleChange, change_window_rules};
use halfling_config::rules::{Match, TextKind, TextMatch, WindowRule, shorten, unique_name};
use halfling_ipc::rules::RulesAction;
use halfling_ipc::{Request, Response};
use halfling_niri::rules::{UserRules, check, rejected, user_rules};
use halfling_niri::{Niri, Outcome, USER, apply, validate_with_niri};

use self::editor::{Editor, Names, Opened};
use crate::shell;
use crate::store::Store;

/// What a row's menu does.
type Act = Box<dyn Fn(&Rc<Page>)>;

/// What the list was made from.
#[derive(Debug, Clone, PartialEq)]
struct Shown {
    rules: Vec<WindowRule>,
    /// The config file has an error, so there may be rules that are not here.
    unreadable: bool,
    radius: u32,
    user: Vec<(String, String)>,
    problems: Vec<String>,
}

pub struct Page {
    pub widget: adw::ToastOverlay,
    store: Rc<Store>,
    written: Rc<dyn Fn()>,
    buttons: gtk::Box,
    own: gtk::ListBox,
    builtin: adw::PreferencesGroup,
    builtin_list: gtk::ListBox,
    user: adw::PreferencesGroup,
    user_list: gtk::ListBox,
    shown: RefCell<Option<Shown>>,
    /// The rows of halfling's rules.
    rows: RefCell<Vec<adw::ActionRow>>,
    /// A change is being written; the list waits for it.
    busy: Cell<bool>,
    editor: RefCell<Option<std::rc::Weak<Editor>>>,
}

fn boxed() -> gtk::ListBox {
    let list = gtk::ListBox::new();
    list.add_css_class("boxed-list");
    list.set_selection_mode(gtk::SelectionMode::None);
    list
}

fn row(title: &str, subtitle: &str) -> adw::ActionRow {
    let row = adw::ActionRow::new();
    // Titles and app ids are not markup.
    row.set_use_markup(false);
    row.set_title(title);
    row.set_subtitle(subtitle);
    row.set_title_lines(2);
    row.set_subtitle_lines(3);
    row
}

fn shown(store: &Store) -> Shown {
    let loaded = store.loaded();
    let user = match &store.paths().niri {
        Some(dir) => user_rules(&dir.join(USER)),
        None => UserRules::default(),
    };
    Shown {
        rules: loaded.config.niri.window_rules.clone(),
        unreadable: !loaded.errors.is_empty(),
        radius: loaded.config.niri.window.corner_radius,
        user: user
            .rules
            .iter()
            .map(|rule| {
                let mut matches = if rule.matches.is_empty() {
                    "Any window".to_owned()
                } else {
                    rule.matches.join(" or ")
                };
                if !rule.excludes.is_empty() {
                    matches = format!("{matches}, except {}", rule.excludes.join(" or "));
                }
                let properties = rule.properties.join("; ");
                (shorten(&matches, 200), shorten(&properties, 300))
            })
            .collect(),
        problems: user.problems,
    }
}

/// Writes the change and brings niri's files up to it. `Ok` may carry
/// something to tell. Blocks.
fn save(paths: &Paths, change: &RuleChange) -> Result<Option<String>, String> {
    change_window_rules(paths, change).map_err(|error| error.to_string())?;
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
            .map(|rule| format!("niri refuses the rule \"{}\": {}", rule.name, rule.error)),
        Outcome::Failed { error, .. } => Some(format!("niri's files were not written: {error}")),
        Outcome::Kept { errors } => Some(format!("niri's files were not written: {errors}")),
    })
}

/// The rule a new one for this window starts as.
fn for_window(app_id: Option<&str>, title: Option<&str>, rules: &[WindowRule]) -> WindowRule {
    let app_id = app_id.filter(|a| !a.is_empty());
    let mut found = Match::default();
    match (app_id, title) {
        (Some(app_id), _) => found.app_id = Some(TextMatch::new(TextKind::Is, app_id)),
        (None, Some(title)) => found.title = Some(TextMatch::new(TextKind::Is, title)),
        (None, None) => {}
    }
    let base = app_id.or(title).unwrap_or("Rule");
    WindowRule {
        name: unique_name(rules, &shorten(base, 60)),
        matches: if found.is_empty() {
            Vec::new()
        } else {
            vec![found]
        },
        ..WindowRule::default()
    }
}

impl Page {
    pub fn new(store: &Rc<Store>, written: Rc<dyn Fn()>) -> Rc<Self> {
        let body = gtk::Box::new(gtk::Orientation::Vertical, 18);
        body.set_margin_top(12);
        body.set_margin_bottom(18);
        body.set_margin_start(12);
        body.set_margin_end(12);

        let buttons = gtk::Box::new(gtk::Orientation::Vertical, 8);
        let choose = gtk::Button::with_label("Choose a window…");
        choose.add_css_class("suggested-action");
        choose.add_css_class("pill");
        let list = gtk::Button::with_label("From a list…");
        list.add_css_class("pill");
        let add = gtk::Button::with_label("Empty rule");
        add.add_css_class("pill");
        let others = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        others.set_homogeneous(true);
        for button in [&list, &add] {
            button.set_hexpand(true);
            others.append(button);
        }
        buttons.append(&choose);
        buttons.append(&others);
        body.append(&buttons);

        let group = |title: &str, description: &str, list: &gtk::ListBox| {
            let group = adw::PreferencesGroup::new();
            group.set_title(title);
            group.set_description(Some(description));
            group.add(list);
            body.append(&group);
            group
        };
        let own = boxed();
        group(
            "Rules",
            "Applied from the top: where two set the same thing, the lower one wins.",
            &own,
        );
        let builtin_list = boxed();
        let builtin = group(
            "Built in",
            "halfling writes this itself, before your rules.",
            &builtin_list,
        );
        let user_list = boxed();
        let user = group(
            "From user.kdl",
            "Yours, applied after all of the above. Not edited here.",
            &user_list,
        );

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
            buttons,
            own,
            builtin,
            builtin_list,
            user,
            user_list,
            shown: RefCell::default(),
            rows: RefCell::default(),
            busy: Cell::default(),
            editor: RefCell::default(),
        });
        let weak = Rc::downgrade(&page);
        add.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                let rule = WindowRule {
                    name: unique_name(&page.rules(), "Rule"),
                    ..WindowRule::default()
                };
                let opened = Opened {
                    heading: "New rule",
                    rule,
                    window: None,
                };
                page.edit(opened, None);
            }
        });
        for (button, list) in [(choose, false), (list, true)] {
            let weak = Rc::downgrade(&page);
            button.connect_clicked(move |_| {
                if let Some(page) = weak.upgrade() {
                    page.choose(list);
                }
            });
        }
        page
    }

    fn rules(&self) -> Vec<WindowRule> {
        self.store.loaded().config.niri.window_rules.clone()
    }

    fn toast(&self, message: &str) {
        let toast = adw::Toast::new(&glib::markup_escape_text(message));
        toast.set_timeout(8);
        self.widget.add_toast(toast);
    }

    /// Follows the files, `user.kdl` among them, and the open windows.
    pub fn refresh(self: &Rc<Self>) {
        self.fill();
        let editor = self
            .editor
            .borrow()
            .as_ref()
            .and_then(std::rc::Weak::upgrade);
        if let Some(editor) = editor {
            shell::background(
                || Niri::from_env().desktop().map_err(|_| ()),
                move |desktop| {
                    editor.set_desktop(
                        desktop.map(|d| d.windows.iter().map(|w| w.candidate()).collect()),
                    );
                },
            );
        }
    }

    /// Makes the lists anew, if what they show has changed.
    fn fill(self: &Rc<Self>) {
        if self.busy.get() {
            return;
        }
        let now = shown(&self.store);
        if self.shown.borrow().as_ref() == Some(&now) {
            return;
        }
        self.shown.replace(Some(now.clone()));

        self.builtin_list.remove_all();
        self.builtin.set_visible(now.radius > 0);
        if now.radius > 0 {
            let line = row(
                &format!("Rounded corners, radius {}", now.radius),
                "Every window. Set under niri's window settings.",
            );
            line.add_suffix(&gtk::Label::new(Some("built in")));
            self.builtin_list.append(&line);
        }

        self.own.remove_all();
        self.rows.borrow_mut().clear();
        if now.rules.is_empty() {
            self.own.append(&if now.unreadable {
                row(
                    "Not shown",
                    "The config file has an error. The rules in it are back when it is fixed.",
                )
            } else {
                row("No rules yet", "")
            });
        }
        for (at, rule) in now.rules.iter().enumerate() {
            let line = self.rule_row(at, now.rules.len(), rule);
            self.own.append(&line);
            self.rows.borrow_mut().push(line);
        }

        self.user_list.remove_all();
        self.user
            .set_visible(!now.user.is_empty() || !now.problems.is_empty());
        for problem in &now.problems {
            let line = row("user.kdl could not all be read", problem);
            line.add_css_class("error");
            self.user_list.append(&line);
        }
        for (matches, properties) in &now.user {
            let line = row(matches, properties);
            line.add_suffix(&gtk::Label::new(Some("from user.kdl")));
            self.user_list.append(&line);
        }
        self.mark_rejected(now.rules);
    }

    /// Asks niri which rules it refuses, as hand edits can bring one, and says
    /// so on their rows.
    fn mark_rejected(self: &Rc<Self>, rules: Vec<WindowRule>) {
        if rules.iter().all(|rule| !rule.enabled) {
            return;
        }
        let weak = Rc::downgrade(self);
        let asked = rules.clone();
        shell::background(
            move || rejected(&asked, &validate_with_niri),
            move |refused| {
                let Some(page) = weak.upgrade() else { return };
                let current = page.shown.borrow().as_ref().map(|s| s.rules.clone());
                if current != Some(rules) {
                    return;
                }
                for (at, error) in refused {
                    if let Some(line) = page.rows.borrow().get(at) {
                        line.set_subtitle(&format!("Left out: {error}"));
                        line.add_css_class("error");
                    }
                }
            },
        );
    }

    fn rule_row(self: &Rc<Self>, at: usize, count: usize, rule: &WindowRule) -> adw::ActionRow {
        let title = rule.title();
        let matches = shorten(&rule.describe_matches(), 200);
        let subtitle = match rule.properties().len() {
            0 => format!("{matches}\nDoes nothing yet"),
            1 => format!("{matches}\n1 property"),
            n => format!("{matches}\n{n} properties"),
        };
        let line = row(&title, &subtitle);
        line.set_activatable(true);
        let weak = Rc::downgrade(self);
        let old = rule.clone();
        line.connect_activated(move |_| {
            if let Some(page) = weak.upgrade() {
                let opened = Opened {
                    heading: "Edit rule",
                    rule: old.clone(),
                    window: None,
                };
                page.edit(opened, Some((at, old.clone())));
            }
        });

        let switch = gtk::Switch::new();
        switch.set_valign(gtk::Align::Center);
        switch.set_active(rule.enabled);
        switch.update_property(&[gtk::accessible::Property::Label(&format!("Enable {title}"))]);
        let weak = Rc::downgrade(self);
        let old = rule.clone();
        switch.connect_active_notify(move |switch| {
            let Some(page) = weak.upgrade() else { return };
            let new = WindowRule {
                enabled: switch.is_active(),
                ..old.clone()
            };
            let checked = new.enabled.then(|| new.clone());
            let change = RuleChange::Replace {
                at,
                old: old.clone(),
                new,
            };
            page.write(change, checked, None);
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
        let choice = |label: &str, sensitive: bool| {
            let button = gtk::Button::with_label(label);
            button.add_css_class("flat");
            button.set_sensitive(sensitive);
            button.set_height_request(36);
            choices.append(&button);
            button
        };
        let act = |button: gtk::Button, act: Act| {
            let weak = Rc::downgrade(self);
            let popover = popover.downgrade();
            button.connect_clicked(move |_| {
                if let Some(popover) = popover.upgrade() {
                    popover.popdown();
                }
                if let Some(page) = weak.upgrade() {
                    act(&page);
                }
            });
        };
        for (label, to, can) in [
            ("Move up", at.saturating_sub(1), at > 0),
            ("Move down", at + 1, at + 1 < count),
        ] {
            let old = rule.clone();
            act(
                choice(label, can),
                Box::new(move |page| {
                    let change = RuleChange::Move {
                        at,
                        old: old.clone(),
                        to,
                    };
                    page.write(change, None, None);
                }),
            );
        }
        let old = rule.clone();
        act(
            choice("Duplicate", true),
            Box::new(move |page| {
                let base = if old.name.is_empty() {
                    "Rule"
                } else {
                    &old.name
                };
                let copy = WindowRule {
                    name: unique_name(&page.rules(), base),
                    ..old.clone()
                };
                let change = RuleChange::Insert {
                    at: at + 1,
                    rule: copy,
                };
                page.write(change, None, None);
            }),
        );
        let old = rule.clone();
        act(
            choice("Delete", true),
            Box::new(move |page| {
                let change = RuleChange::Remove {
                    at,
                    old: old.clone(),
                };
                page.write(change, None, Some((at, old.clone())));
            }),
        );
        popover.set_child(Some(&choices));
        menu.set_popover(Some(&popover));
        line.add_suffix(&menu);
        line
    }

    /// Makes one change from the list. `checked` has niri look at a rule
    /// first; `deleted` is offered to be put back.
    fn write(
        self: &Rc<Self>,
        change: RuleChange,
        checked: Option<WindowRule>,
        deleted: Option<(usize, WindowRule)>,
    ) {
        if self.busy.replace(true) {
            return;
        }
        self.buttons.set_sensitive(false);
        self.own.set_sensitive(false);
        let paths = self.store.paths().clone();
        let weak = Rc::downgrade(self);
        shell::background(
            move || {
                if let Some(rule) = &checked {
                    check(rule, &validate_with_niri)?;
                }
                save(&paths, &change)
            },
            move |saved| {
                let Some(page) = weak.upgrade() else { return };
                page.done();
                match saved {
                    Ok(note) => {
                        if let Some(note) = note {
                            page.toast(&note);
                        }
                        if let Some((at, rule)) = deleted {
                            page.offer_undo(at, rule);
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

    fn offer_undo(self: &Rc<Self>, at: usize, rule: WindowRule) {
        let title = format!("Deleted {}", rule.title());
        let toast = adw::Toast::new(&glib::markup_escape_text(&title));
        toast.set_button_label(Some("Undo"));
        toast.set_timeout(15);
        let weak = Rc::downgrade(self);
        toast.connect_button_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                let change = RuleChange::Insert {
                    at,
                    rule: rule.clone(),
                };
                page.write(change, None, None);
            }
        });
        self.widget.add_toast(toast);
    }

    /// Whether a rule is being edited, which it then says. Said in the dialog:
    /// a toast would be behind it.
    fn editor_is_open(&self) -> bool {
        let open = self
            .editor
            .borrow()
            .as_ref()
            .and_then(std::rc::Weak::upgrade);
        if let Some(editor) = &open {
            editor.say("Apply or cancel this rule first");
        }
        open.is_some()
    }

    /// Opens the editor; `replacing` is the rule that is being edited.
    fn edit(self: &Rc<Self>, opened: Opened, replacing: Option<(usize, WindowRule)>) {
        if self.editor_is_open() {
            return;
        }
        let weak = Rc::downgrade(self);
        shell::background(
            || {
                let niri = Niri::from_env();
                let desktop = niri.desktop().map_err(|_| ());
                let outputs = niri
                    .displays()
                    .map(|all| all.into_iter().map(|display| display.name).collect())
                    .unwrap_or_default();
                (desktop, outputs)
            },
            move |(desktop, outputs): (Result<halfling_niri::Desktop, ()>, Vec<String>)| {
                let Some(page) = weak.upgrade() else { return };
                // Another may have been asked for while niri was.
                if page.editor_is_open() {
                    return;
                }
                let names = Names {
                    outputs,
                    workspaces: desktop
                        .as_ref()
                        .map(|desktop| desktop.workspace_names.clone())
                        .unwrap_or_default(),
                };
                let applying = Rc::downgrade(&page);
                let editor = Editor::new(opened, names, move |editor, rule| {
                    if let Some(page) = applying.upgrade() {
                        page.applied(editor.clone(), rule, replacing.clone());
                    }
                });
                editor.set_desktop(
                    desktop.map(|d| d.windows.iter().map(|w| w.candidate()).collect()),
                );
                page.editor.replace(Some(Rc::downgrade(&editor)));
                editor.dialog.present(Some(&page.widget));
            },
        );
    }

    fn applied(
        self: &Rc<Self>,
        editor: Rc<Editor>,
        mut rule: WindowRule,
        replacing: Option<(usize, WindowRule)>,
    ) {
        let others = self.rules();
        // Its own name is not taken, wherever the rule stands by now.
        let own = replacing.as_ref().map(|(_, old)| old.name.as_str());
        let taken = !rule.name.is_empty()
            && own != Some(rule.name.as_str())
            && others.iter().any(|other| other.name == rule.name);
        if taken {
            editor.refuse("Another rule already has this name");
            return;
        }
        if rule.name.is_empty() {
            rule.name = unique_name(&others, "Rule");
        }
        let paths = self.store.paths().clone();
        let change = match replacing {
            Some((at, old)) => RuleChange::Replace {
                at,
                old,
                new: rule.clone(),
            },
            None => RuleChange::Add(rule.clone()),
        };
        let weak = Rc::downgrade(self);
        shell::background(
            move || {
                check(&rule, &validate_with_niri)?;
                save(&paths, &change)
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
    }

    /// Gets out of the way while the shell has a window chosen, and then opens
    /// a new rule for it.
    fn choose(self: &Rc<Self>, list: bool) {
        let Some(window) = self.widget.root().and_downcast::<gtk::Window>() else {
            return;
        };
        window.set_visible(false);
        let weak = Rc::downgrade(self);
        shell::background(
            move || {
                shell::ask(&Request::Rules {
                    action: RulesAction::Pick { list, open: false },
                })
            },
            move |answer| {
                window.present();
                crate::window::focus();
                let Some(page) = weak.upgrade() else { return };
                match answer {
                    Ok(Response::Picked { window: Some(id) }) => page.new_for_window(id),
                    Ok(Response::Picked { window: None }) => {}
                    Ok(Response::Error { message } | Response::Unavailable { message }) => {
                        page.toast(&message);
                    }
                    Ok(_) => page.toast("The shell gave an unexpected answer"),
                    Err(error) => page.toast(&error),
                }
            },
        );
    }

    /// A new rule, prefilled from the open window with this id.
    pub fn new_for_window(self: &Rc<Self>, id: u64) {
        let weak = Rc::downgrade(self);
        shell::background(
            || {
                Niri::from_env()
                    .desktop()
                    .map_err(|error| error.to_string())
            },
            move |desktop| {
                let Some(page) = weak.upgrade() else { return };
                let window = match desktop {
                    Ok(desktop) => desktop.windows.into_iter().find(|w| w.id == id),
                    Err(error) => {
                        page.toast(&format!("niri did not say: {error}"));
                        return;
                    }
                };
                let Some(window) = window else {
                    page.toast("That window has closed");
                    return;
                };
                let rule = for_window(
                    window.app_id.as_deref(),
                    window.title.as_deref(),
                    &page.rules(),
                );
                let opened = Opened {
                    heading: "New rule",
                    rule,
                    window: Some(window),
                };
                page.edit(opened, None);
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_rule_matches_the_app_id_and_leaves_the_title() {
        let rule = for_window(Some("foot"), Some("~"), &[]);
        assert_eq!(rule.name, "foot");
        assert_eq!(rule.describe_matches(), "app id is \"foot\"");
        assert_eq!(for_window(Some("foot"), None, &[rule]).name, "foot 2");
        let untitled = for_window(None, Some("Dialog"), &[]);
        assert_eq!(untitled.describe_matches(), "title is \"Dialog\"");
        assert!(for_window(None, None, &[]).matches.is_empty());
    }
}
