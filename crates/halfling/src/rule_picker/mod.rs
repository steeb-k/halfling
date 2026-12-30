//! Choosing a window for a window rule: by pointing, with niri's crosshair and
//! a note that also leads to the list, or from a list of the open windows.
//! These are only the surfaces; the shell decides what happens.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::accessible::Property;
use gtk::prelude::*;
use gtk::{gdk, glib};
use halfling_niri::OpenWindow;
use halfling_services::apps::App;

use crate::app::Msg;
use crate::launcher::icons::Icons;
use crate::launcher::rows::place;
use crate::layer::{self, KeyboardMode, Layer, Zone};

const NOTE_NAMESPACE: &str = "halfling-rule-pick";
const LIST_NAMESPACE: &str = "halfling-rule-windows";

/// What the list asks of the shell.
#[derive(Debug, Clone, Copy)]
pub enum ListMsg {
    Choose(u64),
    Cancel,
}

/// Fails only during shutdown.
fn send(shell: &relm4::Sender<Msg>, message: ListMsg) {
    let _ = shell.send(Msg::RuleList(message));
}

/// Shown while niri's crosshair is up. niri takes every click then, so it
/// cannot be a button: a click on it is one on no window with the pointer
/// here, which [`Note::has_pointer`] tells.
struct Note {
    window: gtk::Window,
    pointer: gtk::EventControllerMotion,
}

impl Note {
    fn new() -> Self {
        let window = layer::window(
            NOTE_NAMESPACE,
            Layer::Overlay,
            KeyboardMode::None,
            Zone::Clear,
        );
        window.add_css_class("halfling-rule-pick");
        window.set_title(Some("halfling window rule picker"));
        layer::anchor(&window, &[layer::Edge::Bottom]);
        layer::margin(&window, &[layer::Edge::Bottom], 16);
        window.set_hide_on_close(true);
        let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
        text.add_css_class("rule-pick-note");
        for (line, class) in [
            ("Click a window", "heading"),
            ("Click here for a list. Esc cancels.", "caption"),
        ] {
            let label = gtk::Label::new(Some(line));
            label.add_css_class(class);
            text.append(&label);
        }
        window.set_child(Some(&text));
        window.update_property(&[Property::Label(
            "Click a window to make a rule for it. Click this note for a list. Escape cancels.",
        )]);
        let pointer = gtk::EventControllerMotion::new();
        window.add_controller(pointer.clone());
        window.set_application(Some(&relm4::main_application()));
        Self { window, pointer }
    }

    fn has_pointer(&self) -> bool {
        self.pointer.contains_pointer()
    }
}

/// The icon of the application with this app id.
fn icon_name(apps: &[App], app_id: &str) -> Option<String> {
    let desktop = format!("{app_id}.desktop");
    apps.iter()
        .find(|app| app.id.eq_ignore_ascii_case(&desktop))
        .and_then(|app| app.icon.clone())
        .or_else(|| (!app_id.is_empty()).then(|| app_id.to_owned()))
}

/// The window of each row, and the heading over it if it starts a group.
type Shown = Rc<RefCell<Vec<(u64, Option<String>)>>>;

struct List {
    window: gtk::Window,
    rows: gtk::ListBox,
    status: gtk::Label,
    scrolled: gtk::ScrolledWindow,
    icons: Icons,
    shown: Shown,
    had_focus: Rc<Cell<bool>>,
}

