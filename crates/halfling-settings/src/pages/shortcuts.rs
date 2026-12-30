//! Shortcuts: every bind halfling writes, by what it does. The rules about
//! which keys may be taken are `halfling_config::shortcuts`'.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib::translate::IntoGlib;
use gtk::{gdk, glib};
use halfling_config::shortcuts::{
    self, Action, Binds, Chord, Group as Section, Shortcut, refusal, same_keys,
};

use super::View;
use crate::bind::{Group, Kind, Setting};
use crate::store::Store;

pub const SETTINGS: &[Setting] = &[Setting {
    key: &["niri", "misc", "hotkey_overlay_at_startup"],
    title: "Show niri's list of shortcuts at startup",
    subtitle: "",
    kind: Kind::Switch {
        get: |config| config.niri.misc.hotkey_overlay_at_startup,
    },
}];

/// Written by this page's own dialogs.
pub const BINDS: &[&str] = &["niri", "binds"];

pub const RESERVED: (&str, &str) = (
    "Mod+Grave  ·  Mod+Shift+Grave",
    "Reserved for the drop-down terminal",
);

/// What a row says after its name.
fn keys_text(shortcut: &Shortcut) -> String {
    let spelled = |keys: &[String]| {
        keys.iter()
            .map(|key| Chord::parse(key).map_or_else(|| key.clone(), |chord| chord.spelled()))
            .collect::<Vec<_>>()
            .join("  ·  ")
    };
    if !shortcut.keys.is_empty() {
        spelled(&shortcut.keys)
    } else if !shortcut.off_keys.is_empty() {
        format!("Off (was {})", spelled(&shortcut.off_keys))
    } else {
        "No key".into()
    }
}

/// Whether every word is in the name or the keys.
pub fn matches(query: &str, name: &str, keys: &str) -> bool {
    let text = format!("{name} {keys}").to_lowercase();
    query
        .to_lowercase()
        .split_whitespace()
        .all(|word| text.contains(word))
}

/// The chord for a key pressed with `held`, as the key is engraved: niri binds
/// Shift+1, not the exclamation mark. Nothing while only modifiers are down.
fn chord_of(key: gdk::Key, held: gdk::ModifierType) -> Option<String> {
    // Shift turns Tab into another symbol.
    let mut name = match key.to_lower().name()?.as_str() {
        "ISO_Left_Tab" => "Tab".to_owned(),
        other => other.to_owned(),
    };
    // GDK leaves the prefix off the names of the media keys.
    let code = key.into_glib();
    if (0x1008_fe00..=0x1008_ffff).contains(&code) && !name.starts_with("XF86") {
        name = format!("XF86{name}");
    }
    if [
        "Control",
        "Shift",
        "Alt",
        "Super",
        "Meta",
        "Hyper",
        "ISO_Level",
        "Caps",
        "Num_Lock",
    ]
    .iter()
    .any(|start| name.starts_with(start))
    {
        return None;
    }
    let mut chord = String::new();
    for (mask, modifier) in [
        (gdk::ModifierType::SUPER_MASK, "Mod+"),
        (gdk::ModifierType::CONTROL_MASK, "Ctrl+"),
        (gdk::ModifierType::SHIFT_MASK, "Shift+"),
        (gdk::ModifierType::ALT_MASK, "Alt+"),
    ] {
        if held.contains(mask) {
            chord.push_str(modifier);
        }
    }
    chord.push_str(&name);
    Some(chord)
}

/// The key without what Shift makes of it.
fn engraved(widget: &gtk::Widget, keycode: u32, pressed: gdk::Key) -> gdk::Key {
    widget
        .display()
        .translate_key(keycode, gdk::ModifierType::empty(), 0)
        .map_or(pressed, |(key, ..)| key)
}

/// Takes the keys, or says why not.
type Take = dyn Fn(&str) -> Result<(), String>;

/// What a button of the editor does with the shortcut as it now is.
type Change = Box<dyn Fn(&Rc<Page>, &Binds, &Shortcut)>;

/// The binds and `user.kdl`'s own, as last shown.
type Shown = (Binds, Vec<(String, String)>);

