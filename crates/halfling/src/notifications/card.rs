//! One notification, as a popup and as an entry of the list.

use std::cell::RefCell;
use std::rc::Rc;

use chrono::TimeZone as _;
use gtk::accessible::Property;
use gtk::glib;
use gtk::prelude::*;
use halfling_services::notifications::{DEFAULT, Shown};

use super::picture::{self, Files};
use super::{NotificationMsg, send};
use crate::app::Msg;

/// Keeps a long line from widening the card.
const CHARS: i32 = 26;
/// A popup is a glance; the list keeps more of the text.
const POPUP_BODY_LINES: i32 = 2;
const LIST_BODY_LINES: i32 = 3;
/// The picture beside the words, and the application's icon in the header.
const PICTURE: i32 = 32;
const APP_ICON: i32 = 14;
/// More letters than this do not fit a button when three share a row.
const LONG_LABEL: usize = 9;
const BUTTONS_IN_A_ROW: i32 = 3;

pub struct Card {
    pub root: gtk::Box,
    pub id: u32,
    shown: RefCell<Option<Shown>>,
    /// What a click on the notification is; where the keyboard goes.
    main: RefCell<Option<gtk::Button>>,
    files: Files,
    /// In the list the group's heading already names the application.
    in_list: bool,
}

/// Text on one line: a paragraph each would let a body grow without end.
fn one_line(text: &str) -> String {
    text.replace(['\n', '\u{2028}', '\u{2029}'], " ")
}

fn label(class: Option<&str>) -> gtk::Label {
    let label = gtk::Label::new(None);
    label.set_xalign(0.0);
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    label.set_max_width_chars(CHARS);
    if let Some(class) = class {
        label.add_css_class(class);
    }
    label
}

fn time(seconds: i64) -> String {
    chrono::Local
        .timestamp_opt(seconds, 0)
        .single()
        .map(|time| time.format("%H:%M").to_string())
        .unwrap_or_default()
}

impl Card {
    pub fn new(id: u32, in_list: bool, shell: &relm4::Sender<Msg>) -> Rc<Self> {
        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .accessible_role(gtk::AccessibleRole::Group)
            .build();
        root.add_css_class("notification");
        if in_list {
            root.add_css_class("card");
        } else {
            // Its time stands still under the pointer.
            let motion = gtk::EventControllerMotion::new();
            let to_shell = shell.clone();
            motion.connect_enter(move |_, _, _| {
                send(&to_shell, NotificationMsg::Hover(id, true));
            });
            let to_shell = shell.clone();
            motion.connect_leave(move |_| send(&to_shell, NotificationMsg::Hover(id, false)));
            root.add_controller(motion);
        }
        Rc::new(Self {
            root,
            id,
            shown: RefCell::default(),
            main: RefCell::default(),
            files: Files::default(),
            in_list,
        })
    }

    /// Puts the keyboard on the notification.
    pub fn focus(&self) {
        if let Some(main) = &*self.main.borrow() {
            main.grab_focus();
        }
    }

