//! One `[[gestures.apps]]` entry in a dialog, and the capture of a key chord.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, glib};
use halfling_config::gestures::{DISTANCE_RANGE, GestureApp, SwipeAction, Trigger, parse_chord};
use halfling_config::rules::{TextKind, TextMatch};

use crate::bind::spin_row;

/// Chords apps commonly have something for, a tap away.
const COMMON: &[(&str, &str)] = &[
    ("Ctrl+Page_Down", "Next tab"),
    ("Ctrl+Page_Up", "Previous tab"),
    ("Ctrl+Tab", "Next or recent tab"),
    ("Ctrl+Shift+Tab", "Previous tab, the other way"),
    ("Alt+Left", "Back"),
    ("Alt+Right", "Forward"),
    ("Ctrl+t", "New tab"),
    ("Ctrl+w", "Close tab"),
];

/// Why a chord cannot be used, if it cannot.
pub type Refuse = Rc<dyn Fn(&str) -> Option<String>>;

/// The chord for a key pressed with `held`, or nothing while only modifiers
/// are down.
fn chord_of(key: gdk::Key, held: gdk::ModifierType) -> Option<String> {
    // Shift turns Tab into another symbol.
    let name = match key.to_lower().name()?.as_str() {
        "ISO_Left_Tab" => "Tab".to_owned(),
        other => other.to_owned(),
    };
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
        (gdk::ModifierType::CONTROL_MASK, "Ctrl+"),
        (gdk::ModifierType::SHIFT_MASK, "Shift+"),
        (gdk::ModifierType::ALT_MASK, "Alt+"),
        (gdk::ModifierType::SUPER_MASK, "Super+"),
    ] {
        if held.contains(mask) {
            chord.push_str(modifier);
        }
    }
    chord.push_str(&name);
    parse_chord(&chord).ok()
}

/// Asks for a chord, by pressing it or from the common ones.
fn capture(parent: &impl IsA<gtk::Widget>, refuse: Refuse, chosen: Rc<dyn Fn(String)>) {
    let dialog = adw::Dialog::new();
    dialog.set_title("Keys to Send");
    dialog.set_content_width(420);
    dialog.set_content_height(560);

    let body = gtk::Box::new(gtk::Orientation::Vertical, 12);
    body.set_margin_top(12);
    body.set_margin_bottom(18);
    body.set_margin_start(12);
    body.set_margin_end(12);
    let press = gtk::Label::new(Some("Press the keys…"));
    press.add_css_class("title-2");
    press.set_wrap(true);
    let why = gtk::Label::new(None);
    why.add_css_class("error");
    why.set_wrap(true);
    why.set_visible(false);
    let list = gtk::ListBox::new();
    list.add_css_class("boxed-list");
    list.set_selection_mode(gtk::SelectionMode::None);
    body.append(&press);
    body.append(&why);
    body.append(&list);

    let take: Rc<dyn Fn(String)> = Rc::new({
        let (dialog, why) = (dialog.downgrade(), why.clone());
        move |chord: String| match refuse(&chord) {
            Some(reason) => {
                why.set_label(&format!("{chord} cannot be used: {reason}"));
                why.set_visible(true);
            }
            None => {
                chosen(chord);
                if let Some(dialog) = dialog.upgrade() {
                    dialog.close();
                }
            }
        }
    });
    for &(chord, what) in COMMON {
        let row = adw::ActionRow::new();
        row.set_title(chord);
        row.set_subtitle(what);
        row.set_activatable(true);
        let take = take.clone();
        row.connect_activated(move |_| take(chord.to_owned()));
        list.append(&row);
    }

    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(move |_, key, _, held| {
        // Escape alone closes the dialog, also with Caps Lock on.
        let held = held - gdk::ModifierType::LOCK_MASK;
        if key == gdk::Key::Escape && held.is_empty() {
            return glib::Propagation::Proceed;
        }
        match chord_of(key, held) {
            Some(chord) => {
                take(chord);
                glib::Propagation::Stop
            }
            None => glib::Propagation::Proceed,
        }
    });
    dialog.add_controller(keys);

    let scrolled = gtk::ScrolledWindow::new();
    scrolled.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scrolled.set_child(Some(&body));
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(&scrolled));
    dialog.set_child(Some(&view));
    dialog.present(Some(parent));

    // So that niri's own binds arrive here, to be refused, and do not run.
    let toplevel = parent
        .native()
        .and_then(|native| native.surface())
        .and_downcast::<gdk::Toplevel>();
    if let Some(toplevel) = toplevel {
        toplevel.inhibit_system_shortcuts(None::<&gdk::Event>);
        dialog.connect_closed(move |_| toplevel.restore_system_shortcuts());
    }
}

