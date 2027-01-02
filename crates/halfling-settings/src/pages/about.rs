//! Versions, and what this computer is.

use std::rc::Rc;

use adw::prelude::*;
use halfling_config::logo::Lockup;
use halfling_screen::logo::Logo;

use crate::bind::Setting;
use crate::shell;
use crate::store::Store;
use crate::sysinfo;

/// Nothing here is a setting.
pub const SETTINGS: &[Setting] = &[];

const WEBSITE: &str = "https://github.com/steeb-k/halfling";

pub struct About {
    pub widget: adw::PreferencesPage,
    store: Rc<Store>,
    logo: Logo,
    shell: adw::ActionRow,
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

        // The computer does not change under us: read it once.
        let computer = group(&widget, "This computer");
        shell::background(sysinfo::read, move |facts| {
            for (name, value) in facts {
                row(&computer, name).set_subtitle(&value);
            }
        });

        let about = Self {
            widget,
            store: store.clone(),
            logo,
            shell,
        };
        about.shell.set_subtitle("not running");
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
}