    /// Fills the card in anew, if what it shows has changed.
    pub fn show(&self, shown: &Shown, shell: &relm4::Sender<Msg>) {
        let same =
            self.shown.borrow().as_ref().is_some_and(|old| {
                old.notification == shown.notification && old.live == shown.live
            });
        if same {
            return;
        }
        self.shown.replace(Some(shown.clone()));
        while let Some(child) = self.root.first_child() {
            self.root.remove(&child);
        }
        let n = &shown.notification;
        let id = self.id;
        let app = if n.app_name.is_empty() {
            "Notification"
        } else {
            &n.app_name
        };
        self.root
            .update_property(&[Property::Label(&format!("{app}: {}", n.summary))]);

        let header = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let app_icon = gtk::Image::new();
        app_icon.set_pixel_size(APP_ICON);
        app_icon.set_visible(!self.in_list);
        if !self.in_list {
            const UNKNOWN: &str = "application-x-executable-symbolic";
            // The application's icon is shown large below when nothing else is,
            // so not here too.
            let own_picture = n.image.is_some() || n.image_path.is_some();
            let found = n
                .desktop_entry
                .as_deref()
                .is_some_and(|entry| picture::show_application(&app_icon, entry))
                || n.app_icon
                    .as_deref()
                    .filter(|_| own_picture)
                    .is_some_and(|icon| self.files.show(&app_icon, icon, Some(UNKNOWN)));
            if !found {
                app_icon.set_icon_name(Some(UNKNOWN));
            }
        }
        header.append(&app_icon);
        let name = label(Some("caption"));
        name.set_label(app);
        name.set_visible(!self.in_list);
        header.append(&name);
        let at = label(Some("caption"));
        at.add_css_class("dim-label");
        at.set_label(&time(n.time));
        at.set_hexpand(true);
        header.append(&at);
        let close = gtk::Button::from_icon_name("window-close-symbolic");
        close.add_css_class("circular");
        close.add_css_class("flat");
        close.add_css_class("notification-close");
        close.set_tooltip_text(Some("Dismiss"));
        close.update_property(&[Property::Label(&format!("Dismiss {}", n.summary))]);
        let to_shell = shell.clone();
        close.connect_clicked(move |_| send(&to_shell, NotificationMsg::Dismiss(id)));
        header.append(&close);
        self.root.append(&header);

        let content = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let image = gtk::Image::new();
        image.set_pixel_size(PICTURE);
        image.set_valign(gtk::Align::Start);
        let pictured = match &n.image {
            Some(data) => {
                picture::show_data(&image, data);
                true
            }
            None => n
                .image_path
                .as_deref()
                .or(n.app_icon.as_deref())
                .is_some_and(|source| self.files.show(&image, source, None)),
        };
        image.set_visible(pictured);
        content.append(&image);
        let words = gtk::Box::new(gtk::Orientation::Vertical, 0);
        words.set_hexpand(true);
        words.set_valign(gtk::Align::Center);
        let summary = label(Some("heading"));
        summary.set_label(&n.summary);
        words.append(&summary);

        let body = label(None);
        body.set_wrap(true);
        body.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        body.set_lines(if self.in_list {
            LIST_BODY_LINES
        } else {
            POPUP_BODY_LINES
        });
        body.set_markup(&one_line(&n.body.markup));
        body.set_visible(!n.body.text.is_empty());
        // Not GTK's own way of opening it: that names the window as the parent
        // in a way that is a protocol error for a layer surface, and fatal.
        let to_shell = shell.clone();
        body.connect_activate_link(move |_, uri| {
            send(&to_shell, NotificationMsg::OpenLink(uri.to_owned()));
            glib::Propagation::Stop
        });

        let main = gtk::Button::new();
        main.add_css_class("flat");
        main.add_css_class("notification-main");
        content.append(&words);
        main.set_child(Some(&content));
        main.update_property(&[
            Property::Label(&n.summary),
            Property::Description(&one_line(&n.body.text)),
        ]);
        let to_shell = shell.clone();
        main.connect_clicked(move |_| send(&to_shell, NotificationMsg::Activate(id)));
        // A link inside a button cannot be reached from the keyboard.
        if n.body.has_links {
            self.root.append(&main);
            body.add_css_class("notification-links");
            self.root.append(&body);
        } else {
            words.append(&body);
            self.root.append(&main);
        }
        self.main.replace(Some(main));

        // The default action is the notification itself.
        let actions = n.actions.iter().filter(|action| action.key != DEFAULT);
        if shown.live && actions.clone().next().is_some() {
            let grid = gtk::Grid::new();
            // In twos, words get more room: four fill two rows, and of three with
            // a long one the last gets a row to itself.
            let count = actions.clone().count();
            let long = actions
                .clone()
                .any(|action| action.label.chars().count() > LONG_LABEL);
            let in_a_row = match count {
                4 => 2,
                3 if long => 2,
                _ => BUTTONS_IN_A_ROW,
            };
            grid.set_column_homogeneous(true);
            grid.set_row_spacing(4);
            grid.set_column_spacing(4);
            grid.add_css_class("notification-actions");
            for (index, action) in (0_i32..).zip(actions) {
                let text = if action.label.is_empty() {
                    glib::GString::from(action.key.as_str())
                } else {
                    glib::GString::from(action.label.as_str())
                };
                let words = gtk::Label::new(Some(&one_line(&text)));
                words.set_ellipsize(gtk::pango::EllipsizeMode::End);
                words.set_max_width_chars(8);
                let button = gtk::Button::new();
                button.set_child(Some(&words));
                button.set_hexpand(true);
                button.update_property(&[Property::Label(&text)]);
                let to_shell = shell.clone();
                let key = action.key.clone();
                button.connect_clicked(move |_| {
                    send(&to_shell, NotificationMsg::Invoke(id, key.clone()));
                });
                let last = index + 1 == count as i32;
                let wide = if last && in_a_row == 2 {
                    2 - index % 2
                } else {
                    1
                };
                grid.attach(&button, index % in_a_row, index / in_a_row, wide, 1);
            }
            self.root.append(&grid);
        }
    }
}

#[cfg(test)]
mod tests {
    use halfling_services::notifications::Body;

    use super::*;

    /// Pango does not know `a`, which `GtkLabel` adds.
    fn without_links(markup: &str) -> String {
        let mut rest = markup.replace("</a>", "");
        while let Some(start) = rest.find("<a href=\"") {
            let Some(length) = rest[start..].find('>') else {
                break;
            };
            rest.replace_range(start..=start + length, "");
        }
        rest
    }

    #[test]
    fn pango_reads_what_the_service_makes_of_a_body() {
        // As the service would give it.
        let body = Body {
            markup: "<b>a</b> <a href=\"https://x/?a=1&amp;b=&quot;\">l</a>\n&lt;s&gt;".into(),
            text: String::new(),
            has_links: true,
        };
        let shown = without_links(&one_line(&body.markup));
        let (_, text, _) = gtk::pango::parse_markup(&shown, '\0').unwrap();
        assert_eq!(text, "a l <s>");
    }
}