/// The rows for one side.
struct Side {
    what: adw::ComboRow,
    chord: Rc<RefCell<String>>,
}

const WHAT: [&str; 3] = ["The app's own swipe", "Nothing", "Send keys"];

impl Side {
    fn new(
        group: &adw::PreferencesGroup,
        title: &str,
        action: &SwipeAction,
        dialog: &adw::Dialog,
        refuse: &Refuse,
    ) -> Self {
        let what = adw::ComboRow::new();
        what.set_title(title);
        what.set_model(Some(&gtk::StringList::new(&WHAT)));
        let chord = match action {
            SwipeAction::Keys(chord) => chord.clone(),
            _ => String::new(),
        };
        let keys = adw::ActionRow::new();
        keys.set_use_markup(false);
        let button = gtk::Button::with_label("Press the Keys…");
        button.set_valign(gtk::Align::Center);
        button.set_height_request(40);
        keys.add_suffix(&button);
        keys.set_activatable_widget(Some(&button));
        let shown = |keys: &adw::ActionRow, chord: &str| {
            keys.set_title(if chord.is_empty() {
                "No keys yet"
            } else {
                chord
            });
        };
        shown(&keys, &chord);
        let chord = Rc::new(RefCell::new(chord));
        {
            let (dialog, refuse) = (dialog.downgrade(), refuse.clone());
            let (chord, keys) = (chord.clone(), keys.downgrade());
            button.connect_clicked(move |_| {
                let Some(dialog) = dialog.upgrade() else {
                    return;
                };
                let (chord, keys) = (chord.clone(), keys.clone());
                capture(
                    &dialog,
                    refuse.clone(),
                    Rc::new(move |new: String| {
                        if let Some(keys) = keys.upgrade() {
                            shown(&keys, &new);
                        }
                        chord.replace(new);
                    }),
                );
            });
        }
        what.set_selected(match action {
            SwipeAction::Forward => 0,
            SwipeAction::Nothing => 1,
            SwipeAction::Keys(_) => 2,
        });
        keys.set_visible(what.selected() == 2);
        let row = keys.downgrade();
        what.connect_selected_notify(move |what| {
            if let Some(row) = row.upgrade() {
                row.set_visible(what.selected() == 2);
            }
        });
        group.add(&what);
        group.add(&keys);
        Self { what, chord }
    }

    fn action(&self) -> Result<SwipeAction, String> {
        match self.what.selected() {
            0 => Ok(SwipeAction::Forward),
            1 => Ok(SwipeAction::Nothing),
            _ if self.chord.borrow().is_empty() => {
                Err(format!("{}: choose the keys to send", self.what.title()))
            }
            _ => SwipeAction::parse(&self.chord.borrow()),
        }
    }
}

pub struct Editor {
    pub dialog: adw::Dialog,
    error: adw::Banner,
    apply: gtk::Button,
}

