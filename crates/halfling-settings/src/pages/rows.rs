//! Lists that are remade from what a service says, and the dialogs the
//! service pages share.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use halfling_lockinfo::marker;
use halfling_lockinfo::supervise::Status;
use halfling_screen::prompt::{self, Question};
use halfling_services::Secret;

/// One row of a list, as data, so that a list is only remade when what it
/// shows has changed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Line {
    /// Handed back with the button pressed.
    pub key: String,
    pub icon: &'static str,
    pub title: String,
    pub subtitle: String,
    /// An id and a label. An id of `destructive…` looks it.
    pub buttons: Vec<(&'static str, &'static str)>,
}

impl Line {
    /// Whether a row for `other` only says something else.
    fn same_row(&self, other: &Self) -> bool {
        self.key == other.key
            && self.title == other.title
            && self.buttons == other.buttons
            && self.icon.is_empty() == other.icon.is_empty()
    }
}

/// A row, what it holds that may change, and its buttons by id.
struct Row {
    row: adw::ActionRow,
    icon: Option<gtk::Image>,
    buttons: Vec<(&'static str, gtk::Button)>,
}

type Pressed = Rc<dyn Fn(&str, &'static str)>;

/// A group whose rows come from [`Line`]s. It is hidden while it has none,
/// unless told to stay.
pub struct Lines {
    pub group: adw::PreferencesGroup,
    rows: RefCell<Vec<Row>>,
    shown: RefCell<Option<Vec<Line>>>,
    pressed: Pressed,
    pub keep: bool,
}

impl Lines {
    pub fn new(
        page: &adw::PreferencesPage,
        title: &str,
        keep: bool,
        pressed: impl Fn(&str, &'static str) + 'static,
    ) -> Self {
        let group = adw::PreferencesGroup::new();
        group.set_title(title);
        group.set_visible(keep);
        page.add(&group);
        Self::within(&group, keep, pressed)
    }

    /// The lines go into a group that is there already, after its other rows.
    pub fn within(
        group: &adw::PreferencesGroup,
        keep: bool,
        pressed: impl Fn(&str, &'static str) + 'static,
    ) -> Self {
        Self {
            group: group.clone(),
            rows: RefCell::default(),
            shown: RefCell::default(),
            pressed: Rc::new(pressed),
            keep,
        }
    }

    pub fn show(&self, lines: Vec<Line>) {
        if self.shown.borrow().as_ref() == Some(&lines) {
            return;
        }
        let before = self.shown.replace(None).unwrap_or_default();
        if before.len() == lines.len() && before.iter().zip(&lines).all(|(a, b)| a.same_row(b)) {
            for (row, line) in self.rows.borrow().iter().zip(&lines) {
                row.row.set_subtitle(&line.subtitle);
                if let Some(icon) = &row.icon {
                    icon.set_icon_name(Some(line.icon));
                }
            }
            self.shown.replace(Some(lines));
            return;
        }
        // The keyboard stays with the button it was on.
        let mut focused = None;
        for (row, line) in self.rows.borrow_mut().drain(..).zip(before) {
            if let Some((id, _)) = row.buttons.iter().find(|(_, b)| b.has_focus()) {
                focused = Some((line.key, *id));
            }
            self.group.remove(&row.row);
        }
        for line in &lines {
            let row = adw::ActionRow::new();
            row.set_use_markup(false);
            row.set_title(&line.title);
            row.set_subtitle(&line.subtitle);
            let icon = (!line.icon.is_empty()).then(|| gtk::Image::from_icon_name(line.icon));
            if let Some(icon) = &icon {
                row.add_prefix(icon);
            }
            let mut buttons = Vec::new();
            for &(id, label) in &line.buttons {
                let button = button(label, &format!("{label}: {}", line.title));
                if id.starts_with("destructive") {
                    button.add_css_class("destructive-action");
                }
                let (pressed, key) = (self.pressed.clone(), line.key.clone());
                button.connect_clicked(move |_| {
                    // The press may remake this row: not from inside it.
                    let (pressed, key) = (pressed.clone(), key.clone());
                    gtk::glib::idle_add_local_once(move || pressed(&key, id));
                });
                row.add_suffix(&button);
                buttons.push((id, button));
            }
            self.group.add(&row);
            if let Some((_, button)) = buttons
                .iter()
                .find(|(id, _)| focused.as_ref() == Some(&(line.key.clone(), *id)))
            {
                button.grab_focus();
            }
            self.rows.borrow_mut().push(Row { row, icon, buttons });
        }
        self.group.set_visible(self.keep || !lines.is_empty());
        self.shown.replace(Some(lines));
    }
}

/// A button on a row.
pub fn button(label: &str, name: &str) -> gtk::Button {
    let button = gtk::Button::with_label(label);
    button.set_valign(gtk::Align::Center);
    crate::bind::named(&button, name);
    button
}

/// A row that only says something.
pub fn said(title: &str, subtitle: impl Into<String>) -> Line {
    Line {
        title: title.into(),
        subtitle: subtitle.into(),
        ..Line::default()
    }
}

/// Asks before doing what cannot be undone.
pub fn confirm(
    parent: &impl IsA<gtk::Widget>,
    title: &str,
    body: &str,
    yes: &str,
    then: impl Fn() + 'static,
) {
    let dialog = adw::AlertDialog::new(Some(title), Some(body));
    dialog.add_response("cancel", "Cancel");
    dialog.add_response("yes", yes);
    dialog.set_response_appearance("yes", adw::ResponseAppearance::Destructive);
    dialog.set_close_response("cancel");
    dialog.connect_response(Some("yes"), move |_, _| then());
    dialog.present(Some(parent));
}

/// Whether the person at this window can be asked something now: not with the
/// session locked, and not on a page that is not on screen.
pub fn can_ask(page: &adw::PreferencesPage) -> impl Fn() -> bool + 'static {
    let seen = page.downgrade();
    let files = marker::Files::from_env();
    let niri = marker::niri_instance();
    move || {
        let locked = files
            .as_ref()
            .is_some_and(|files| files.status(&niri) != Status::Unlocked);
        !locked && seen.upgrade().is_some_and(|page| page.is_mapped())
    }
}

/// A dialog with a page of preferences under a header bar.
pub fn sheet(
    parent: &impl IsA<gtk::Widget>,
    title: &str,
    page: &adw::PreferencesPage,
) -> adw::Dialog {
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(page));
    let dialog = adw::Dialog::new();
    dialog.set_title(title);
    dialog.set_content_width(520);
    dialog.set_content_height(600);
    dialog.set_child(Some(&view));
    dialog.present(Some(parent));
    dialog
}

/// A service's question, in a dialog over a page. It stays until the question
/// is gone or another takes its place.
#[derive(Default)]
pub struct Asking(RefCell<Option<Open>>);

struct Open {
    /// With the number of its request.
    question: (u64, Question),
    dialog: adw::Dialog,
    scroll: gtk::ScrolledWindow,
}

impl Asking {
    /// `question` with the number of its request: the same words asked again
    /// are a new question, whose answer goes to the new request.
    pub fn show(
        &self,
        over: &impl IsA<gtk::Widget>,
        question: Option<(u64, Question)>,
        chosen: impl Fn(&'static str, Option<Secret>) + 'static,
    ) {
        if self.0.borrow().as_ref().map(|open| &open.question) == question.as_ref() {
            return;
        }
        let before = self.0.take();
        let Some(question) = question else {
            if let Some(open) = before {
                open.dialog.force_close();
            }
            return;
        };
        let card = prompt::card(&question.1, chosen);
        for set in [
            gtk::Widget::set_margin_top,
            gtk::Widget::set_margin_bottom,
            gtk::Widget::set_margin_start,
            gtk::Widget::set_margin_end,
        ] {
            set(card.upcast_ref(), 18);
        }
        // The same request says something new, as with each digit typed on the
        // other device: its dialog stays.
        if let Some(open) = before {
            if open.question.0 == question.0 {
                open.scroll.set_child(Some(&card));
                self.0.replace(Some(Open { question, ..open }));
                return;
            }
            open.dialog.force_close();
        }
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
        scroll.set_propagate_natural_height(true);
        scroll.set_child(Some(&card));
        let dialog = adw::Dialog::new();
        dialog.set_child(Some(&scroll));
        dialog.set_content_width(420);
        // Only its own buttons close it.
        dialog.set_can_close(false);
        dialog.present(Some(over));
        self.0.replace(Some(Open {
            question,
            dialog,
            scroll,
        }));
    }
}
