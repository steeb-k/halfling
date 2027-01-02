//! The applications that open links and files. GIO finds the installed ones
//! and writes the user's `mimeapps.list`; nothing is kept in halfling's config.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::gio;

use super::View;
use crate::defaults::{self, App, ROLES, Role};

/// What GIO knows about one installed application, for one role.
struct Found {
    info: gio::AppInfo,
    app: App,
}

/// The applications that say they open the role's primary type. Those that
/// open it only as a kind of another type (a text editor for `text/calendar`)
/// are left out.
fn handlers(role: &Role) -> Vec<Found> {
    let kind = role.primary();
    gio::AppInfo::recommended_for_type(kind)
        .into_iter()
        .filter_map(|info| {
            let app = App {
                id: info.id()?.to_string(),
                name: info.name().to_string(),
                types: info
                    .supported_types()
                    .into_iter()
                    .map(|t| t.to_string())
                    .collect(),
                shown: info.should_show(),
            };
            Some(Found { info, app })
        })
        .collect()
}

/// The id of what opens the role's primary type now.
fn current(role: &Role) -> Option<String> {
    gio::AppInfo::default_for_type(role.primary(), false)
        .and_then(|info| info.id())
        .map(|id| id.to_string())
}

/// What a row shows: the ids listed, and which one is chosen.
#[derive(PartialEq)]
struct Shown {
    ids: Vec<String>,
    chosen: Option<u32>,
}

struct Row {
    role: &'static Role,
    combo: adw::ComboRow,
    /// What the dropdown lists, in its order.
    listed: RefCell<Vec<Found>>,
    shown: RefCell<Option<Shown>>,
    /// Set while the row is filled in, so that is not taken for a choice.
    filling: Cell<bool>,
}

impl Row {
    fn new(role: &'static Role) -> Rc<Self> {
        let combo = adw::ComboRow::new();
        combo.set_use_markup(false);
        combo.set_title(role.name);
        let row = Rc::new(Self {
            role,
            combo,
            listed: RefCell::new(Vec::new()),
            shown: RefCell::new(None),
            filling: Cell::new(false),
        });
        let factory = gtk::SignalListItemFactory::new();
        factory.connect_setup(|_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            line.append(&gtk::Image::new());
            let name = gtk::Label::new(None);
            name.set_xalign(0.0);
            name.set_ellipsize(gtk::pango::EllipsizeMode::End);
            line.append(&name);
            item.set_child(Some(&line));
        });
        let weak = Rc::downgrade(&row);
        factory.connect_bind(move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let Some(row) = weak.upgrade() else { return };
            let Some(line) = item.child().and_downcast::<gtk::Box>() else {
                return;
            };
            let (Some(icon), Some(name)) = (
                line.first_child().and_downcast::<gtk::Image>(),
                line.last_child().and_downcast::<gtk::Label>(),
            ) else {
                return;
            };
            let listed = row.listed.borrow();
            if let Some(found) = listed.get(item.position() as usize) {
                match found.info.icon() {
                    Some(gicon) => icon.set_from_gicon(&gicon),
                    None => icon.set_icon_name(Some("application-x-executable-symbolic")),
                }
                name.set_text(&found.app.name);
            }
        });
        row.combo.set_factory(Some(&factory));
        let weak = Rc::downgrade(&row);
        row.combo.connect_selected_notify(move |_| {
            if let Some(row) = weak.upgrade() {
                row.chosen();
            }
        });
        row.fill();
        row
    }

    /// Asks GIO again and changes the row if anything differs.
    fn fill(&self) {
        let found = handlers(self.role);
        let apps: Vec<App> = found.iter().map(|f| f.app.clone()).collect();
        let list = defaults::offered(&apps);
        let at = defaults::selected(&apps, &list, current(self.role).as_deref());
        let next = Shown {
            ids: list.iter().map(|&i| apps[i].id.clone()).collect(),
            chosen: at.map(|at| at as u32),
        };
        if self.shown.borrow().as_ref() == Some(&next) {
            return;
        }
        let mut taken: Vec<Option<Found>> = found.into_iter().map(Some).collect();
        let listed: Vec<Found> = list.iter().filter_map(|&i| taken[i].take()).collect();
        self.filling.set(true);
        // The factory reads `listed` while the model changes.
        *self.listed.borrow_mut() = listed;
        let names: Vec<String> = self
            .listed
            .borrow()
            .iter()
            .map(|f| f.app.name.clone())
            .collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        self.combo.set_model(Some(&gtk::StringList::new(&names)));
        self.combo
            .set_selected(next.chosen.unwrap_or(gtk::INVALID_LIST_POSITION));
        self.combo.set_sensitive(!names.is_empty());
        self.combo.set_subtitle(if names.is_empty() {
            "No app installed"
        } else {
            ""
        });
        *self.shown.borrow_mut() = Some(next);
        self.filling.set(false);
    }

    /// The user picked an application.
    fn chosen(&self) {
        if self.filling.get() {
            return;
        }
        let at = self.combo.selected();
        let listed = self.listed.borrow();
        let Some(found) = listed.get(at as usize) else {
            return;
        };
        for kind in defaults::types_to_set(self.role, &found.app) {
            if let Err(error) = found.info.set_as_default_for_type(kind) {
                log::warn!("could not set {} for {kind}: {error}", found.app.id);
            }
        }
        // What is shown now may differ from what was written; read it back.
        drop(listed);
        *self.shown.borrow_mut() = None;
        self.fill();
    }
}