impl Editor {
    /// `general` is the distance an entry without its own has. `applied` gets
    /// the entry and closes the dialog, or has it say why not.
    pub fn new(
        heading: &str,
        app: GestureApp,
        general: u32,
        refuse: Refuse,
        applied: impl Fn(&Rc<Editor>, GestureApp) + 'static,
    ) -> Rc<Self> {
        let dialog = adw::Dialog::new();
        dialog.set_title(heading);
        dialog.set_content_width(520);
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

        let body = adw::PreferencesPage::new();
        let group = |title: &str, description: &str| {
            let group = adw::PreferencesGroup::new();
            group.set_title(title);
            group.set_description((!description.is_empty()).then_some(description));
            body.add(&group);
            group
        };

        let naming = group("", "");
        let name = adw::EntryRow::new();
        name.set_title("Name");
        name.set_text(&app.name);
        naming.add(&name);

        let matching = group("Which App", "Leave the text empty for every app.");
        let kind = adw::ComboRow::new();
        kind.set_title("App ID");
        let labels: Vec<&str> = TextKind::ALL.iter().map(|k| k.label()).collect();
        kind.set_model(Some(&gtk::StringList::new(&labels)));
        let at = app
            .app_id
            .as_ref()
            .and_then(|id| TextKind::ALL.iter().position(|k| *k == id.kind));
        kind.set_selected(at.unwrap_or(0) as u32);
        let text = adw::EntryRow::new();
        text.set_title("Text");
        if let Some(id) = &app.app_id {
            text.set_text(&id.text);
        }
        matching.add(&kind);
        matching.add(&text);

        let swipes = group(
            "Swipes",
            "With natural scrolling, left and right are the way the fingers move.",
        );
        let left = Side::new(&swipes, "Swipe Left", &app.left, &dialog, &refuse);
        let right = Side::new(&swipes, "Swipe Right", &app.right, &dialog, &refuse);

        let timing = group("How Often", "");
        let repeat = adw::SwitchRow::new();
        repeat.set_title("Repeat");
        repeat.set_subtitle("Trigger again the further the fingers go");
        repeat.set_active(app.trigger == Trigger::Repeat);
        timing.add(&repeat);
        let (min, max) = (*DISTANCE_RANGE.start(), *DISTANCE_RANGE.end());
        let number = |title: &str, value: u32| {
            let row = spin_row(min.into(), max.into());
            row.set_title(title);
            row.adjustment().set_step_increment(10.0);
            row.set_value(value.into());
            timing.add(&row);
            row
        };
        let every = number("Repeat Every", app.repeat_distance);
        let distance = number("First Trigger After", app.distance.unwrap_or(general));
        repeat
            .bind_property("active", &every, "visible")
            .sync_create()
            .build();

        let view = adw::ToolbarView::new();
        view.add_top_bar(&header);
        view.add_top_bar(&error);
        view.set_content(Some(&body));
        dialog.set_child(Some(&view));

        let editor = Rc::new(Self {
            dialog,
            error,
            apply: apply.clone(),
        });
        let dialog = editor.dialog.downgrade();
        cancel.connect_clicked(move |_| {
            if let Some(dialog) = dialog.upgrade() {
                dialog.close();
            }
        });
        // The open dialog holds the editor, and lets go when it closes.
        let kept = RefCell::new(Some(editor.clone()));
        editor.dialog.connect_closed(move |_| {
            kept.take();
        });
        let weak = Rc::downgrade(&editor);
        apply.connect_clicked(move |_| {
            let Some(held) = weak.upgrade() else { return };
            let written = text.text().to_string();
            let app_id = (!written.is_empty()).then(|| {
                let kind = TextKind::ALL[(kind.selected() as usize).min(3)];
                TextMatch::new(kind, written)
            });
            let sides = left.action().and_then(|l| Ok((l, right.action()?)));
            let (left, right) = match sides {
                Ok(sides) => sides,
                Err(why) => return held.refuse(&why),
            };
            // A chord written by hand has not been looked at yet.
            for action in [&left, &right] {
                if let SwipeAction::Keys(chord) = action
                    && let Some(why) = refuse(chord)
                {
                    return held.refuse(&format!("{chord} cannot be used: {why}"));
                }
            }
            let first = distance.value().round() as u32;
            let new = GestureApp {
                name: name.text().trim().to_owned(),
                enabled: app.enabled,
                app_id,
                left,
                right,
                trigger: if repeat.is_active() {
                    Trigger::Repeat
                } else {
                    Trigger::Once
                },
                distance: (app.distance.is_some() || first != general).then_some(first),
                repeat_distance: every.value().round() as u32,
            };
            held.apply.set_sensitive(false);
            applied(&held, new);
        });
        editor
    }

    /// Says why the entry was not saved.
    pub fn refuse(&self, why: &str) {
        self.apply.set_sensitive(true);
        self.error.set_title(why);
        self.error.set_revealed(true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pressed_key_becomes_a_chord() {
        let ctrl = gdk::ModifierType::CONTROL_MASK;
        let both = ctrl | gdk::ModifierType::SHIFT_MASK;
        assert_eq!(
            chord_of(gdk::Key::Page_Down, ctrl).unwrap(),
            "Ctrl+Page_Down"
        );
        assert_eq!(
            chord_of(gdk::Key::ISO_Left_Tab, both).unwrap(),
            "Ctrl+Shift+Tab"
        );
        assert_eq!(chord_of(gdk::Key::T, both).unwrap(), "Ctrl+Shift+t");
        assert_eq!(chord_of(gdk::Key::Control_L, ctrl), None);
        for (chord, _) in COMMON {
            assert_eq!(parse_chord(chord).unwrap(), *chord);
        }
    }
}
