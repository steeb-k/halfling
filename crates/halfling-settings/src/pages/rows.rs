//! Lists that are remade from what a service says, and the dialogs the
//! service pages share.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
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

type Pressed = Rc<dyn Fn(&str, &'static str)>;

/// A group whose rows come from [`Line`]s. It is hidden while it has none,
/// unless told to stay.
pub struct Lines {
    pub group: adw::PreferencesGroup,
    rows: RefCell<Vec<adw::ActionRow>>,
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
        Self {
            group,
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
        for row in self.rows.borrow_mut().drain(..) {
            self.group.remove(&row);
        }
        for line in &lines {
            let row = adw::ActionRow::new();
            row.set_use_markup(false);
            row.set_title(&line.title);
            row.set_subtitle(&line.subtitle);
            if !line.icon.is_empty() {
                row.add_prefix(&gtk::Image::from_icon_name(line.icon));
            }
            for &(id, label) in &line.buttons {
                let button = button(label, &format!("{label}: {}", line.title));
                if id.starts_with("destructive") {
                    button.add_css_class("destructive-action");
                }
                let (pressed, key) = (self.pressed.clone(), line.key.clone());
                button.connect_clicked(move |button| {
                    // The press may remake this row: not from inside it.
                    let (pressed, key) = (pressed.clone(), key.clone());
                    let _ = button;
                    gtk::glib::idle_add_local_once(move || pressed(&key, id));
                });
                row.add_suffix(&button);
            }
            self.group.add(&row);
            self.rows.borrow_mut().push(row);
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

/// For Reset on a page that holds nothing of halfling's own.
pub fn nothing_to_reset(over: &impl IsA<gtk::Widget>) -> Box<dyn Fn()> {
    let over = over.clone().upcast::<gtk::Widget>();
    Box::new(move || {
        let dialog = adw::AlertDialog::new(
            Some("Nothing to reset"),
            Some("This page changes what the system keeps, not halfling's settings."),
        );
        dialog.add_response("close", "Close");
        dialog.present(Some(&over));
    })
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
pub struct Asking(RefCell<Option<(Question, adw::Dialog)>>);

impl Asking {
    pub fn show(
        &self,
        over: &impl IsA<gtk::Widget>,
        question: Option<Question>,
        chosen: impl Fn(&'static str, Option<Secret>) + 'static,
    ) {
        if self.0.borrow().as_ref().map(|open| &open.0) == question.as_ref() {
            return;
        }
        if let Some((_, dialog)) = self.0.take() {
            dialog.force_close();
        }
        let Some(question) = question else { return };
        let card = prompt::card(&question, chosen);
        for set in [
            gtk::Widget::set_margin_top,
            gtk::Widget::set_margin_bottom,
            gtk::Widget::set_margin_start,
            gtk::Widget::set_margin_end,
        ] {
            set(card.upcast_ref(), 18);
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
        self.0.replace(Some((question, dialog)));
    }
}