pub fn build() -> View {
    let page = adw::PreferencesPage::new();
    let group = adw::PreferencesGroup::new();
    let rows: Vec<Rc<Row>> = ROLES.iter().map(Row::new).collect();
    for row in &rows {
        group.add(&row.combo);
    }
    page.add(&group);

    let rows = Rc::new(rows);
    let monitor = gio::AppInfoMonitor::get();
    let shown = rows.clone();
    monitor.connect_changed(move |_| {
        for row in shown.iter() {
            row.fill();
        }
    });

    let mut view = View::new(&page);
    view.no_reset = true;
    let shown = rows.clone();
    view.also_refresh(move || {
        for row in shown.iter() {
            row.fill();
        }
    });
    view.keep((monitor, rows));
    view
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::process::Command;

    const CHILD: &str = "HALFLING_DEFAULT_APPS_CHILD";

    fn desktop(dir: &Path, file: &str, name: &str, types: &str, extra: &str) {
        std::fs::write(
            dir.join(file),
            format!(
                "[Desktop Entry]\nType=Application\nName={name}\nExec=true %U\nMimeType={types}\n{extra}"
            ),
        )
        .unwrap();
    }

    /// Runs in a process of its own with throwaway XDG directories, so the
    /// real `mimeapps.list` is never read or written and no other test sees
    /// the environment.
    #[test]
    fn writes_only_the_users_file() {
        if std::env::var_os(CHILD).is_none() {
            let root =
                std::env::temp_dir().join(format!("halfling-default-apps-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            let data = root.join("data");
            let apps = data.join("applications");
            let config = root.join("config");
            let home = root.join("home");
            for dir in [&apps, &config, &home] {
                std::fs::create_dir_all(dir).unwrap();
            }
            desktop(
                &apps,
                "zeta.desktop",
                "Zeta Browser",
                "x-scheme-handler/http;x-scheme-handler/https;text/html;",
                "",
            );
            desktop(
                &apps,
                "alpha.desktop",
                "Alpha Web",
                "x-scheme-handler/http;x-scheme-handler/https;",
                "",
            );
            desktop(
                &apps,
                "helper.desktop",
                "Aardvark Helper",
                "x-scheme-handler/http;",
                "NoDisplay=true\n",
            );
            desktop(&apps, "editor.desktop", "Editor", "text/plain;", "");
            // What shared-mime-info says: a calendar is a kind of text.
            std::fs::create_dir_all(data.join("mime")).unwrap();
            std::fs::write(data.join("mime/subclasses"), "text/calendar text/plain\n").unwrap();
            std::fs::write(
                apps.join("mimeinfo.cache"),
                "[MIME Cache]\nx-scheme-handler/http=alpha.desktop;zeta.desktop;helper.desktop;\n\
                 x-scheme-handler/https=alpha.desktop;zeta.desktop;\ntext/html=zeta.desktop;\n\
                 text/plain=editor.desktop;\n",
            )
            .unwrap();
            // The default names an application that is not installed.
            std::fs::write(
                config.join("mimeapps.list"),
                "[Default Applications]\nx-scheme-handler/http=epiphany.desktop\n",
            )
            .unwrap();
            let status = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "pages::default_apps::tests::writes_only_the_users_file",
                ])
                .args(["--nocapture", "--test-threads=1"])
                .env(CHILD, &root)
                .env("XDG_DATA_HOME", root.join("none"))
                .env("XDG_DATA_DIRS", &data)
                .env("XDG_CONFIG_HOME", &config)
                .env("XDG_CONFIG_DIRS", root.join("none"))
                .env("XDG_CACHE_HOME", root.join("cache"))
                .env("HOME", &home)
                .env("NIX_PROFILES", root.join("none"))
                .status()
                .unwrap();
            let written = std::fs::read_to_string(config.join("mimeapps.list")).unwrap();
            let _ = std::fs::remove_dir_all(&root);
            assert!(status.success());
            assert!(
                written.contains("x-scheme-handler/http=zeta.desktop"),
                "{written}"
            );
            assert!(
                written.contains("x-scheme-handler/https=zeta.desktop"),
                "{written}"
            );
            assert!(written.contains("text/html=zeta.desktop"), "{written}");
            assert!(!written.contains("xhtml"), "{written}");
            return;
        }

        // NixOS adds its own directories whatever the environment says, so
        // only the applications made for this test are looked at.
        let ours = ["alpha.desktop", "zeta.desktop", "helper.desktop"];
        let web = &ROLES[0];
        let found: Vec<Found> = handlers(web)
            .into_iter()
            .filter(|f| ours.contains(&f.app.id.as_str()))
            .collect();
        let apps: Vec<App> = found.iter().map(|f| f.app.clone()).collect();
        let list = defaults::offered(&apps);
        let names: Vec<&str> = list.iter().map(|&i| apps[i].name.as_str()).collect();
        // The helper is left out.
        assert_eq!(names, ["Alpha Web", "Zeta Browser"]);
        // Epiphany is named but not installed: it is not among them.
        assert_eq!(
            defaults::selected(&apps, &list, Some("epiphany.desktop")),
            None
        );
        // A text editor opens calendars only as text: it is no calendar.
        let calendar = ROLES.iter().find(|r| r.name == "Calendar").unwrap();
        assert!(
            handlers(calendar)
                .iter()
                .all(|f| f.app.id != "editor.desktop")
        );
        // A type nothing handles has no list.
        let none = Role {
            name: "None",
            types: &["x-halfling-test/nothing"],
        };
        assert!(handlers(&none).is_empty());

        let zeta = found.iter().find(|f| f.app.id == "zeta.desktop").unwrap();
        for kind in defaults::types_to_set(web, &zeta.app) {
            zeta.info.set_as_default_for_type(kind).unwrap();
        }
        assert_eq!(current(web).as_deref(), Some("zeta.desktop"));
    }
}
