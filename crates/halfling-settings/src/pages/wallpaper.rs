//! The wallpaper: what each display shows, how, and where else it shows. The
//! pictures are chosen in the shell's browser, or given here by path.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio};
use halfling_config::Config;
use halfling_config::capture::Dirs;
use halfling_config::edit;
use halfling_config::wallpaper::{Choice, packaged_directory, same_on_all};
use halfling_ipc::wallpaper::WallpaperAction;
use halfling_ipc::{Request, Response};
use halfling_screen::picture::{self, Canvas};

use crate::bind::{Group, Kind, Options, Setting};
use crate::shell;
use crate::store::Store;

/// A preview's height, and its widest.
const PREVIEW: (i32, i32) = (80, 160);

pub const SETTINGS: &[Setting] = &[
    Setting {
        key: &["wallpaper", "enabled"],
        title: "Show a wallpaper",
        subtitle: "Off leaves the background to niri or another program",
        kind: Kind::Switch {
            get: |config| config.wallpaper.enabled,
        },
    },
    Setting {
        key: &["wallpaper", "fit"],
        title: "Fit",
        subtitle: "",
        kind: Kind::Choice {
            options: Options::Fixed(&[
                ("fill", "Fill"),
                ("fit", "Fit"),
                ("stretch", "Stretch"),
                ("center", "Center"),
                ("tile", "Tile"),
            ]),
            get: |config| config.wallpaper.fit.name().to_owned(),
        },
    },
    Setting {
        key: &["wallpaper", "path"],
        title: "Picture",
        subtitle: "A path; empty is halfling's own, none is the color alone",
        kind: Kind::Text {
            get: |config| config.wallpaper.path.clone(),
        },
    },
    Setting {
        key: &["wallpaper", "path_dark"],
        title: "Picture for dark style",
        subtitle: "Empty is the same picture",
        kind: Kind::Text {
            get: |config| config.wallpaper.path_dark.clone(),
        },
    },
    Setting {
        key: &["wallpaper", "color"],
        title: "Color",
        subtitle: "Behind and instead of pictures, as #rrggbb; empty goes with the style",
        kind: Kind::Color {
            get: |config| config.wallpaper.color.clone(),
        },
    },
    Setting {
        key: &["wallpaper", "in_overview_backdrop"],
        title: "Keep still in the overview",
        subtitle: "Behind the workspaces rather than on each of them",
        kind: Kind::Switch {
            get: |config| config.wallpaper.in_overview_backdrop,
        },
    },
    Setting {
        key: &["wallpaper", "use_on_lock"],
        title: "On the lock screen",
        subtitle: "Blurred",
        kind: Kind::Switch {
            get: |config| config.wallpaper.use_on_lock,
        },
    },
    Setting {
        key: &["wallpaper", "use_on_login"],
        title: "On the login screen",
        subtitle: "Leaves a blurred copy that the login screen can read",
        kind: Kind::Switch {
            get: |config| config.wallpaper.use_on_login,
        },
    },
];

/// One display's row.
struct Preview {
    row: adw::ActionRow,
    picture: gtk::Picture,
}

/// What the previews were drawn from.
type Drawn = Vec<(String, Choice, (u32, u32))>;

struct Inner {
    store: Rc<Store>,
    displays: adw::PreferencesGroup,
    same: adw::SwitchRow,
    previews: RefCell<Vec<Preview>>,
    drawn: RefCell<Drawn>,
    /// Which drawing the next answer belongs to.
    number: Cell<u64>,
    syncing: Cell<bool>,
    written: Rc<dyn Fn()>,
}

pub struct Page {
    pub widget: adw::PreferencesPage,
    group: Rc<Group>,
    inner: Rc<Inner>,
}

/// Each display's name and size in pixels.
fn displays() -> Vec<(String, (u32, u32))> {
    let Some(display) = gdk::Display::default() else {
        return Vec::new();
    };
    let mut found: Vec<_> = display
        .monitors()
        .iter::<gdk::Monitor>()
        .filter_map(Result::ok)
        .filter_map(|monitor| {
            let geometry = monitor.geometry();
            let side =
                |logical: i32| (f64::from(logical) * monitor.scale()).round().max(1.0) as u32;
            let size = (side(geometry.width()), side(geometry.height()));
            Some((monitor.connector()?.to_string(), size))
        })
        .collect();
    found.sort();
    found
}

