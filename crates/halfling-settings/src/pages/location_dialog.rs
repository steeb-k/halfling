//! The window that looks for a place. What is typed is searched for once the
//! typing pauses; the list is the answer to the last thing typed only.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use halfling_services::weather::{self, Candidate};

/// The pause after typing before a search is made, in milliseconds.
const PAUSE: u32 = 300;
/// Fewer letters than this find everything.
const LEAST: usize = 2;

/// What the window shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Hint,
    Busy,
    None,
    Offline,
    Results,
}

impl Page {
    fn name(self) -> &'static str {
        match self {
            Self::Hint => "hint",
            Self::Busy => "busy",
            Self::None => "none",
            Self::Offline => "offline",
            Self::Results => "results",
        }
    }
}

/// Whether what is typed is enough to search for, and what is searched for.
fn query(typed: &str) -> Option<&str> {
    let typed = typed.trim();
    (typed.chars().count() >= LEAST).then_some(typed)
}

struct Dialog {
    dialog: adw::Dialog,
    entry: gtk::SearchEntry,
    stack: gtk::Stack,
    list: gtk::ListBox,
    found: RefCell<Vec<Candidate>>,
    /// Counts the searches: the answer to an earlier one is dropped.
    turn: Cell<u64>,
    /// What the list is the answer to.
    shown: RefCell<String>,
    picked: Box<dyn Fn(Candidate)>,
}

fn status(icon: &str, title: &str, description: &str) -> adw::StatusPage {
    let page = adw::StatusPage::new();
    page.set_icon_name(Some(icon));
    page.set_title(title);
    page.set_description(Some(description));
    page.set_vexpand(true);
    page.add_css_class("compact");
    page
}

/// Opens the window over `parent`. `picked` is called with the place chosen,
/// and the window closes.
pub fn open(parent: &impl IsA<gtk::Widget>, picked: impl Fn(Candidate) + 'static) {
    let dialog = adw::Dialog::new();
    dialog.set_title("Set Location");
    dialog.set_content_width(420);
    dialog.set_content_height(460);
    let entry = gtk::SearchEntry::new();
    entry.set_search_delay(PAUSE);
    entry.set_placeholder_text(Some("Search for a city"));
    entry.set_hexpand(true);
    crate::bind::named(&entry, "Search for a city");

    let stack = gtk::Stack::new();
    stack.add_named(
        &status(
            "find-location-symbolic",
            "Find Your City",
            "Type its name to look for it.",
        ),
        Some(Page::Hint.name()),
    );
    let busy = gtk::Box::new(gtk::Orientation::Vertical, 12);
    busy.set_valign(gtk::Align::Center);
    let spinner = gtk::Spinner::new();
    spinner.set_spinning(true);
    spinner.set_size_request(32, 32);
    busy.append(&spinner);
    let searching = gtk::Label::new(Some("Searching\u{2026}"));
    searching.add_css_class("dim-label");
    busy.append(&searching);
    stack.add_named(&busy, Some(Page::Busy.name()));
    stack.add_named(
        &status(
            "system-search-symbolic",
            "No Places Found",
            "Try another spelling.",
        ),
        Some(Page::None.name()),
    );
    stack.add_named(
        &status(
            "network-offline-symbolic",
            "Cannot Search",
            "Check that this computer is online, and try again.",
        ),
        Some(Page::Offline.name()),
    );
    let list = gtk::ListBox::new();
    list.add_css_class("boxed-list");
    list.set_selection_mode(gtk::SelectionMode::Browse);
    list.set_margin_bottom(12);
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
    scroll.set_child(Some(&list));
    stack.add_named(&scroll, Some(Page::Results.name()));
    stack.set_vexpand(true);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.set_margin_top(12);
    content.set_margin_bottom(0);
    content.set_margin_start(12);
    content.set_margin_end(12);
    content.append(&entry);
    content.append(&stack);
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(&content));
    dialog.set_child(Some(&view));
    dialog.set_focus(Some(&entry));

    let this = Rc::new(Dialog {
        dialog: dialog.clone(),
        entry: entry.clone(),
        stack,
        list: list.clone(),
        found: RefCell::default(),
        turn: Cell::new(0),
        shown: RefCell::default(),
        picked: Box::new(picked),
    });
    let weak = Rc::downgrade(&this);
    entry.connect_search_changed(move |_| {
        if let Some(this) = weak.upgrade() {
            this.search();
        }
    });
    let weak = Rc::downgrade(&this);
    entry.connect_activate(move |_| {
        if let Some(this) = weak.upgrade() {
            this.enter();
        }
    });
    let weak = Rc::downgrade(&this);
    entry.connect_next_match(move |_| {
        if let Some(this) = weak.upgrade() {
            this.step(1);
        }
    });
    let weak = Rc::downgrade(&this);
    entry.connect_previous_match(move |_| {
        if let Some(this) = weak.upgrade() {
            this.step(-1);
        }
    });
    let weak = Rc::downgrade(&this);
    entry.connect_stop_search(move |_| {
        if let Some(this) = weak.upgrade() {
            this.dialog.close();
        }
    });
    let weak = Rc::downgrade(&this);
    list.connect_row_activated(move |_, row| {
        if let Some(this) = weak.upgrade() {
            this.pick(usize::try_from(row.index()).ok());
        }
    });
    // Kept alive while it is open, and let go of when it closes.
    let keep = RefCell::new(Some(this));
    dialog.connect_closed(move |_| {
        keep.take();
    });
    dialog.present(Some(parent));
}

