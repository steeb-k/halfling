//! Search: narrows the sidebar down to the pages that have to do with what is
//! typed. It never lists anything that is not there without it.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::glib;
use halfling_ipc::SettingsPage;

use crate::pages::title;

/// Marks a page that has the words in its name.
const NAMED: &str = "named";

/// What a page is also looked for by, besides its name and its settings.
fn related(page: SettingsPage) -> &'static str {
    match page {
        SettingsPage::Displays => "monitor screen resolution scale rotation refresh rate hdmi",
        SettingsPage::Appearance => "theme dark light color font transparency",
        SettingsPage::Wallpaper => "background desktop picture image blur",
        SettingsPage::Bar => "panel taskbar clock time date tray",
        SettingsPage::Windows => "gaps border focus columns tiling animations",
        SettingsPage::Rules => "floating opacity applications",
        SettingsPage::Shortcuts => "keyboard keys keybinds hotkeys bindings",
        SettingsPage::Launcher => "applications apps menu",
        SettingsPage::Notifications => "popups alerts do not disturb",
        SettingsPage::Clipboard => "copy paste history",
        SettingsPage::Capture => "screenshot screencast recording video",
        SettingsPage::Terminal => "console shell command dropdown",
        SettingsPage::Keyboard => "layout language typing repeat caps lock",
        SettingsPage::Gestures => "trackpad swipe fingers tap scrolling",
        SettingsPage::Mouse => "cursor speed acceleration scrolling",
        SettingsPage::Sound => "audio volume speakers microphone output input",
        SettingsPage::Idle => "suspend timeout power",
        SettingsPage::Lock => "password fingerprint face security",
        SettingsPage::Login => "greeter users password",
        SettingsPage::Network => {
            "wifi wi-fi wireless internet ethernet wired vpn wireguard hotspot airplane metered"
        }
        SettingsPage::Bluetooth => "wireless devices pairing headphones",
        SettingsPage::Power => "battery energy performance saver charge",
        SettingsPage::About => "version system information",
    }
}

/// Whether the rows of a page are mostly not settings but things of the
/// user's: every shortcut, every network in reach. Their names keep no page
/// listed.
fn lists_things(page: SettingsPage) -> bool {
    matches!(
        page,
        SettingsPage::Shortcuts
            | SettingsPage::Rules
            | SettingsPage::Network
            | SettingsPage::Bluetooth
    )
}

/// Whether what the rows of a page are called matters to the search.
pub fn needs_rows(page: SettingsPage) -> bool {
    !lists_things(page)
}

fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(Into::into)
        .collect()
}

/// Whether a word of the text starts with this.
fn has(text: &str, start: &str) -> bool {
    words(text).iter().any(|word| word.starts_with(start))
}

/// Whether the name of the page has all of the query.
fn named(page: SettingsPage, query: &[String]) -> bool {
    !query.is_empty() && query.iter().all(|word| has(title(page).0, word))
}

/// Whether the page has to do with the query: every word is in its name, in
/// what it is also called, or in the name of one and the same setting.
fn listed(page: SettingsPage, rows: &[String], query: &[String]) -> bool {
    let rest: Vec<_> = query
        .iter()
        .filter(|word| !has(title(page).0, word) && !has(related(page), word))
        .collect();
    rest.is_empty()
        || rows
            .iter()
            .any(|row| rest.iter().all(|word| has(row, word)))
}

/// The setting that the query is about, if it is not the page as a whole.
fn meant(page: SettingsPage, rows: &[String], query: &[String]) -> Option<usize> {
    let rest: Vec<_> = query
        .iter()
        .filter(|word| !has(title(page).0, word))
        .collect();
    if rest.is_empty() {
        return None;
    }
    rows.iter()
        .position(|row| rest.iter().all(|word| has(row, word)))
}