/// Asks for keys, by pressing them or typing their name. `take` says why it
/// will not have them, or nothing once it has.
fn capture(parent: &gtk::Widget, take: Rc<Take>) {
    let dialog = adw::Dialog::new();
    dialog.set_title("Press the keys");
    dialog.set_content_width(420);
    let body = gtk::Box::new(gtk::Orientation::Vertical, 12);
    body.set_margin_top(12);
    body.set_margin_bottom(18);
    body.set_margin_start(12);
    body.set_margin_end(12);
    let press = gtk::Label::new(Some("Press Mod and another key"));
    press.add_css_class("title-3");
    press.set_wrap(true);
    let why = gtk::Label::new(None);
    why.add_css_class("error");
    why.set_wrap(true);
    why.set_visible(false);
    let typed = adw::EntryRow::new();
    typed.set_title("Or type them, such as Mod+Shift+M");
    typed.set_show_apply_button(true);
    let list = gtk::ListBox::new();
    list.add_css_class("boxed-list");
    list.set_selection_mode(gtk::SelectionMode::None);
    list.append(&typed);
    body.append(&press);
    body.append(&why);
    body.append(&list);

    let offer: Rc<dyn Fn(String)> = Rc::new({
        let (dialog, why) = (dialog.downgrade(), why.clone());
        move |chord: String| {
            let chord = Chord::parse(&chord).map_or(chord, |parsed| parsed.spelled());
            match take(&chord) {
                Ok(()) => {
                    if let Some(dialog) = dialog.upgrade() {
                        dialog.close();
                    }
                }
                Err(reason) => {
                    why.set_label(&format!("{chord}: {reason}"));
                    why.set_visible(true);
                }
            }
        }
    });
    let chosen = offer.clone();
    typed.connect_apply(move |row| chosen(row.text().trim().to_owned()));

    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let entry = typed.downgrade();
    keys.connect_key_pressed(move |controller, key, keycode, held| {
        let held = held - gdk::ModifierType::LOCK_MASK;
        let held = held
            & (gdk::ModifierType::SUPER_MASK
                | gdk::ModifierType::CONTROL_MASK
                | gdk::ModifierType::SHIFT_MASK
                | gdk::ModifierType::ALT_MASK);
        let Some(widget) = controller.widget() else {
            return glib::Propagation::Proceed;
        };
        let plain = (held - gdk::ModifierType::SHIFT_MASK).is_empty();
        // Without a modifier these move about and type; Escape closes.
        let typing = entry.upgrade().is_some_and(|entry| {
            widget
                .root()
                .and_then(|root| root.focus())
                .is_some_and(|focus| focus.is_ancestor(&entry))
        });
        let moving = matches!(
            key,
            gdk::Key::Escape
                | gdk::Key::Tab
                | gdk::Key::ISO_Left_Tab
                | gdk::Key::Return
                | gdk::Key::space
                | gdk::Key::Up
                | gdk::Key::Down
        );
        let chord = chord_of(engraved(&widget, keycode, key), held);
        // Print and the media keys do nothing in the entry, and may be alone.
        // Nor do F1 and the like, which may not: better said than ignored.
        let alone = chord.as_deref().is_some_and(|c| refusal(c).is_none())
            || (gdk::Key::F1..=gdk::Key::F35).contains(&key);
        if plain && (moving || (typing && !alone)) {
            return glib::Propagation::Proceed;
        }
        match chord {
            Some(chord) => {
                offer(chord);
                glib::Propagation::Stop
            }
            None => glib::Propagation::Proceed,
        }
    });
    dialog.add_controller(keys);

    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    let scrolled = gtk::ScrolledWindow::new();
    scrolled.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scrolled.set_propagate_natural_height(true);
    scrolled.set_child(Some(&body));
    view.set_content(Some(&scrolled));
    dialog.set_child(Some(&view));
    dialog.present(Some(parent));

    // So that niri's own binds arrive here and do not run.
    let toplevel = parent
        .native()
        .and_then(|native| native.surface())
        .and_downcast::<gdk::Toplevel>();
    if let Some(toplevel) = toplevel {
        toplevel.inhibit_system_shortcuts(None::<&gdk::Event>);
        dialog.connect_closed(move |_| toplevel.restore_system_shortcuts());
    }
}

