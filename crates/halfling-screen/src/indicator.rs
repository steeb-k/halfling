//! The fingerprint and face indicators.

use adw::prelude::*;
use halfling_auth::indicator::{Indicator, Look};

/// Whether an indicator now answers something the person did.
pub fn speaks_up(before: &Option<Indicator>, now: &Option<Indicator>) -> bool {
    before.is_some()
        && before != now
        && now
            .as_ref()
            .is_some_and(|now| matches!(now.look, Look::Retry | Look::Failed))
}

pub struct IndicatorRow {
    pub row: gtk::Box,
    icon: gtk::Image,
    label: gtk::Label,
}

impl IndicatorRow {
    pub fn new(icon_name: &str) -> Self {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        row.set_halign(gtk::Align::Center);
        row.set_visible(false);
        let icon = gtk::Image::from_icon_name(icon_name);
        icon.set_accessible_role(gtk::AccessibleRole::Presentation);
        let label = gtk::Label::new(None);
        label.set_wrap(true);
        label.set_max_width_chars(40);
        row.append(&icon);
        row.append(&label);
        Self { row, icon, label }
    }

    pub fn show(&self, indicator: Option<&Indicator>) {
        self.row.set_visible(indicator.is_some());
        let Some(indicator) = indicator else { return };
        self.label.set_text(&indicator.text);
        for (class, on) in [
            ("dim-label", indicator.look == Look::Stopped),
            ("success", false),
            ("warning", indicator.look == Look::Retry),
            ("error", indicator.look == Look::Failed),
            ("accent", indicator.look == Look::Busy),
        ] {
            if on {
                self.icon.add_css_class(class);
            } else {
                self.icon.remove_css_class(class);
            }
        }
    }
}
