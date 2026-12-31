//! Versions, files and what became of niri's config.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use adw::prelude::*;
use halfling_config::logo::Lockup;
use halfling_niri::{Entry, Niri, Outcome, Record};
use halfling_screen::logo::Logo;

use crate::bind::{Kind, Setting};
use crate::shell;
use crate::store::Store;

pub const SETTINGS: &[Setting] = &[Setting {
    key: &["niri", "manage"],
    title: "Let halfling write niri's config",
    subtitle: "Off leaves niri's files alone, so these settings no longer reach niri",
    kind: Kind::Switch {
        get: |config| config.niri.manage,
    },
}];

const WEBSITE: &str = "https://github.com/steeb-k/halfling";

pub struct About {
    pub widget: adw::PreferencesPage,
    store: Rc<Store>,
    logo: Logo,
    shell: adw::ActionRow,
    niri: adw::ActionRow,
    system: adw::ActionRow,
    user: adw::ActionRow,
    style: adw::ActionRow,
    managed: adw::ActionRow,
    last: adw::ActionRow,
    /// niri does not change under us; ask until it answers.
    niri_version: Rc<RefCell<Option<String>>>,
}

fn row(group: &adw::PreferencesGroup, title: &str) -> adw::ActionRow {
    let row = adw::ActionRow::new();
    row.set_title(title);
    row.set_use_markup(false);
    row.set_subtitle_selectable(true);
    row.add_css_class("property");
    group.add(&row);
    row
}

fn group(page: &adw::PreferencesPage, title: &str) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::new();
    group.set_title(title);
    page.add(&group);
    group
}

impl About {
    pub fn new(store: &Rc<Store>) -> Self {
        let widget = adw::PreferencesPage::new();
        let accent = store.loaded().config.appearance.accent;
        let logo = Logo::new(Lockup::Horizontal, 260, accent);
        logo.widget.set_margin_top(12);
        logo.widget.set_margin_bottom(12);
        let top = adw::PreferencesGroup::new();
        top.add(&logo.widget);
        widget.add(&top);
        let versions = group(&widget, "Versions");
        row(&versions, "Settings version").set_subtitle(env!("CARGO_PKG_VERSION"));
        let shell = row(&versions, "Shell version");
        let niri = row(&versions, "niri version");
        row(&versions, "License").set_subtitle("GPL-3.0-or-later");
        let website = row(&versions, "Website");
        website.set_subtitle(WEBSITE);
        website.set_subtitle_selectable(false);
        website.set_activatable(true);
        website.add_suffix(&gtk::Image::from_icon_name("adw-external-link-symbolic"));
        website.connect_activated(|row| {
            let window = row.root().and_downcast::<gtk::Window>();
            gtk::UriLauncher::new(WEBSITE).launch(
                window.as_ref(),
                gtk::gio::Cancellable::NONE,
                |result| {
                    if let Err(error) = result {
                        log::warn!("cannot open {WEBSITE}: {error}");
                    }
                },
            );
        });
        let files = group(&widget, "Config files");
        let system = row(&files, "System");
        let user = row(&files, "User");
        let style = row(&files, "User stylesheet");
        let generation = group(&widget, "niri config");
        let managed = row(&generation, "Managed by halfling");
        let last = row(&generation, "Last generation");
        let about = Self {
            widget,
            store: store.clone(),
            logo,
            shell,
            niri,
            system,
            user,
            style,
            managed,
            last,
            niri_version: Rc::default(),
        };
        about.shell.set_subtitle("not running");
        about.niri.set_subtitle("unknown");
        about
    }

    pub fn set_shell(&self, version: Option<String>) {
        self.shell
            .set_subtitle(version.as_deref().unwrap_or("not running"));
    }

    /// The accent may have changed.
    pub fn show_accent(&self) {
        let accent = self.store.loaded().config.appearance.accent;
        self.logo.set_accent(accent);
    }

    pub fn refresh(&self) {
        self.show_accent();
        let paths = self.store.paths();
        let file = |path: Option<&Path>| match path {
            Some(path) if path.exists() => path.display().to_string(),
            Some(path) => format!("{} (missing)", path.display()),
            None => "none (HOME is not set)".into(),
        };
        self.system.set_subtitle(&file(Some(&paths.system)));
        self.user.set_subtitle(&file(paths.user.as_deref()));
        self.style.set_subtitle(&file(paths.style.as_deref()));

        let manage = self.store.loaded().config.niri.manage;
        let managed = match paths.niri.as_deref().map(halfling_niri::entry_owner) {
            _ if !manage => "No: niri.manage is false",
            Some(Entry::Ours) => "Yes",
            Some(Entry::Foreign) => "No: config.kdl is not halfling's",
            Some(Entry::Missing) | None => "Not yet: there is no config.kdl",
        };
        self.managed.set_subtitle(managed);
        let last = paths
            .state
            .as_deref()
            .and_then(halfling_niri::last_record)
            .map_or_else(|| "none recorded".into(), |record| describe(&record));
        self.last.set_subtitle(&last);

        if self.niri_version.borrow().is_none() {
            let (row, known) = (self.niri.clone(), self.niri_version.clone());
            shell::background(
                || {
                    let niri = Niri::from_env();
                    let version = niri.version()?;
                    // Only halfling's patched niri answers with anything.
                    let patched = niri.features()? != halfling_niri::Features::default();
                    Ok::<_, std::io::Error>(if patched {
                        format!("{version}, with halfling's patches")
                    } else {
                        format!("{version}, unpatched")
                    })
                },
                move |version| match version {
                    Ok(version) => {
                        row.set_subtitle(&version);
                        known.replace(Some(version));
                    }
                    Err(error) => row.set_subtitle(&format!("unknown: {error}")),
                },
            );
        }
    }
}

fn describe(record: &Record) -> String {
    let outcome = match &record.outcome {
        Outcome::Installed { changed, validated } => {
            let what = if changed.is_empty() {
                "up to date".to_owned()
            } else {
                format!("wrote {}", changed.join(", "))
            };
            if *validated {
                format!("Accepted by niri; {what}")
            } else {
                format!("Not checked, niri was not found; {what}")
            }
        }
        Outcome::UserError { error, .. } => {
            format!("user.kdl has an error and is left out: {error}")
        }
        Outcome::Failed { error, fallback } => {
            let kept = if *fallback {
                "the built-in defaults were installed"
            } else {
                "the files were kept"
            };
            format!("Failed, {kept}: {error}")
        }
        Outcome::Unmanaged => "Nothing written: config.kdl is not halfling's".into(),
        Outcome::Disabled => "Nothing written: niri.manage is false".into(),
        Outcome::Kept { errors } => format!("Files kept, a config file is rejected: {errors}"),
        Outcome::RulesRejected { rejected, .. } => {
            let rules: Vec<_> = rejected
                .iter()
                .map(|rule| format!("\"{}\": {}", rule.name, rule.error))
                .collect();
            format!("Window rules left out: {}", rules.join("; "))
        }
    };
    format!("{outcome}\n{} by {}", record.time, record.source)
}