/// Who has to agree before `chosen` is saved: the names of those that lose.
fn losers(current: &Binds, new: &Binds, own: Option<&Action>) -> Vec<String> {
    let mut lost = Vec::new();
    for (key, bind) in current {
        if bind.disabled
            || bind.action.is_empty()
            || own.is_some_and(|own| Action::of(bind) == *own)
        {
            continue;
        }
        let kept = new
            .iter()
            .any(|(k, b)| same_keys(k, key) && Action::of(b) == Action::of(bind) && !b.disabled);
        if !kept {
            let name = shortcuts::describe(&Action::of(bind), bind.title.as_deref()).1;
            lost.push(format!("{key} is used by \"{name}\""));
        }
    }
    lost
}

/// Without it the words go to the program as they are.
fn shell_row(on: bool) -> adw::SwitchRow {
    let row = adw::SwitchRow::new();
    row.set_title("Run in a shell");
    row.set_subtitle("Needed for pipes, variables and wildcards");
    row.set_active(on);
    row
}

struct Page {
    store: Rc<Store>,
    written: Rc<dyn Fn()>,
    widget: adw::PreferencesPage,
    search: gtk::SearchEntry,
    groups: Vec<(Section, adw::PreferencesGroup)>,
    user: adw::PreferencesGroup,
    rows: RefCell<Vec<(adw::PreferencesGroup, gtk::Widget, String, String)>>,
    shown: RefCell<Option<Shown>>,
    /// The open editor, and what it edits.
    editor: RefCell<Option<(adw::Dialog, Action)>>,
}

impl Page {
    fn binds(&self) -> Binds {
        self.store.loaded().config.niri.binds.clone()
    }

    fn list(&self) -> Vec<Shortcut> {
        shortcuts::list(&self.binds(), &self.store.base_binds())
    }

    fn find(&self, action: &Action) -> Option<Shortcut> {
        self.list().into_iter().find(|s| s.action == *action)
    }

    /// What `user.kdl` runs on these keys.
    fn theirs(&self, key: &str) -> Option<(String, String)> {
        self.store
            .user_kdl()
            .binds
            .iter()
            .find(|(known, _)| same_keys(known, key))
            .map(|(key, what)| (key.clone(), what.clone()))
    }

    /// Writes `new` and shows the result.
    fn save(self: &Rc<Self>, old: &Binds, new: &Binds) -> Result<(), String> {
        let saved = self.store.change_binds(old, new);
        if saved.is_ok() {
            (self.written)();
        }
        self.fill();
        saved
    }