impl List {
    fn new(shell: &relm4::Sender<Msg>) -> Self {
        let window = layer::window(
            LIST_NAMESPACE,
            Layer::Overlay,
            KeyboardMode::Exclusive,
            Zone::Ignore,
        );
        window.add_css_class("halfling-rule-windows");
        window.set_title(Some("halfling window list"));
        window.update_property(&[Property::Label("Choose a window")]);
        layer::anchor(&window, &layer::ALL);
        window.set_hide_on_close(true);

        let card = gtk::Box::new(gtk::Orientation::Vertical, 8);
        card.add_css_class("rule-windows-content");
        let head = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let title = gtk::Label::new(Some("Choose a Window"));
        title.add_css_class("title-4");
        title.set_hexpand(true);
        title.set_xalign(0.0);
        head.append(&title);
        let cancel = gtk::Button::with_label("Cancel");
        head.append(&cancel);
        card.append(&head);

        let status = gtk::Label::new(None);
        status.set_wrap(true);
        status.set_vexpand(true);
        status.add_css_class("dim-label");
        card.append(&status);

        let rows = gtk::ListBox::new();
        rows.add_css_class("navigation-sidebar");
        rows.set_selection_mode(gtk::SelectionMode::Browse);
        rows.update_property(&[Property::Label("Open windows")]);
        let shown: Shown = Rc::default();
        let headings = shown.clone();
        rows.set_header_func(move |row, _| {
            let heading = usize::try_from(row.index())
                .ok()
                .and_then(|at| headings.borrow().get(at)?.1.clone());
            row.set_header(
                heading
                    .map(|text| {
                        let label = gtk::Label::new(Some(&text));
                        label.set_xalign(0.0);
                        label.add_css_class("heading");
                        label.add_css_class("dim-label");
                        label.set_margin_start(12);
                        label.set_margin_top(8);
                        label
                    })
                    .as_ref(),
            );
        });
        let (to_shell, known) = (shell.clone(), shown.clone());
        rows.connect_row_activated(move |_, row| {
            let at = usize::try_from(row.index()).ok();
            let id = at.and_then(|at| known.borrow().get(at).map(|(id, _)| *id));
            if let Some(id) = id {
                send(&to_shell, ListMsg::Choose(id));
            }
        });
        let scrolled = gtk::ScrolledWindow::new();
        scrolled.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scrolled.set_vexpand(true);
        scrolled.set_child(Some(&rows));
        card.append(&scrolled);

        let to_shell = shell.clone();
        cancel.connect_clicked(move |_| send(&to_shell, ListMsg::Cancel));

        let surface = gtk::Overlay::new();
        surface.set_child(Some(&gtk::Box::new(gtk::Orientation::Vertical, 0)));
        surface.add_overlay(&card);
        surface.connect_get_child_position(|surface, card| {
            let (x, y, width, height) = place(surface.width(), surface.height());
            let (least_width, ..) = card.measure(gtk::Orientation::Horizontal, -1);
            let width = width.max(least_width);
            let (least_height, ..) = card.measure(gtk::Orientation::Vertical, width);
            Some(gdk::Rectangle::new(x, y, width, height.max(least_height)))
        });
        window.set_child(Some(&surface));

        let press = gtk::GestureClick::new();
        press.set_button(0);
        let to_shell = shell.clone();
        let (outer, inner) = (surface.downgrade(), card.downgrade());
        press.connect_released(move |_, _, x, y| {
            let (Some(surface), Some(card)) = (outer.upgrade(), inner.upgrade()) else {
                return;
            };
            let on_card = card.compute_bounds(&surface).is_some_and(|bounds| {
                bounds.contains_point(&gtk::graphene::Point::new(x as f32, y as f32))
            });
            if !on_card {
                send(&to_shell, ListMsg::Cancel);
            }
        });
        surface.add_controller(press);

        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let to_shell = shell.clone();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape {
                send(&to_shell, ListMsg::Cancel);
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        window.add_controller(keys);

        let had_focus = Rc::new(Cell::new(false));
        let (to_shell, had) = (shell.clone(), had_focus.clone());
        window.connect_is_active_notify(move |window| {
            if window.is_active() {
                had.set(true);
            } else if had.replace(false) && window.is_visible() {
                send(&to_shell, ListMsg::Cancel);
            }
        });
        window.set_application(Some(&relm4::main_application()));

        Self {
            window,
            rows,
            status,
            scrolled,
            icons: Icons::default(),
            shown,
            had_focus,
        }
    }

    fn fill(&self, windows: Result<&[OpenWindow], &str>, apps: &[App]) {
        self.shown.borrow_mut().clear();
        self.rows.remove_all();
        let (windows, problem) = match windows {
            Ok([]) => (&[][..], Some("No windows are open".to_owned())),
            Ok(windows) => (windows, None),
            Err(error) => (&[][..], Some(format!("niri did not say: {error}"))),
        };
        self.status
            .set_label(problem.as_deref().unwrap_or_default());
        self.status.set_visible(problem.is_some());
        self.scrolled.set_visible(problem.is_none());

        let mut outputs: Vec<_> = windows
            .iter()
            .filter_map(|window| window.workspace.as_ref()?.output.as_deref())
            .collect();
        outputs.sort_unstable();
        outputs.dedup();
        let many = outputs.len() > 1;
        let mut last = None;
        for window in windows {
            let group = window
                .workspace
                .as_ref()
                .map_or_else(|| "No workspace".into(), |place| place.label(many));
            let heading = (last.as_ref() != Some(&group)).then(|| group.clone());
            last = Some(group.clone());
            self.shown.borrow_mut().push((window.id, heading));

            let line = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            line.add_css_class("rule-window-row");
            let image = gtk::Image::new();
            image.set_pixel_size(32);
            let app_id = window.app_id.as_deref().unwrap_or_default();
            self.icons.show(&image, icon_name(apps, app_id).as_deref());
            line.append(&image);
            let text = gtk::Box::new(gtk::Orientation::Vertical, 0);
            text.set_valign(gtk::Align::Center);
            text.set_hexpand(true);
            let title = halfling_config::rules::shorten(window.label(), 200);
            let app_id = if app_id.is_empty() {
                "no app id".to_owned()
            } else {
                halfling_config::rules::shorten(app_id, 200)
            };
            for (said, class) in [(&title, "body"), (&app_id, "caption")] {
                let label = gtk::Label::new(Some(said));
                label.set_xalign(0.0);
                label.set_ellipsize(gtk::pango::EllipsizeMode::End);
                label.set_max_width_chars(20);
                label.add_css_class(class);
                text.append(&label);
            }
            line.append(&text);
            let row = gtk::ListBoxRow::new();
            row.set_child(Some(&line));
            row.update_property(&[Property::Label(&format!("{title}, {app_id}, {group}"))]);
            self.rows.append(&row);
        }
        self.rows.invalidate_headers();
        self.scrolled.vadjustment().set_value(0.0);
        if let Some(row) = self.rows.row_at_index(0) {
            self.rows.select_row(Some(&row));
            row.grab_focus();
        }
    }
}

/// The two surfaces.
pub struct RulePicker {
    note: Note,
    list: List,
}

impl RulePicker {
    pub fn new(shell: &relm4::Sender<Msg>) -> Self {
        Self {
            note: Note::new(),
            list: List::new(shell),
        }
    }

    pub fn visible(&self) -> bool {
        self.note.window.is_visible() || self.list.window.is_visible()
    }

    pub fn show_note(&self) {
        self.list.window.set_visible(false);
        self.note.window.present();
    }

    /// Whether the pointer is on the note.
    pub fn note_has_pointer(&self) -> bool {
        self.note.window.is_visible() && self.note.has_pointer()
    }

    pub fn show_list(&self, windows: Result<&[OpenWindow], &str>, apps: &[App]) {
        self.note.window.set_visible(false);
        self.list.had_focus.set(false);
        self.list.window.present();
        self.list.fill(windows, apps);
    }

    pub fn hide(&self) {
        // Before hiding, so that it does not count as losing the focus.
        self.list.had_focus.set(false);
        self.note.window.set_visible(false);
        self.list.window.set_visible(false);
    }
}