/// Scrolls to the row and marks it for a moment.
fn mark(row: &adw::PreferencesRow) {
    let around = row
        .parent()
        .and_then(|parent| parent.ancestor(adw::ExpanderRow::static_type()));
    if let Some(group) = around.and_downcast::<adw::ExpanderRow>() {
        group.set_expanded(true);
    }
    let row = row.downgrade();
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

/// The rows of a page, and what they are called.
fn rows_of(page: &gtk::Widget) -> (Vec<adw::PreferencesRow>, Vec<String>) {
    let mut found = Vec::new();
    // The page itself may be the hidden child of the stack.
    for child in std::iter::successors(page.first_child(), WidgetExt::next_sibling) {
        rows(&child, &mut found);
    }
    let names = found.iter().map(|row| row.title().into()).collect();
    (found, names)
}

pub enum Event {
    Changed,
    /// Enter: the page that fits best is wanted.
    Entered,
}

pub struct Search {
    pub entry: gtk::SearchEntry,
    /// The list of pages, to be scrolled.
    pub widget: gtk::ScrolledWindow,
    pages: gtk::ListBox,
    /// Which pages are listed, in the order of `SettingsPage::ALL`.
    shown: Rc<RefCell<Vec<bool>>>,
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
        let nothing = gtk::Label::new(Some("No matches"));
        nothing.add_css_class("dim-label");
        nothing.set_margin_top(24);
        nothing.set_valign(gtk::Align::Start);
        pages.set_placeholder(Some(&nothing));
        let shown = Rc::new(RefCell::new(vec![true; SettingsPage::ALL.len()]));
        let listed = shown.clone();
        pages.set_filter_func(move |row| {
            let listed = listed.borrow();
            listed.get(row.index() as usize).copied().unwrap_or(true)
        });
        let widget = gtk::ScrolledWindow::new();
        widget.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        widget.set_child(Some(pages));
        Self {
            entry,
            widget,
            pages: pages.clone(),
            shown,
        }
    }

    pub fn connect(&self, event: impl Fn(Event) + 'static) {
        let event = Rc::new(event);
        let send = event.clone();
        self.entry
            .connect_search_changed(move |_| send(Event::Changed));
        // The list follows the typing a moment later; Enter goes by what is
        // typed now.
        self.entry.connect_activate(move |_| {
            event(Event::Changed);
            event(Event::Entered);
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

    /// Lists every page again.
    pub fn clear(&self) {
        self.entry.set_text("");
        // Now, rather than when the entry says so.
        self.narrow(std::iter::repeat(None));
    }

    fn query(&self) -> Vec<String> {
        words(&self.entry.text())
    }

    pub fn is_searching(&self) -> bool {
        !self.query().is_empty()
    }

    /// Whether the page is in the list now.
    pub fn lists(&self, page: SettingsPage) -> bool {
        let at = SettingsPage::ALL.iter().position(|known| *known == page);
        at.is_some_and(|at| self.shown.borrow()[at])
    }

    /// Leaves the pages in the list that have to do with what is typed, and
    /// marks those that are called so. Takes the pages in the order of
    /// `SettingsPage::ALL`.
    pub fn narrow<'a>(&self, pages: impl Iterator<Item = Option<&'a gtk::Widget>>) {
        let query = self.query();
        let mut shown = Vec::new();
        for (at, (page, widget)) in SettingsPage::ALL.into_iter().zip(pages).enumerate() {
            let rows = match widget {
                Some(widget) if !query.is_empty() && needs_rows(page) => rows_of(widget).1,
                _ => Vec::new(),
            };
            shown.push(listed(page, &rows, &query));
            if let Some(row) = self.pages.row_at_index(at as i32) {
                if named(page, &query) {
                    row.add_css_class(NAMED);
                } else {
                    row.remove_css_class(NAMED);
                }
            }
        }
        // The list asks for these while it filters.
        self.shown.replace(shown);
        self.pages.invalidate_filter();
    }

    /// The first page called what is typed, or else the first one left.
    pub fn best(&self) -> Option<SettingsPage> {
        let query = self.query();
        if query.is_empty() {
            return None;
        }
        let left = || SettingsPage::ALL.into_iter().filter(|p| self.lists(*p));
        left().find(|p| named(*p, &query)).or_else(|| left().next())
    }

    /// Shows on an opened page what the search was about.
    pub fn point_out(&self, page: SettingsPage, widget: &gtk::Widget) {
        let query = self.query();
        let (rows, names) = rows_of(widget);
        if let Some(at) = meant(page, &names, &query) {
            mark(&rows[at]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(rows: &[&str]) -> Vec<String> {
        rows.iter().map(|row| (*row).into()).collect()
    }

    #[test]
    fn a_page_is_named_by_the_starts_of_its_words() {
        let called = |query: &str| -> Vec<_> {
            SettingsPage::ALL
                .into_iter()
                .filter(|page| named(*page, &words(query)))
                .collect()
        };
        assert_eq!(called("lock"), [SettingsPage::Lock]);
        assert_eq!(called("SCREEN cap"), [SettingsPage::Capture]);
        let screens = called("screen");
        assert_eq!(screens.len(), 3);
        for page in [
            SettingsPage::Capture,
            SettingsPage::Lock,
            SettingsPage::Login,
        ] {
            assert!(screens.contains(&page));
        }
        // Not from the middle of a word, and not for nothing.
        assert!(called("board").is_empty());
        assert!(called(" - ").is_empty());
    }

    #[test]
    fn pages_stay_for_their_settings_and_related_words() {
        let rows = names(&["Gaps", "Space at the left"]);
        let stays = |page, query: &str| listed(page, &rows, &words(query));
        assert!(stays(SettingsPage::Windows, "left"));
        assert!(stays(SettingsPage::Windows, "layout left sp"));
        // Two settings with one word each are not one with both.
        assert!(!stays(SettingsPage::Terminal, "gaps left"));
        assert!(!stays(SettingsPage::Windows, "zebra"));
        assert!(stays(SettingsPage::Displays, "monitor"));
        assert!(stays(SettingsPage::Network, "wifi"));
        assert!(stays(SettingsPage::Network, "Wi-Fi"));
        assert!(!stays(SettingsPage::Sound, "monitor"));
        // Nothing typed hides nothing.
        assert!(stays(SettingsPage::About, "  "));
    }

    #[test]
    fn the_setting_is_pointed_out_unless_the_page_is_meant() {
        let rows = names(&["Position", "Blur strength", "Blur behind"]);
        let at = |query: &str| meant(SettingsPage::Terminal, &rows, &words(query));
        assert_eq!(at("blur"), Some(1));
        assert_eq!(at("terminal blur beh"), Some(2));
        assert_eq!(at("terminal"), None);
        assert_eq!(at("console"), None);
    }
}
