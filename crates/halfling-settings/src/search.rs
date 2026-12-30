//! Search: over the names of the pages and the title and subtitle of every
//! row on them, from the top of the sidebar.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::glib;
use halfling_ipc::SettingsPage;

use crate::pages::{shortcuts, title};

/// The most listed; more says nothing.
const MOST: usize = 40;

/// Something to be found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub page: SettingsPage,
    /// Empty for the page itself.
    pub title: String,
    pub subtitle: String,
}

/// The entries with every word of the query in their page, title or subtitle,
/// those that have it in the name first. In the order given otherwise.
pub fn matching(entries: &[Entry], query: &str) -> Vec<usize> {
    if query.trim().is_empty() {
        return Vec::new();
    }
    let mut found: Vec<(u8, usize)> = entries
        .iter()
        .enumerate()
        .filter_map(|(at, entry)| {
            let name = if entry.title.is_empty() {
                title(entry.page).0
            } else {
                &entry.title
            };
            let rank = if shortcuts::matches(query, name, "") {
                0
            } else if shortcuts::matches(query, name, &entry.subtitle) {
                1
            } else if !entry.title.is_empty()
                && shortcuts::matches(query, title(entry.page).0, name)
            {
                2
            } else {
                return None;
            };
            Some((rank, at))
        })
        .collect();
    found.sort();
    found.into_iter().map(|(_, at)| at).take(MOST).collect()
}

/// A row on a page, and what it says.
pub struct Found {
    pub page: SettingsPage,
    row: Option<glib::WeakRef<adw::PreferencesRow>>,
}

impl Found {
    /// Scrolls to the row and marks it for a moment.
    pub fn highlight(&self) {
        let Some(row) = self.row.clone() else { return };
        // Once the page has been laid out.
        glib::timeout_add_local_once(Duration::from_millis(150), move || {
            let Some(row) = row.upgrade() else { return };
            if !row.grab_focus() {
                row.child_focus(gtk::DirectionType::TabForward);
            }
            row.add_css_class("found");
            let row = row.downgrade();
            glib::timeout_add_local_once(Duration::from_millis(2000), move || {
                if let Some(row) = row.upgrade() {
                    row.remove_css_class("found");
                }
            });
        });
    }
}

/// The rows below `widget` that are shown.
fn rows(widget: &gtk::Widget, found: &mut Vec<adw::PreferencesRow>) {
    if !widget.get_visible() {
        return;
    }
    if let Some(row) = widget.downcast_ref::<adw::PreferencesRow>() {
        found.push(row.clone());
    }
    let children = std::iter::successors(widget.first_child(), WidgetExt::next_sibling);
    for child in children {
        rows(&child, found);
    }
}

fn subtitle_of(row: &adw::PreferencesRow) -> String {
    if let Some(row) = row.downcast_ref::<adw::ActionRow>() {
        row.subtitle().map(Into::into).unwrap_or_default()
    } else if let Some(row) = row.downcast_ref::<adw::ExpanderRow>() {
        row.subtitle().into()
    } else if row.is::<adw::EntryRow>() {
        row.tooltip_text().map(Into::into).unwrap_or_default()
    } else {
        String::new()
    }
}

pub enum Event {
    Changed,
    Chosen(usize),
}

pub struct Search {
    pub entry: gtk::SearchEntry,
    /// The list of pages, or what was found.
    pub widget: gtk::Stack,
    results: gtk::ListBox,
    found: Rc<RefCell<Vec<Found>>>,
}

impl Search {
    pub fn new(pages: &gtk::ListBox) -> Self {
        let entry = gtk::SearchEntry::new();
        entry.set_placeholder_text(Some("Search"));
        entry.set_height_request(44);
        entry.set_margin_start(8);
        entry.set_margin_end(8);
        entry.set_margin_bottom(6);
        entry.update_property(&[gtk::accessible::Property::Label("Search settings")]);
        let results = gtk::ListBox::new();
        results.add_css_class("navigation-sidebar");
        results.update_property(&[gtk::accessible::Property::Label("Search results")]);
        let nothing = gtk::Label::new(Some("Nothing found"));
        nothing.add_css_class("dim-label");
        nothing.set_margin_top(24);
        results.set_placeholder(Some(&nothing));
        let widget = gtk::Stack::new();
        for (name, list) in [("pages", pages), ("results", &results)] {
            let scrolled = gtk::ScrolledWindow::new();
            scrolled.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
            scrolled.set_child(Some(list));
            widget.add_named(&scrolled, Some(name));
        }
        Self {
            entry,
            widget,
            results,
            found: Rc::default(),
        }
    }