    /// Writes `new`, asking first if someone loses a key by it.
    fn propose(self: &Rc<Self>, own: Option<Action>, old: Binds, new: Binds) {
        let lost = losers(&old, &new, own.as_ref());
        let weak = Rc::downgrade(self);
        let go = move || {
            let Some(page) = weak.upgrade() else { return };
            if let Err(error) = page.save(&old, &new) {
                page.tell(&error);
            }
            page.redraw_editor();
        };
        if lost.is_empty() {
            return go();
        }
        let dialog = adw::AlertDialog::new(
            Some("Replace the shortcut?"),
            Some(&format!(
                "{}. Replacing takes the keys away.",
                lost.join(". ")
            )),
        );
        dialog.add_response("cancel", "Cancel");
        dialog.add_response("replace", "Replace");
        dialog.set_response_appearance("replace", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        super::focus_first(&dialog, "Cancel");
        dialog.connect_response(Some("replace"), move |_, _| go());
        dialog.present(Some(&self.widget));
    }

    fn tell(&self, message: &str) {
        let dialog = adw::AlertDialog::new(Some("The shortcut was not saved"), Some(message));
        dialog.add_response("close", "Close");
        dialog.present(Some(&self.widget));
    }

    /// Takes the keys pressed for `action`, in place of `old` if given.
    fn take_keys(self: &Rc<Self>, parent: &gtk::Widget, action: Action, old: Option<String>) {
        let weak = Rc::downgrade(self);
        capture(
            parent,
            Rc::new(move |chord| {
                let page = weak.upgrade().ok_or("The window is closing")?;
                page.allowed(chord)?;
                let shortcut = page.find(&action).ok_or("It is gone from the config")?;
                let binds = page.binds();
                let new = shortcuts::with_key(&binds, &shortcut, old.as_deref(), chord);
                // Asked once the capture is out of the way.
                let (weak, action) = (Rc::downgrade(&page), action.clone());
                glib::idle_add_local_once(move || {
                    if let Some(page) = weak.upgrade() {
                        page.propose(Some(action), binds, new);
                    }
                });
                Ok(())
            }),
        );
    }

    /// Why these keys cannot be a shortcut here, if they cannot.
    fn allowed(&self, chord: &str) -> Result<(), String> {
        if let Some(reason) = refusal(chord) {
            return Err(reason);
        }
        if let Some((key, what)) = self.theirs(chord) {
            return Err(format!(
                "user.kdl binds {key} to {what}, and wins over this page."
            ));
        }
        Ok(())
    }

    fn fill(self: &Rc<Self>) {
        let binds = self.binds();
        let user: Vec<(String, String)> = self
            .store
            .user_kdl()
            .binds
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let now = (binds, user.clone());
        if self.shown.borrow().as_ref() == Some(&now) {
            return;
        }
        self.shown.replace(Some(now));
        for (group, row, ..) in self.rows.take() {
            group.remove(&row);
        }
        let mut rows = Vec::new();
        let mut add =
            |group: &adw::PreferencesGroup, row: adw::ActionRow, name: &str, keys: &str| {
                group.add(&row);
                rows.push((
                    group.clone(),
                    row.upcast::<gtk::Widget>(),
                    name.to_owned(),
                    keys.to_owned(),
                ));
            };
        let line = |title: &str, subtitle: &str| {
            let row = adw::ActionRow::new();
            row.set_use_markup(false);
            row.set_title(title);
            row.set_subtitle(subtitle);
            row.set_title_lines(2);
            row
        };
        for shortcut in self.list() {
            let keys = keys_text(&shortcut);
            let mut subtitle = keys.clone();
            if shortcut.keys.iter().any(|key| self.theirs(key).is_some()) {
                subtitle.push_str("\nuser.kdl binds these keys too, and wins");
            }
            let row = line(&shortcut.name, &subtitle);
            row.set_activatable(true);
            row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
            let weak = Rc::downgrade(self);
            let action = shortcut.action.clone();
            row.connect_activated(move |_| {
                if let Some(page) = weak.upgrade() {
                    page.edit(action.clone());
                }
            });
            if let Some((_, group)) = self.groups.iter().find(|(s, _)| *s == shortcut.group) {
                add(group, row, &shortcut.name, &keys);
            }
        }
        if let Some((_, group)) = self.groups.iter().find(|(s, _)| *s == Section::Shell) {
            add(group, line(RESERVED.1, RESERVED.0), RESERVED.1, RESERVED.0);
        }
        for (key, what) in &user {
            add(
                &self.user,
                line(what, &format!("{key}  ·  user.kdl")),
                what,
                key,
            );
        }
        self.rows.replace(rows);
        self.filter();
    }

    fn filter(&self) {
        let query = self.search.text();
        let rows = self.rows.borrow();
        for (_, row, name, keys) in rows.iter() {
            row.set_visible(matches(&query, name, keys));
        }
        for group in self.groups.iter().map(|(_, g)| g).chain([&self.user]) {
            group.set_visible(
                rows.iter()
                    .any(|(known, row, ..)| known == group && row.get_visible()),
            );
        }
    }

    fn edit(self: &Rc<Self>, action: Action) {
        let dialog = adw::Dialog::new();
        dialog.set_content_width(460);
        dialog.set_content_height(560);
        let weak = Rc::downgrade(self);
        dialog.connect_closed(move |_| {
            if let Some(page) = weak.upgrade() {
                page.editor.take();
            }
        });
        self.editor.replace(Some((dialog.clone(), action)));
        self.redraw_editor();
        dialog.present(Some(&self.widget));
    }

    fn redraw_editor(self: &Rc<Self>) {
        let Some((dialog, action)) = self.editor.borrow().clone() else {
            return;
        };
        let Some(shortcut) = self.find(&action) else {
            dialog.close();
            return;
        };
        dialog.set_title(&shortcut.name);
        let body = adw::PreferencesPage::new();
        let group = |title: &str| {
            let group = adw::PreferencesGroup::new();
            group.set_title(title);
            body.add(&group);
            group
        };
        let button = |text: &str, label: String| {
            let button = gtk::Button::with_label(text);
            button.set_valign(gtk::Align::Center);
            crate::bind::named(&button, &label);
            button
        };
        let row_button = |group: &adw::PreferencesGroup, title: &str| {
            let row = adw::ButtonRow::new();
            row.set_title(title);
            group.add(&row);
            row
        };

        let keys = group("Keys");
        if shortcut.keys.is_empty() {
            let row = adw::ActionRow::new();
            row.set_title(&keys_text(&shortcut));
            row.set_use_markup(false);
            keys.add(&row);
        }
        for key in &shortcut.keys {
            let row = adw::ActionRow::new();
            row.set_use_markup(false);
            row.set_title(key);
            if self.theirs(key).is_some() {
                row.set_subtitle("user.kdl binds these too, and wins");
            }
            let change = button("Change", format!("Change {key}"));
            let remove = button("Remove", format!("Remove {key}"));
            let (weak, action, old) = (Rc::downgrade(self), action.clone(), key.clone());
            change.connect_clicked(move |button| {
                if let Some(page) = weak.upgrade() {
                    page.take_keys(button.upcast_ref(), action.clone(), Some(old.clone()));
                }
            });
            let (weak, old) = (Rc::downgrade(self), key.clone());
            remove.connect_clicked(move |_| {
                if let Some(page) = weak.upgrade() {
                    let binds = page.binds();
                    let new = shortcuts::without_key(&binds, &old);
                    page.propose_quietly(&binds, &new);
                }
            });
            // A person's command with no key at all would be forgotten.
            remove.set_sensitive(!shortcut.custom || shortcut.keys.len() > 1);
            row.add_suffix(&change);
            row.add_suffix(&remove);
            keys.add(&row);
        }
        let add = row_button(&keys, "Add a key");
        let (weak, action_) = (Rc::downgrade(self), action.clone());
        add.connect_activated(move |add| {
            if let Some(page) = weak.upgrade() {
                page.take_keys(add.upcast_ref(), action_.clone(), None);
            }
        });

        if shortcut.custom {
            self.command_rows(&group("Command"), &shortcut);
        }

        let more = group("");
        let act = |title: &str, change: Change| {
            let row = row_button(&more, title);
            let (weak, action) = (Rc::downgrade(self), action.clone());
            row.connect_activated(move |_| {
                let Some(page) = weak.upgrade() else { return };
                if let Some(shortcut) = page.find(&action) {
                    change(&page, &page.binds(), &shortcut);
                }
            });
            row
        };
        if !shortcut.custom {
            let row = act(
                "Reset to default",
                Box::new(|page, binds, shortcut| {
                    let new = shortcuts::reset(binds, &page.store.base_binds(), shortcut);
                    page.propose(Some(shortcut.action.clone()), binds.clone(), new);
                }),
            );
            row.set_sensitive(!shortcut.is_default());
        }
        if !shortcut.keys.is_empty() {
            act(
                "Turn off",
                Box::new(|page, binds, shortcut| {
                    page.propose_quietly(binds, &shortcuts::disabled(binds, shortcut));
                }),
            );
        }
        if shortcut.custom && !shortcut.off_keys.is_empty() {
            act(
                "Turn on",
                Box::new(|page, binds, shortcut| {
                    let new = shortcuts::enabled(binds, shortcut);
                    page.propose(Some(shortcut.action.clone()), binds.clone(), new);
                }),
            );
        }
        if shortcut.custom {
            let row = act(
                "Delete",
                Box::new(|page, binds, shortcut| {
                    page.propose_quietly(binds, &shortcuts::removed(binds, shortcut));
                }),
            );
            row.add_css_class("destructive-action");
        }

        let view = adw::ToolbarView::new();
        view.add_top_bar(&adw::HeaderBar::new());
        view.set_content(Some(&body));
        dialog.set_child(Some(&view));
    }

    /// A change that takes nothing from anyone else.
    fn propose_quietly(self: &Rc<Self>, old: &Binds, new: &Binds) {
        if let Err(error) = self.save(old, new) {
            self.tell(&error);
        }
        // Not from inside the row that was activated.
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(page) = weak.upgrade() {
                page.redraw_editor();
            }
        });
    }

    fn command_rows(self: &Rc<Self>, group: &adw::PreferencesGroup, shortcut: &Shortcut) {
        let name = adw::EntryRow::new();
        name.set_title("Name");
        name.set_text(&shortcut.name);
        let command = adw::EntryRow::new();
        command.set_title("Command");
        command.set_text(&shortcut.action.command().unwrap_or_default());
        let shell = shell_row(shortcut.action.in_shell());
        group.add(&name);
        group.add(&command);
        group.add(&shell);
        let save = adw::ButtonRow::new();
        save.set_title("Save name and command");
        group.add(&save);
        let (weak, action) = (Rc::downgrade(self), shortcut.action.clone());
        save.connect_activated(move |_| {
            let Some(page) = weak.upgrade() else { return };
            let Some(shortcut) = page.find(&action) else {
                return;
            };
            let (name, command) = (name.text().trim().to_owned(), command.text().to_string());
            if name.is_empty() || command.trim().is_empty() {
                return page.tell("A command needs a name and something to run.");
            }
            let binds = page.binds();
            let bind = match shortcuts::command_bind(&name, &command, shell.is_active()) {
                Ok(bind) => bind,
                Err(reason) => return page.tell(&reason),
            };
            let new = shortcuts::replaced(&binds, &shortcut, &bind);
            if let Some((_, edited)) = page.editor.borrow_mut().as_mut() {
                *edited = Action::of(&bind);
            }
            page.propose_quietly(&binds, &new);
        });
    }

    /// A new command: its name and line, then its keys.
    fn add_command(self: &Rc<Self>) {
        let dialog = adw::Dialog::new();
        dialog.set_title("New shortcut");
        dialog.set_content_width(460);
        let body = adw::PreferencesPage::new();
        let group = adw::PreferencesGroup::new();
        let name = adw::EntryRow::new();
        name.set_title("Name");
        let command = adw::EntryRow::new();
        command.set_title("Command");
        let shell = shell_row(false);
        group.add(&name);
        group.add(&command);
        group.add(&shell);
        body.add(&group);
        let next = adw::PreferencesGroup::new();
        let why = gtk::Label::new(None);
        why.add_css_class("error");
        why.set_wrap(true);
        why.set_visible(false);
        let keys = adw::ButtonRow::new();
        keys.set_title("Choose the keys");
        next.add(&keys);
        next.add(&why);
        body.add(&next);
        let weak = Rc::downgrade(self);
        let shut = dialog.downgrade();
        keys.connect_activated(move |keys| {
            let Some(page) = weak.upgrade() else { return };
            let (title, line) = (name.text().trim().to_owned(), command.text().to_string());
            if title.is_empty() || line.trim().is_empty() {
                why.set_label("Fill in the name and the command first.");
                why.set_visible(true);
                return;
            }
            let bind = match shortcuts::command_bind(&title, &line, shell.is_active()) {
                Ok(bind) => bind,
                Err(reason) => {
                    why.set_label(&reason);
                    why.set_visible(true);
                    return;
                }
            };
            why.set_visible(false);
            let (weak, shut) = (Rc::downgrade(&page), shut.clone());
            capture(
                keys.upcast_ref(),
                Rc::new(move |chord| {
                    let page = weak.upgrade().ok_or("The window is closing")?;
                    page.allowed(chord)?;
                    let binds = page.binds();
                    let new = shortcuts::added(&binds, chord, bind.clone());
                    let (weak, action, shut) =
                        (Rc::downgrade(&page), Action::of(&bind), shut.clone());
                    glib::idle_add_local_once(move || {
                        if let Some(page) = weak.upgrade() {
                            if let Some(dialog) = shut.upgrade() {
                                dialog.close();
                            }
                            page.propose(Some(action), binds, new);
                        }
                    });
                    Ok(())
                }),
            );
        });
        let view = adw::ToolbarView::new();
        view.add_top_bar(&adw::HeaderBar::new());
        view.set_content(Some(&body));
        dialog.set_child(Some(&view));
        dialog.present(Some(&self.widget));
    }
}

