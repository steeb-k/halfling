//! The mouse, the pointer and its look. The touchpad has a group of its own on
//! the Gestures page.

use std::rc::Rc;

use adw::prelude::*;
use halfling_config::Config;
use halfling_config::niri::AccelProfile;

use super::View;
use crate::bind::{Group, Kind, Options, Setting};
use crate::store::Store;

macro_rules! setting {
    ($title:expr, $subtitle:expr, $kind:expr, $($key:expr),+) => {
        Setting {
            key: &[$($key),+],
            title: $title,
            subtitle: $subtitle,
            kind: $kind,
        }
    };
}

pub const MOUSE: &[Setting] = &[
    setting!(
        "Pointer speed",
        "-1 is slowest, 1 fastest",
        Kind::Optional {
            min: -1.0,
            max: 1.0,
            step: 0.1,
            digits: 2,
            rest: 0.0,
            get: |c| c.niri.input.mouse.accel_speed,
        },
        "niri",
        "input",
        "mouse",
        "accel_speed"
    ),
    setting!(
        "Acceleration",
        "",
        Kind::Choice {
            options: Options::Fixed(&[
                ("default", "niri's default"),
                ("adaptive", "Adaptive"),
                ("flat", "Flat"),
            ]),
            get: profile,
        },
        "niri",
        "input",
        "mouse",
        "accel_profile"
    ),
    setting!(
        "Natural scrolling",
        "Content follows the wheel",
        Kind::Switch {
            get: |c| c.niri.input.mouse.natural_scroll
        },
        "niri",
        "input",
        "mouse",
        "natural_scroll"
    ),
    setting!(
        "Scroll speed",
        "1 is as the mouse sends it",
        Kind::Optional {
            min: 0.1,
            max: 5.0,
            step: 0.1,
            digits: 2,
            rest: 1.0,
            get: |c| c.niri.input.mouse.scroll_factor,
        },
        "niri",
        "input",
        "mouse",
        "scroll_factor"
    ),
    setting!(
        "Left handed",
        "Swaps the buttons",
        Kind::Switch {
            get: |c| c.niri.input.mouse.left_handed
        },
        "niri",
        "input",
        "mouse",
        "left_handed"
    ),
    setting!(
        "Both buttons for middle click",
        "",
        Kind::Switch {
            get: |c| c.niri.input.mouse.middle_emulation
        },
        "niri",
        "input",
        "mouse",
        "middle_emulation"
    ),
];

pub const FOCUS: &[Setting] = &[
    setting!(
        "Focus follows the pointer",
        "The window under the pointer takes the keyboard",
        Kind::Switch {
            get: |c| c.niri.input.focus_follows_mouse
        },
        "niri",
        "input",
        "focus_follows_mouse"
    ),
    setting!(
        "Pointer follows the focus",
        "The pointer jumps to the window that takes the focus",
        Kind::Switch {
            get: |c| c.niri.input.warp_mouse_to_focus
        },
        "niri",
        "input",
        "warp_mouse_to_focus"
    ),
];

pub const POINTER: &[Setting] = &[
    setting!(
        "Cursor theme",
        "",
        Kind::Choice {
            options: Options::CursorThemes,
            get: |c| c.niri.cursor.theme.clone(),
        },
        "niri",
        "cursor",
        "theme"
    ),
    setting!(
        "Cursor size",
        "In logical pixels",
        Kind::Number {
            min: 1,
            max: 255,
            step: 4,
            get: |c| c.niri.cursor.size
        },
        "niri",
        "cursor",
        "size"
    ),
    setting!(
        "Hide while typing",
        "",
        Kind::Switch {
            get: |c| c.niri.cursor.hide_when_typing
        },
        "niri",
        "cursor",
        "hide_when_typing"
    ),
    setting!(
        "Hide when idle after",
        "Milliseconds without movement",
        Kind::Optional {
            min: 100.0,
            max: 600_000.0,
            step: 500.0,
            digits: 0,
            rest: 5000.0,
            get: |c| c.niri.cursor.hide_after_inactive_ms.map(f64::from),
        },
        "niri",
        "cursor",
        "hide_after_inactive_ms"
    ),
];

fn profile(config: &Config) -> String {
    match config.niri.input.mouse.accel_profile {
        AccelProfile::Default => "default",
        AccelProfile::Adaptive => "adaptive",
        AccelProfile::Flat => "flat",
    }
    .into()
}

pub fn settings() -> impl Iterator<Item = &'static Setting> {
    [MOUSE, FOCUS, POINTER].into_iter().flatten()
}

pub fn build(store: &Rc<Store>, written: Rc<dyn Fn()>) -> View {
    let page = adw::PreferencesPage::new();
    let groups: Vec<_> = [("Mouse", MOUSE), ("Focus", FOCUS), ("Pointer", POINTER)]
        .into_iter()
        .map(|(title, settings)| {
            let group = Group::new(store, title, written.clone());
            group.add_all(settings);
            page.add(&group.widget);
            group
        })
        .collect();
    View::groups(&page, groups)
}
