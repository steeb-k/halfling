//! The lock page's fingerprints and faces: what is enrolled, adding and
//! removing. fprintd and Gaze keep them and ask polkit.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::glib;
use halfling_lockinfo::{logind, user};
use halfling_services::biometrics::{
    self, Enrollment, Event, FINGERS, Faces, Outcome, Reader, Target, finger_label,
};

use super::rows::{self, Line, Lines};

/// How often an open enrollment looks whether the session has been locked.
const WATCH: Duration = Duration::from_millis(200);

pub struct Biometrics {
    page: adw::PreferencesPage,
    fingers: Lines,
    add_finger: adw::ActionRow,
    finger_button: gtk::Button,
    faces: Lines,
    add_face: adw::ActionRow,
    face_button: gtk::Button,
    reader: RefCell<Option<Reader>>,
    known: RefCell<Option<Faces>>,
    /// A job is on: nothing else is started.
    busy: Cell<bool>,
    /// Called after a change, for the rows that say what is available.
    changed: Box<dyn Fn()>,
}

/// A group of what is enrolled, with the row under it that adds.
fn group(
    page: &adw::PreferencesPage,
    title: &str,
    add: &str,
    pressed: impl Fn(&str, &'static str) + 'static,
) -> (Lines, adw::ActionRow, gtk::Button) {
    let lines = Lines::new(page, title, true, pressed);
    let adding = adw::PreferencesGroup::new();
    let row = adw::ActionRow::new();
    row.set_use_markup(false);
    row.set_title(add);
    row.set_subtitle("Checking…");
    let button = rows::button("Add…", add);
    button.set_sensitive(false);
    row.add_suffix(&button);
    adding.add(&row);
    page.add(&adding);
    (lines, row, button)
}

impl Biometrics {
    pub fn new(page: &adw::PreferencesPage, changed: impl Fn() + 'static) -> Rc<Self> {
        let weak: Rc<RefCell<std::rc::Weak<Self>>> = Rc::default();
        let to = |act: fn(&Rc<Self>, &str, &'static str)| {
            let weak = weak.clone();
            move |key: &str, id: &'static str| {
                let held = weak.borrow().upgrade();
                if let Some(held) = held {
                    act(&held, key, id);
                }
            }
        };
        let (fingers, add_finger, finger_button) = group(
            page,
            "Fingerprints",
            "Add a fingerprint",
            to(Self::press_finger),
        );
        let (faces, add_face, face_button) =
            group(page, "Faces", "Add a face", to(Self::press_face));
        let this = Rc::new(Self {
            page: page.clone(),
            fingers,
            add_finger,
            finger_button,
            faces,
            add_face,
            face_button,
            reader: RefCell::default(),
            known: RefCell::default(),
            busy: Cell::new(false),
            changed: Box::new(changed),
        });
        weak.replace(Rc::downgrade(&this));
        let held = Rc::downgrade(&this);
        this.finger_button.connect_clicked(move |_| {
            if let Some(this) = held.upgrade() {
                this.choose_finger();
            }
        });
        let held = Rc::downgrade(&this);
        this.face_button.connect_clicked(move |_| {
            if let Some(this) = held.upgrade() {
                this.name_face();
            }
        });
        this
    }

    /// Asks both daemons again. Nothing is claimed by asking.
    pub fn refresh(self: &Rc<Self>) {
        if self.busy.get() {
            return;
        }
        let held = Rc::downgrade(self);
        biometrics::reader(move |found| {
            if let Some(this) = held.upgrade() {
                this.show_reader(found);
            }
        });
        let Some(user) = user::current() else { return };
        let held = Rc::downgrade(self);
        biometrics::faces(user.name, move |found| {
            if let Some(this) = held.upgrade() {
                this.show_faces(found);
            }
        });
    }

    fn show_reader(&self, found: Result<Reader, String>) {
        let (lines, subtitle, can) = match &found {
            Err(why) => (Vec::new(), why.clone(), false),
            Ok(reader) => {
                let mut lines: Vec<Line> = reader
                    .enrolled
                    .iter()
                    .map(|finger| Line {
                        key: finger.clone(),
                        title: finger_label(finger).to_owned(),
                        subtitle: "Enrolled".into(),
                        buttons: vec![("destructive-one", "Delete")],
                        ..Line::default()
                    })
                    .collect();
                if lines.len() > 1 {
                    lines.push(Line {
                        title: "Every fingerprint".into(),
                        buttons: vec![("destructive-all", "Delete all")],
                        ..Line::default()
                    });
                }
                let left = reader.enrolled.len() < FINGERS.len();
                let subtitle = if reader.enrolled.is_empty() {
                    "None enrolled yet"
                } else {
                    "Another finger"
                };
                (lines, subtitle.to_owned(), left)
            }
        };
        self.fingers.show(lines);
        self.add_finger.set_subtitle(&subtitle);
        self.finger_button.set_sensitive(can);
        self.reader.replace(found.ok());
    }

    fn show_faces(&self, found: Result<Faces, String>) {
        let (lines, subtitle, can) = match &found {
            Err(why) => (Vec::new(), why.clone(), false),
            Ok(faces) => {
                let mut lines: Vec<Line> = faces
                    .names
                    .iter()
                    .map(|name| Line {
                        key: name.clone(),
                        title: name.clone(),
                        subtitle: "Enrolled".into(),
                        buttons: vec![("destructive-one", "Delete")],
                        ..Line::default()
                    })
                    .collect();
                if lines.len() > 1 {
                    lines.push(Line {
                        title: "Every face".into(),
                        buttons: vec![("destructive-all", "Delete all")],
                        ..Line::default()
                    });
                }
                let subtitle = match (faces.camera, faces.names.is_empty()) {
                    (false, _) => "The camera belongs to another session",
                    (true, true) => "None enrolled yet",
                    (true, false) => "Another look, such as with glasses",
                };
                (lines, subtitle.to_owned(), faces.camera)
            }
        };
        self.faces.show(lines);
        self.add_face.set_subtitle(&subtitle);
        self.face_button.set_sensitive(can);
        self.known.replace(found.ok());
    }

    /// Says what a removal came to, and reads the list again.
    fn removed(self: &Rc<Self>) -> impl FnOnce(Result<(), String>) + 'static {
        let held = Rc::downgrade(self);
        move |result| {
            let Some(this) = held.upgrade() else { return };
            this.busy.set(false);
            if let Err(why) = result {
                let dialog = adw::AlertDialog::new(Some("Not deleted"), Some(&why));
                dialog.add_response("close", "Close");
                dialog.present(Some(&this.page));
            }
            this.refresh();
            (this.changed)();
        }
    }

    fn press_finger(self: &Rc<Self>, key: &str, id: &'static str) {
        let Some(device) = self.reader.borrow().as_ref().map(|r| r.device.clone()) else {
            return;
        };
        let (finger, title) = if id == "destructive-all" {
            (None, "Delete every fingerprint?".to_owned())
        } else {
            (
                Some(key.to_owned()),
                format!("Delete the {}?", finger_label(key).to_lowercase()),
            )
        };
        let held = Rc::downgrade(self);
        rows::confirm(
            &self.page,
            &title,
            "It will no longer unlock this computer.",
            "Delete",
            move || {
                let Some(this) = held.upgrade() else { return };
                if this.busy.replace(true) {
                    return;
                }
                biometrics::delete_finger(device.clone(), finger.clone(), this.removed());
            },
        );
    }

    fn press_face(self: &Rc<Self>, key: &str, id: &'static str) {
        let name = (id != "destructive-all").then(|| key.to_owned());
        let title = match &name {
            Some(name) => format!("Delete the face “{name}”?"),
            None => "Delete every face?".to_owned(),
        };
        let held = Rc::downgrade(self);
        rows::confirm(
            &self.page,
            &title,
            "It will no longer unlock this computer.",
            "Delete",
            move || {
                let (Some(this), Some(user)) = (held.upgrade(), user::current()) else {
                    return;
                };
                if this.busy.replace(true) {
                    return;
                }
                biometrics::delete_face(user.name, name.clone(), this.removed());
            },
        );
    }

    fn choose_finger(self: &Rc<Self>) {
        let Some(reader) = self.reader.borrow().clone() else {
            return;
        };
        let free: Vec<(&str, &str)> = FINGERS
            .into_iter()
            .filter(|(finger, _)| !reader.enrolled.iter().any(|e| e == finger))
            .collect();
        let labels: Vec<&str> = free.iter().map(|(_, label)| *label).collect();
        let finger = adw::ComboRow::new();
        finger.set_title("Finger");
        finger.set_model(Some(&gtk::StringList::new(&labels)));
        super::whole_names(&finger);
        let held = Rc::downgrade(self);
        let chosen = finger.clone();
        ask(&self.page, "Add a fingerprint", &finger, move || {
            let Some(this) = held.upgrade() else { return };
            if let Some((name, label)) = free.get(chosen.selected() as usize) {
                this.run(
                    label,
                    Target::Finger {
                        device: reader.device.clone(),
                        finger: (*name).to_owned(),
                    },
                );
            }
        });
    }

    fn name_face(self: &Rc<Self>) {
        let Some(user) = user::current() else { return };
        let taken = self
            .known
            .borrow()
            .as_ref()
            .map(|faces| faces.names.clone())
            .unwrap_or_default();
        let mut first = "default".to_owned();
        let mut number = 1;
        while taken.contains(&first) {
            number += 1;
            first = format!("face {number}");
        }
        let name = adw::EntryRow::new();
        name.set_title("Name");
        name.set_text(&first);
        let held = Rc::downgrade(self);
        let typed = name.clone();
        ask(&self.page, "Add a face", &name, move || {
            let Some(this) = held.upgrade() else { return };
            let text = typed.text().trim().to_owned();
            if !text.is_empty() {
                this.run(
                    "Face",
                    Target::Face {
                        user: user.name.clone(),
                        name: text,
                    },
                );
            }
        });
    }

    /// The enrollment itself, in a dialog that cancels it when closed, and
    /// when the session locks: the lock screen needs the reader and camera.
    fn run(self: &Rc<Self>, what: &str, target: Target) {
        let unlocked = rows::can_ask(&self.page);
        if !unlocked() || self.busy.replace(true) {
            return;
        }
        let face = matches!(target, Target::Face { .. });

        let body = gtk::Box::new(gtk::Orientation::Vertical, 10);
        for set in [
            gtk::Widget::set_margin_top,
            gtk::Widget::set_margin_bottom,
            gtk::Widget::set_margin_start,
            gtk::Widget::set_margin_end,
        ] {
            set(body.upcast_ref(), 12);
        }
        // Only Gaze sends pictures.
        let picture = gtk::Picture::new();
        picture.set_height_request(140);
        picture.set_content_fit(gtk::ContentFit::Contain);
        picture.set_visible(false);
        picture.update_property(&[gtk::accessible::Property::Label("Camera preview")]);
        let hint = gtk::Label::new(None);
        hint.set_wrap(true);
        hint.set_max_width_chars(32);
        hint.set_justify(gtk::Justification::Center);
        hint.add_css_class("title-4");
        body.append(&hint);
        let steps = gtk::ProgressBar::new();
        steps.set_show_text(true);
        steps.update_property(&[gtk::accessible::Property::Label("Enrollment progress")]);
        body.append(&steps);
        // Below the words, which have to be seen in a low window too.
        body.append(&picture);
        let button = gtk::Button::with_label("Cancel");
        button.set_halign(gtk::Align::Center);
        button.set_height_request(44);
        button.set_width_request(120);
        body.append(&button);

        let scroller = gtk::ScrolledWindow::new();
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_propagate_natural_height(true);
        scroller.set_child(Some(&body));
        let view = adw::ToolbarView::new();
        view.add_top_bar(&adw::HeaderBar::new());
        view.set_content(Some(&scroller));
        let dialog = adw::Dialog::new();
        dialog.set_title(what);
        dialog.set_content_width(360);
        if face {
            // Room for the picture, which comes later.
            dialog.set_content_height(360);
        }
        dialog.set_child(Some(&view));

        let running: Rc<RefCell<Option<Enrollment>>> = Rc::default();
        let over = Rc::new(Cell::new(false));
        let tell = {
            let (hint, steps, button, picture, over) = (
                hint.clone(),
                steps.clone(),
                button.clone(),
                picture.clone(),
                over.clone(),
            );
            move |event| match event {
                Event::Progress(progress) => {
                    hint.set_text(&progress.hint);
                    match progress.total {
                        Some(total) => {
                            let done = progress.done.min(total);
                            steps.set_fraction(f64::from(done) / f64::from(total.max(1)));
                            steps.set_text(Some(&format!("{done} of {total}")));
                        }
                        None => steps.set_text(Some(&format!("{} done", progress.done))),
                    }
                }
                Event::Frame(jpeg) => {
                    let Ok(bytes) = jpeg.fixed_array::<u8>() else {
                        return;
                    };
                    let bytes = glib::Bytes::from(bytes);
                    if let Ok(texture) = gtk::gdk::Texture::from_bytes(&bytes) {
                        picture.set_paintable(Some(&texture));
                        picture.set_visible(true);
                    }
                }
                Event::Done(outcome) => {
                    over.set(true);
                    picture.set_paintable(None::<&gtk::gdk::Paintable>);
                    picture.set_visible(false);
                    match outcome {
                        Outcome::Completed => {
                            hint.set_text("Enrolled");
                            steps.set_fraction(1.0);
                            steps.set_text(Some("Done"));
                        }
                        Outcome::Failed(why) => hint.set_text(&why),
                        Outcome::Canceled => hint.set_text("Canceled"),
                    }
                    button.set_label("Close");
                }
            }
        };
        let shut = dialog.downgrade();
        button.connect_clicked(move |_| {
            if let Some(dialog) = shut.upgrade() {
                dialog.close();
            }
        });

        let cancel = {
            let running = running.clone();
            Rc::new(move || {
                if let Some(running) = running.borrow().as_ref() {
                    running.cancel();
                }
            })
        };
        // halfling's own lock shows in its marker; any other locker tells
        // logind.
        let watch = {
            let (cancel, over) = (cancel.clone(), over.clone());
            glib::timeout_add_local(WATCH, move || {
                if !over.get() && !unlocked() {
                    cancel();
                }
                glib::ControlFlow::Continue
            })
        };
        let signal = gtk::gio::bus_get_sync(gtk::gio::BusType::System, gtk::gio::Cancellable::NONE)
            .ok()
            .zip(user::current())
            .map(|(bus, user)| {
                let cancel = cancel.clone();
                logind::on_locked(&bus, user.uid, move || cancel())
            });
        let held = Rc::downgrade(self);
        let (watch, signal) = (Cell::new(Some(watch)), Cell::new(signal));
        let ended = running.clone();
        dialog.connect_closed(move |_| {
            if let Some(watch) = watch.take() {
                watch.remove();
            }
            drop(signal.take());
            // Dropping it cancels.
            drop(ended.borrow_mut().take());
            if let Some(this) = held.upgrade() {
                this.busy.set(false);
                this.refresh();
                (this.changed)();
            }
        });
        dialog.present(Some(&self.page));
        hint.set_text(if face {
            "Starting the camera…"
        } else {
            "Starting…"
        });
        let started = biometrics::enroll(target, tell);
        running.replace(Some(started));
    }
}

/// One choice before an enrollment.
fn ask(
    over: &adw::PreferencesPage,
    title: &str,
    row: &impl IsA<gtk::Widget>,
    go: impl Fn() + 'static,
) {
    let dialog = adw::AlertDialog::new(Some(title), None);
    let list = gtk::ListBox::new();
    list.add_css_class("boxed-list");
    list.set_selection_mode(gtk::SelectionMode::None);
    list.append(row);
    dialog.set_extra_child(Some(&list));
    dialog.add_response("cancel", "Cancel");
    dialog.add_response("start", "Start");
    dialog.set_response_appearance("start", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("start"));
    dialog.set_close_response("cancel");
    dialog.connect_response(Some("start"), move |_, _| go());
    dialog.present(Some(over));
}