pub fn build(store: &Rc<Store>, written: Rc<dyn Fn()>) -> View {
    let widget = adw::PreferencesPage::new();
    let top = adw::PreferencesGroup::new();
    let search = gtk::SearchEntry::new();
    search.set_placeholder_text(Some("Search by name or key"));
    search.set_height_request(44);
    search.update_property(&[gtk::accessible::Property::Label("Search shortcuts")]);
    top.add(&search);
    widget.add(&top);

    let general = Group::new(store, "", written.clone());
    general.add_all(SETTINGS);
    let add = adw::ButtonRow::new();
    add.set_title("Add a command");
    add.set_start_icon_name(Some("list-add-symbolic"));
    general.widget.add(&add);
    general.widget.set_description(Some(
        "A shortcut needs Mod (the Super key), except for Print and the media keys.",
    ));
    widget.add(&general.widget);

    let groups: Vec<_> = Section::ALL
        .into_iter()
        .map(|section| {
            let group = adw::PreferencesGroup::new();
            group.set_title(section.title());
            widget.add(&group);
            (section, group)
        })
        .collect();
    let user = adw::PreferencesGroup::new();
    user.set_title("From user.kdl");
    user.set_description(Some("Yours, and they win. Not edited here."));
    widget.add(&user);

    let page = Rc::new(Page {
        store: store.clone(),
        written,
        widget: widget.clone(),
        search,
        groups,
        user,
        rows: RefCell::default(),
        shown: RefCell::default(),
        editor: RefCell::default(),
    });
    let weak = Rc::downgrade(&page);
    page.search.connect_search_changed(move |_| {
        if let Some(page) = weak.upgrade() {
            page.filter();
        }
    });
    let weak = Rc::downgrade(&page);
    add.connect_activated(move |_| {
        if let Some(page) = weak.upgrade() {
            page.add_command();
        }
    });
    page.fill();

    let mut view = View::groups(&widget, vec![general]);
    view.also_apply(move || page.fill());
    view
}