/// The size a preview of a screen this large is drawn at, and by how much
/// smaller that is.
fn preview_size((width, height): (u32, u32)) -> ((u32, u32), f64) {
    // Twice the row's, to be sharp at a scale of 2.
    let zoom = (f64::from(2 * PREVIEW.1) / f64::from(width.max(1)))
        .min(f64::from(2 * PREVIEW.0) / f64::from(height.max(1)));
    let side = |length: u32| (f64::from(length) * zoom).round().max(1.0) as u32;
    ((side(width), side(height)), zoom)
}

fn wanted(config: &Config, displays: Vec<(String, (u32, u32))>) -> Drawn {
    let dark = adw::StyleManager::default().is_dark();
    let dirs = Dirs::from_env();
    let packaged = packaged_directory();
    displays
        .into_iter()
        .map(|(name, size)| {
            let choice = config
                .wallpaper
                .choice(Some(&name), dark, &dirs, packaged.as_deref());
            (name, choice, size)
        })
        .collect()
}

/// Blocks: the preview for a screen of this size, and why the picture is not
/// in it.
fn preview(choice: &Choice, screen: (u32, u32)) -> (Canvas, Option<String>) {
    let (size, zoom) = preview_size(screen);
    let plain = || Canvas::plain(size.0, size.1, choice.color);
    let Some(path) = &choice.picture else {
        return (plain(), None);
    };
    match picture::render(path, choice.fit, size, choice.color, zoom) {
        Ok((canvas, _)) => (canvas, None),
        Err(error) => (plain(), Some(format!("{}: {error}", path.display()))),
    }
}

/// What a display's row says under its name.
fn describe(choice: &Choice) -> String {
    match &choice.picture {
        // Its path says nothing to anybody.
        Some(path) if packaged_directory().is_some_and(|own| path.starts_with(own)) => {
            "The one that comes with halfling".into()
        }
        Some(path) => path.display().to_string(),
        None => "The color alone".into(),
    }
}

impl Inner {
    fn refresh(self: &Rc<Self>) {
        let config = self.store.loaded().config.clone();
        let own = !config.wallpaper.outputs.is_empty();
        self.syncing.set(true);
        self.same.set_active(!own);
        self.same.set_sensitive(own);
        self.syncing.set(false);

        let wanted = wanted(&config, displays());
        if *self.drawn.borrow() == wanted {
            return;
        }
        {
            let mut previews = self.previews.borrow_mut();
            let names = wanted.iter().map(|(name, ..)| name.as_str());
            if !previews.iter().map(|p| p.row.title()).eq(names.clone()) {
                for preview in previews.drain(..) {
                    self.displays.remove(&preview.row);
                }
                for name in names {
                    let row = adw::ActionRow::new();
                    row.set_title(name);
                    row.set_use_markup(false);
                    row.set_subtitle_lines(2);
                    let picture = gtk::Picture::new();
                    picture.set_content_fit(gtk::ContentFit::Contain);
                    picture.set_can_shrink(true);
                    picture.set_size_request(PREVIEW.1 * 4 / 5, PREVIEW.0 * 4 / 5);
                    picture.set_valign(gtk::Align::Center);
                    picture.set_margin_top(6);
                    picture.set_margin_bottom(6);
                    picture.set_alternative_text(Some("Preview of the wallpaper"));
                    row.add_prefix(&picture);
                    self.displays.add(&row);
                    previews.push(Preview { row, picture });
                }
            }
            for (preview, (_, choice, _)) in previews.iter().zip(&wanted) {
                preview.row.set_subtitle(&describe(choice));
            }
        }
        self.drawn.replace(wanted.clone());
        self.draw(wanted);
    }

    /// Reads and draws the previews on another thread.
    fn draw(self: &Rc<Self>, wanted: Drawn) {
        let number = self.number.get() + 1;
        self.number.set(number);
        let inner = Rc::downgrade(self);
        shell::background(
            move || {
                wanted
                    .iter()
                    .map(|(_, choice, screen)| preview(choice, *screen))
                    .collect()
            },
            move |drawn: Vec<(Canvas, Option<String>)>| {
                let Some(inner) = inner.upgrade() else { return };
                if inner.number.get() != number {
                    return;
                }
                let previews = inner.previews.borrow();
                for (preview, drawn) in previews.iter().zip(drawn) {
                    let (canvas, problem) = drawn;
                    preview.picture.set_paintable(Some(&canvas.texture()));
                    if let Some(problem) = problem {
                        preview.row.set_subtitle(&problem);
                    }
                }
            },
        );
    }
}

