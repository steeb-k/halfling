//! The Touchpad group: the touchpad's own settings, which need no patches.
//! Every one has a value halfling chose, and a `touchpad` section in
//! `user.kdl` replaces them all.

use std::rc::Rc;

use halfling_config::Config;
use halfling_config::niri::{AccelProfile, ClickMethod, ScrollMethod, TapButtonMap};

use crate::bind::{Group, Kind, Options, Setting};
use crate::store::Store;

macro_rules! setting {
    ($name:literal, $title:expr, $subtitle:expr, $kind:expr) => {
        Setting {
            key: &["niri", "input", "touchpad", $name],
            title: $title,
            subtitle: $subtitle,
            kind: $kind,
        }
    };
}

pub const SETTINGS: &[Setting] = &[
    setting!(
        "accel_speed",
        "Pointer speed",
        "",
        Kind::Slider {
            min: -1.0,
            max: 1.0,
            step: 0.1,
            digits: 1,
            unit: "",
            get: |c| c.niri.input.touchpad.accel_speed,
        }
    ),
    setting!(
        "scroll_factor",
        "Scroll speed",
        "",
        Kind::Slider {
            min: 0.1,
            max: 3.0,
            step: 0.1,
            digits: 1,
            unit: "\u{d7}",
            get: |c| c.niri.input.touchpad.scroll_factor,
        }
    ),
    setting!(
        "tap",
        "Tap to click",
        "Tap the touchpad instead of pressing it",
        Kind::Switch {
            get: |c| c.niri.input.touchpad.tap
        }
    ),
    setting!(
        "natural_scroll",
        "Natural scrolling",
        "Content follows your fingers",
        Kind::Switch {
            get: |c| c.niri.input.touchpad.natural_scroll
        }
    ),
    setting!(
        "click_method",
        "Right click",
        "Press with two fingers, or in the bottom right corner",
        Kind::Choice {
            options: Options::Fixed(&[
                ("clickfinger", "Two fingers"),
                ("button-areas", "Bottom right corner"),
            ]),
            get: click_method,
        }
    ),
    setting!(
        "dwt",
        "Ignore while typing",
        "Keeps a palm from moving the pointer",
        Kind::Switch {
            get: |c| c.niri.input.touchpad.dwt
        }
    ),
    setting!(
        "dwtp",
        "Ignore while using the pointing stick",
        "",
        Kind::Switch {
            get: |c| c.niri.input.touchpad.dwtp
        }
    ),
    setting!(
        "drag",
        "Tap and drag",
        "Tap, then drag with the same finger",
        Kind::Switch {
            get: |c| c.niri.input.touchpad.drag
        }
    ),
    setting!(
        "drag_lock",
        "Drag lock",
        "Keeps dragging when you lift your finger for a moment",
        Kind::Switch {
            get: |c| c.niri.input.touchpad.drag_lock
        }
    ),
    setting!(
        "accel_profile",
        "Acceleration",
        "Adaptive moves the pointer farther when you move it faster",
        Kind::Choice {
            options: Options::Fixed(&[("adaptive", "Adaptive"), ("flat", "Flat")]),
            get: accel_profile,
        }
    ),
    setting!(
        "scroll_method",
        "Scroll with",
        "",
        Kind::Choice {
            options: Options::Fixed(&[
                ("two-finger", "Two fingers"),
                ("edge", "The edge"),
                ("no-scroll", "Nothing"),
            ]),
            get: scroll_method,
        }
    ),
    setting!(
        "tap_button_map",
        "Tap with two and three fingers",
        "",
        Kind::Choice {
            options: Options::Fixed(&[
                ("left-right-middle", "Right click, then middle click"),
                ("left-middle-right", "Middle click, then right click"),
            ]),
            get: tap_button_map,
        }
    ),
    setting!(
        "left_handed",
        "Left handed",
        "Swaps the buttons",
        Kind::Switch {
            get: |c| c.niri.input.touchpad.left_handed
        }
    ),
    setting!(
        "disabled_on_external_mouse",
        "Ignore when a mouse is plugged in",
        "",
        Kind::Switch {
            get: |c| c.niri.input.touchpad.disabled_on_external_mouse
        }
    ),
    setting!(
        "middle_emulation",
        "Both buttons for middle click",
        "",
        Kind::Switch {
            get: |c| c.niri.input.touchpad.middle_emulation
        }
    ),
];

fn click_method(config: &Config) -> String {
    match config.niri.input.touchpad.click_method {
        ClickMethod::ButtonAreas => "button-areas",
        ClickMethod::Clickfinger => "clickfinger",
    }
    .into()
}

fn accel_profile(config: &Config) -> String {
    match config.niri.input.touchpad.accel_profile {
        AccelProfile::Adaptive => "adaptive",
        AccelProfile::Flat => "flat",
    }
    .into()
}

fn scroll_method(config: &Config) -> String {
    match config.niri.input.touchpad.scroll_method {
        ScrollMethod::TwoFinger => "two-finger",
        ScrollMethod::Edge => "edge",
        ScrollMethod::NoScroll => "no-scroll",
    }
    .into()
}

fn tap_button_map(config: &Config) -> String {
    match config.niri.input.touchpad.tap_button_map {
        TapButtonMap::LeftRightMiddle => "left-right-middle",
        TapButtonMap::LeftMiddleRight => "left-middle-right",
    }
    .into()
}

/// The keys of `niri.input.touchpad` with a control here.
pub fn keys() -> impl Iterator<Item = &'static str> {
    SETTINGS.iter().map(|setting| setting.key[3])
}

/// The group, with a row for each of [`SETTINGS`].
pub fn group(store: &Rc<Store>, written: Rc<dyn Fn()>) -> Rc<Group> {
    let group = Group::new(store, "Touchpad", written);
    group.add_all(SETTINGS);
    group
}