#[cfg(test)]
mod tests {
    use super::*;
    use halfling_config::niri::Niri;

    #[test]
    fn a_pressed_key_is_named_as_it_is_engraved() {
        let held = gdk::ModifierType::SUPER_MASK | gdk::ModifierType::SHIFT_MASK;
        assert_eq!(chord_of(gdk::Key::_1, held).unwrap(), "Mod+Shift+1");
        assert_eq!(
            chord_of(gdk::Key::AudioRaiseVolume, gdk::ModifierType::empty()).unwrap(),
            "XF86AudioRaiseVolume"
        );
        assert_eq!(
            chord_of(gdk::Key::Print, gdk::ModifierType::empty()).unwrap(),
            "Print"
        );
        assert_eq!(chord_of(gdk::Key::Super_L, held), None);
        let ctrl = gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::SHIFT_MASK;
        assert!(refusal(&chord_of(gdk::Key::r, ctrl).unwrap()).is_some());
    }

    #[test]
    fn the_search_takes_names_and_keys() {
        assert!(matches("term", "Terminal", "Mod+T"));
        assert!(matches("mod+t", "Terminal", "Mod+T"));
        assert!(matches(
            "column left",
            "Move the column left",
            "Mod+Shift+H"
        ));
        assert!(!matches("files", "Terminal", "Mod+T"));
        assert!(matches("", "x", ""));
    }

    #[test]
    fn only_those_that_lose_are_asked_about() {
        let base = Niri::default().binds;
        let all = shortcuts::list(&base, &base);
        let terminal = all.iter().find(|s| s.name == "Terminal").unwrap();
        let free = shortcuts::with_key(&base, terminal, Some("Mod+T"), "Mod+Alt+T");
        assert!(losers(&base, &free, Some(&terminal.action)).is_empty());
        let taken = shortcuts::with_key(&base, terminal, None, "Mod+Space");
        let lost = losers(&base, &taken, Some(&terminal.action));
        assert_eq!(lost.len(), 1);
        assert!(lost[0].contains("Application launcher"), "{lost:?}");
    }
}