impl Dialog {
    fn show(&self, page: Page) {
        self.stack.set_visible_child_name(page.name());
    }

    fn search(self: &Rc<Self>) {
        let typed = self.entry.text();
        self.turn.set(self.turn.get() + 1);
        let Some(text) = query(&typed) else {
            self.show(Page::Hint);
            self.found.borrow_mut().clear();
            self.shown.replace(String::new());
            return;
        };
        let text = text.to_owned();
        self.show(Page::Busy);
        let (weak, turn) = (Rc::downgrade(self), self.turn.get());
        let asked = text.clone();
        weather::search(&text, move |answer| {
            let Some(this) = weak.upgrade().filter(|this| this.turn.get() == turn) else {
                return;
            };
            match answer {
                Ok(found) if found.is_empty() => this.show(Page::None),
                Ok(found) => {
                    this.shown.replace(asked);
                    this.offer(found);
                }
                Err(error) => {
                    log::warn!("cannot look for a city: {error}");
                    this.show(Page::Offline);
                }
            }
        });
    }

    fn offer(&self, found: Vec<Candidate>) {
        self.list.remove_all();
        for candidate in &found {
            let row = adw::ActionRow::new();
            row.set_title(&gtk::glib::markup_escape_text(&candidate.place.name));
            row.set_subtitle(&gtk::glib::markup_escape_text(&candidate.within));
            row.set_activatable(true);
            self.list.append(&row);
        }
        self.found.replace(found);
        if let Some(first) = self.list.row_at_index(0) {
            self.list.select_row(Some(&first));
        }
        self.show(Page::Results);
    }

    /// Moves the choice, for the arrow keys typed in the entry.
    fn step(&self, by: i32) {
        if self.stack.visible_child_name().as_deref() != Some(Page::Results.name()) {
            return;
        }
        let at = self.list.selected_row().map_or(-1, |row| row.index());
        let last = i32::try_from(self.found.borrow().len()).unwrap_or(i32::MAX) - 1;
        if let Some(row) = self.list.row_at_index((at + by).clamp(0, last)) {
            self.list.select_row(Some(&row));
        }
    }

    /// Enter: chooses what is chosen; or, if typing has not been searched for
    /// yet, searches now.
    fn enter(self: &Rc<Self>) {
        let typed = self.entry.text();
        let Some(text) = query(&typed) else { return };
        if *self.shown.borrow() != text {
            self.search();
            return;
        }
        let at = self
            .list
            .selected_row()
            .and_then(|row| usize::try_from(row.index()).ok());
        self.pick(at);
    }

    fn pick(&self, at: Option<usize>) {
        let candidate = at.and_then(|at| self.found.borrow().get(at).cloned());
        if let Some(candidate) = candidate {
            (self.picked)(candidate);
            self.dialog.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_search_needs_two_letters() {
        assert_eq!(query(""), None);
        assert_eq!(query(" d "), None);
        assert_eq!(query("de"), Some("de"));
        assert_eq!(query("  Denver "), Some("Denver"));
        // Letters, not bytes.
        assert_eq!(query("\u{5317}\u{4eac}"), Some("\u{5317}\u{4eac}"));
    }
}