impl Page {
    pub fn group(&self) -> Rc<Group> {
        self.group.clone()
    }

    /// Brings the previews up to the files, the displays and the style.
    pub fn refresh(&self) {
        self.inner.refresh();
    }
}

/// Asks the shell for its browser.
fn browse(button: &gtk::Button, description: &adw::PreferencesGroup) {
    let (button, group) = (button.downgrade(), description.downgrade());
    shell::background(
        || {
            shell::ask(&Request::Wallpaper {
                action: WallpaperAction::Browse,
            })
        },
        move |answer| {
            let problem = match answer {
                Ok(Response::Error { message } | Response::Unavailable { message }) => {
                    Some(message)
                }
                Ok(_) => None,
                Err(message) => Some(format!("The halfling shell did not answer: {message}")),
            };
            if let Some(group) = group.upgrade() {
                let problem = problem.map(|p| gtk::glib::markup_escape_text(&p));
                group.set_description(problem.as_deref());
            }
            if let Some(button) = button.upgrade() {
                button.set_sensitive(true);
            }
        },
    );
}

pub fn build(store: &Rc<Store>, written: Rc<dyn Fn()>) -> Page {
    let displays = adw::PreferencesGroup::new();
    displays.set_title("Displays");
    let choose = gtk::Button::with_label("Browse…");
    choose.set_valign(gtk::Align::Center);
    displays.set_header_suffix(Some(&choose));
    let group = displays.downgrade();
    choose.connect_clicked(move |button| {
        if let Some(group) = group.upgrade() {
            button.set_sensitive(false);
            browse(button, &group);
        }
    });
    let same = adw::SwitchRow::new();
    same.set_title("Same on all displays");
    same.set_subtitle("Turning this on drops what displays have of their own");
    displays.add(&same);

    let group = Group::new(store, "Wallpaper", written.clone());
    group.add_all(SETTINGS);

    let inner = Rc::new(Inner {
        store: store.clone(),
        displays: displays.clone(),
        same: same.clone(),
        previews: RefCell::default(),
        drawn: RefCell::default(),
        number: Cell::default(),
        syncing: Cell::default(),
        written,
    });
    let weak = Rc::downgrade(&inner);
    same.connect_active_notify(move |same| {
        let Some(inner) = weak.upgrade() else { return };
        if inner.syncing.get() || !same.is_active() {
            return;
        }
        let edits = same_on_all(&inner.store.loaded().config.wallpaper);
        match edit::apply(inner.store.paths(), &edits) {
            Ok(_) => {
                inner.store.refresh();
                (inner.written)();
            }
            Err(error) => inner
                .displays
                .set_description(Some(&gtk::glib::markup_escape_text(&error.to_string()))),
        }
        inner.refresh();
    });

    // Displays come and go, and the style changes, while the page is up.
    if let Some(display) = gdk::Display::default() {
        let weak = Rc::downgrade(&inner);
        display
            .monitors()
            .connect_items_changed(move |_: &gio::ListModel, _, _, _| {
                if let Some(inner) = weak.upgrade() {
                    inner.refresh();
                }
            });
    }
    let weak = Rc::downgrade(&inner);
    adw::StyleManager::default().connect_dark_notify(move |_| {
        if let Some(inner) = weak.upgrade() {
            inner.refresh();
        }
    });

    let widget = adw::PreferencesPage::new();
    widget.add(&displays);
    widget.add(&group.widget);
    Page {
        widget,
        group,
        inner,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_preview_has_the_screens_shape_and_stays_small() {
        let ((width, height), zoom) = preview_size((1280, 800));
        assert_eq!((width, height), (256, 160));
        assert!((zoom - 0.2).abs() < 1e-9);
        let ((width, height), _) = preview_size((3440, 1440));
        assert!(width <= 320 && height <= 160 && width > 2 * height);
        let ((width, height), _) = preview_size((1080, 1920));
        assert_eq!((width, height), (90, 160));
    }
}