    pub fn connect(&self, event: impl Fn(Event) + 'static) {
        let event = Rc::new(event);
        let send = event.clone();
        self.entry
            .connect_search_changed(move |_| send(Event::Changed));
        let send = event.clone();
        self.results
            .connect_row_activated(move |_, row| send(Event::Chosen(row.index() as usize)));
        // Enter takes the first of what the words find now: the list follows
        // the typing a moment later.
        let send = event.clone();
        self.entry.connect_activate(move |_| {
            send(Event::Changed);
            send(Event::Chosen(0));
        });
        self.entry.connect_stop_search(|entry| entry.set_text(""));
    }

    pub fn start(&self, typed: Option<char>) {
        self.entry.grab_focus();
        if let Some(c) = typed {
            let mut text = self.entry.text().to_string();
            text.push(c);
            self.entry.set_text(&text);
        }
        self.entry.set_position(-1);
    }

    pub fn is_searching(&self) -> bool {
        !self.entry.text().trim().is_empty()
    }

    /// Lists what the words find on these pages, given in the order of
    /// `SettingsPage::ALL`.
    pub fn fill<'a>(&self, pages: impl Iterator<Item = Option<&'a gtk::Widget>>) {
        while let Some(row) = self.results.first_child().and_downcast::<gtk::ListBoxRow>() {
            self.results.remove(&row);
        }
        self.found.borrow_mut().clear();
        if !self.is_searching() {
            self.widget.set_visible_child_name("pages");
            return;
        }
        let mut entries = Vec::new();
        let mut widgets = Vec::new();
        for (page, widget) in SettingsPage::ALL.into_iter().zip(pages) {
            entries.push(Entry {
                page,
                title: String::new(),
                subtitle: String::new(),
            });
            widgets.push(None);
            let mut shown = Vec::new();
            if let Some(widget) = widget {
                // The page itself may be the hidden child of the stack.
                let children = std::iter::successors(widget.first_child(), WidgetExt::next_sibling);
                for child in children {
                    rows(&child, &mut shown);
                }
            }
            for row in shown {
                let title: String = row.title().into();
                if title.is_empty() {
                    continue;
                }
                entries.push(Entry {
                    page,
                    title,
                    subtitle: subtitle_of(&row),
                });
                widgets.push(Some(row.downgrade()));
            }
        }
        for at in matching(&entries, &self.entry.text()) {
            let entry = &entries[at];
            let row = adw::ActionRow::new();
            row.set_use_markup(false);
            row.set_activatable(true);
            let page = title(entry.page).0;
            if entry.title.is_empty() {
                row.set_title(page);
            } else {
                row.set_title(&entry.title);
                row.set_subtitle(page);
            }
            self.results.append(&row);
            self.found.borrow_mut().push(Found {
                page: entry.page,
                row: widgets[at].clone(),
            });
        }
        self.widget.set_visible_child_name("results");
    }

    pub fn found(&self, at: usize) -> Option<Found> {
        self.found.borrow().get(at).map(|found| Found {
            page: found.page,
            row: found.row.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(page: SettingsPage, title: &str, subtitle: &str) -> Entry {
        Entry {
            page,
            title: title.into(),
            subtitle: subtitle.into(),
        }
    }

    #[test]
    fn titles_subtitles_and_pages_are_searched() {
        let entries = [
            entry(SettingsPage::Sound, "", ""),
            entry(SettingsPage::Windows, "Gaps", "Space around windows"),
            entry(SettingsPage::Bar, "Size", "Thickness in logical pixels"),
            entry(SettingsPage::Windows, "Space at the left", ""),
        ];
        assert_eq!(matching(&entries, "gaps"), [1]);
        // In the name before in the subtitle.
        assert_eq!(matching(&entries, "space"), [3, 1]);
        assert_eq!(matching(&entries, "PIXELS thick"), [2]);
        assert_eq!(matching(&entries, "sound"), [0]);
        assert_eq!(matching(&entries, "layout gaps"), [1]);
        assert_eq!(matching(&entries, "  "), [0usize; 0]);
        assert_eq!(matching(&entries, "zebra"), [0usize; 0]);
    }

    #[test]
    fn a_long_list_is_cut() {
        let many: Vec<_> = (0..500)
            .map(|at| entry(SettingsPage::Bar, &format!("Row {at}"), ""))
            .collect();
        assert_eq!(matching(&many, "row").len(), MOST);
        assert!(matching(&many, &"x".repeat(100_000)).is_empty());
    }
}
