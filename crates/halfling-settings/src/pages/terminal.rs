//! The dropdown terminal. It reads the config itself and applies it to the
//! tabs that are open.

use std::rc::Rc;

use adw::prelude::*;
use halfling_config::{CursorShape, TerminalAnimation};
use halfling_ipc::Response;
use halfling_ipc::terminal::{self, TerminalRequest};

use super::View;
use crate::bind::{Group, Kind, Options, Setting};
use crate::shell;
use crate::store::Store;

pub const GENERAL: &[Setting] = &[
    Setting {
        key: &["terminal", "enabled"],
        title: "Dropdown terminal",
        subtitle: "Slides down with Mod+Ctrl+Grave",
        kind: Kind::Switch {
            get: |config| config.terminal.enabled,
        },
    },
    Setting {
        key: &["terminal", "caps_lock"],
        title: "Open with Caps Lock",
        subtitle: "Caps Lock then no longer locks capitals; a Menu key does the same",
        kind: Kind::Switch {
            get: |config| config.terminal.caps_lock,
        },
    },
    Setting {
        key: &["terminal", "command"],
        title: "Command",
        subtitle: "Empty runs your login shell; quotes group words, and no shell reads it",
        kind: Kind::Words {
            get: |config| config.terminal.command.clone(),
        },
    },
    Setting {
        key: &["terminal", "output"],
        title: "Display",
        subtitle: "`focused`, or a connector such as eDP-1",
        kind: Kind::Text {
            get: |config| config.terminal.output.clone(),
        },
    },
    Setting {
        key: &["terminal", "hide_on_focus_loss"],
        title: "Hide when another window is used",
        subtitle: "",
        kind: Kind::Switch {
            get: |config| config.terminal.hide_on_focus_loss,
        },
    },
    Setting {
        key: &["terminal", "confirm_multiline_paste"],
        title: "Ask before pasting several lines",
        subtitle: "Where they would run one by one; also stops pasting with a middle click",
        kind: Kind::Switch {
            get: |config| config.terminal.confirm_multiline_paste,
        },
    },
    Setting {
        key: &["terminal", "bell_notification"],
        title: "Notify of a bell",
        subtitle: "When the terminal is hidden",
        kind: Kind::Switch {
            get: |config| config.terminal.bell_notification,
        },
    },
];

pub const SIZE: &[Setting] = &[
    Setting {
        key: &["terminal", "height"],
        title: "Height",
        subtitle: "Percent of the display",
        kind: Kind::Number {
            min: 20,
            max: 100,
            step: 5,
            get: |config| config.terminal.height,
        },
    },
    Setting {
        key: &["terminal", "width"],
        title: "Width",
        subtitle: "Percent of the display; less than 100 is centered",
        kind: Kind::Number {
            min: 30,
            max: 100,
            step: 5,
            get: |config| config.terminal.width,
        },
    },
    Setting {
        key: &["terminal", "over_bar"],
        title: "Cover the bar",
        subtitle: "Start at the top edge of the display",
        kind: Kind::Switch {
            get: |config| config.terminal.over_bar,
        },
    },
];

pub const MOTION: &[Setting] = &[
    Setting {
        key: &["terminal", "animation"],
        title: "Animation",
        subtitle: "With animations off in the system, a slide is a fade",
        kind: Kind::Choice {
            options: Options::Fixed(&[("slide", "Slide"), ("fade", "Fade"), ("none", "None")]),
            get: |config| {
                match config.terminal.animation {
                    TerminalAnimation::Slide => "slide",
                    TerminalAnimation::Fade => "fade",
                    TerminalAnimation::None => "none",
                }
                .into()
            },
        },
    },
    Setting {
        key: &["terminal", "stiffness"],
        title: "Slide stiffness",
        subtitle: "Higher is quicker",
        kind: Kind::Number {
            min: 100,
            max: 5000,
            step: 100,
            get: |config| config.terminal.stiffness,
        },
    },
];

pub const LOOK: &[Setting] = &[
    Setting {
        key: &["terminal", "font"],
        title: "Font",
        subtitle: "",
        kind: Kind::Choice {
            options: Options::Fonts,
            get: |config| config.terminal.font.clone(),
        },
    },
    Setting {
        key: &["terminal", "font_size"],
        title: "Font size",
        subtitle: "Points",
        kind: Kind::Number {
            min: 6,
            max: 48,
            step: 1,
            get: |config| config.terminal.font_size,
        },
    },
    Setting {
        key: &["terminal", "opacity"],
        title: "Background opacity",
        subtitle: "Percent; text stays solid, and high contrast keeps it at 100",
        kind: Kind::Number {
            min: 30,
            max: 100,
            step: 5,
            get: |config| config.terminal.opacity,
        },
    },
    Setting {
        key: &["terminal", "blur"],
        title: "Blur behind",
        subtitle: "Where the background is less than fully opaque",
        kind: Kind::Switch {
            get: |config| config.terminal.blur,
        },
    },
    Setting {
        key: &["terminal", "blur_strength"],
        title: "Blur strength",
        subtitle: "Applies to all blur niri draws; 5 is niri's own",
        kind: Kind::Number {
            min: 1,
            max: 10,
            step: 1,
            get: |config| config.terminal.blur_strength,
        },
    },
    Setting {
        key: &["terminal", "padding"],
        title: "Padding",
        subtitle: "Pixels around the text",
        kind: Kind::Number {
            min: 0,
            max: 64,
            step: 2,
            get: |config| config.terminal.padding,
        },
    },
    Setting {
        key: &["terminal", "cursor_shape"],
        title: "Cursor",
        subtitle: "",
        kind: Kind::Choice {
            options: Options::Fixed(&[
                ("block", "Block"),
                ("ibeam", "Bar"),
                ("underline", "Underline"),
            ]),
            get: |config| {
                match config.terminal.cursor_shape {
                    CursorShape::Block => "block",
                    CursorShape::Ibeam => "ibeam",
                    CursorShape::Underline => "underline",
                }
                .into()
            },
        },
    },
    Setting {
        key: &["terminal", "cursor_blink"],
        title: "Cursor blinks",
        subtitle: "",
        kind: Kind::Switch {
            get: |config| config.terminal.cursor_blink,
        },
    },
    Setting {
        key: &["terminal", "bold_is_bright"],
        title: "Bold text in bright colors",
        subtitle: "",
        kind: Kind::Switch {
            get: |config| config.terminal.bold_is_bright,
        },
    },
];

pub const SCROLLBACK: &[Setting] = &[
    Setting {
        key: &["terminal", "scrollback"],
        title: "Scrollback lines",
        subtitle: "Kept in each tab",
        kind: Kind::Number {
            min: 0,
            max: 1_000_000,
            step: 1000,
            get: |config| config.terminal.scrollback,
        },
    },
    Setting {
        key: &["terminal", "scrollback_unlimited"],
        title: "Unlimited scrollback",
        subtitle: "Warning: a program that prints without end can fill the memory or the disk",
        kind: Kind::Switch {
            get: |config| config.terminal.scrollback_unlimited,
        },
    },
];

pub fn settings() -> impl Iterator<Item = &'static Setting> {
    [GENERAL, SIZE, MOTION, LOOK, SCROLLBACK]
        .into_iter()
        .flatten()
}

/// A row that plays the slide on the real terminal.
fn try_it(group: &adw::PreferencesGroup) {
    let row = adw::ActionRow::new();
    row.set_title("Try the animation");
    let button = gtk::Button::with_label("Try It");
    button.set_valign(gtk::Align::Center);
    crate::bind::named(&button, "Try the animation");
    row.add_suffix(&button);
    row.set_activatable_widget(Some(&button));
    group.add(&row);
    let target = row.downgrade();
    button.connect_clicked(move |_| {
        let target = target.clone();
        shell::background(
            || {
                let socket = terminal::socket_path().ok_or("XDG_RUNTIME_DIR is not set")?;
                terminal::send(&socket, TerminalRequest::Preview, terminal::start_unit)
            },
            move |answer| {
                let said = match answer {
                    Ok(Response::Error { message } | Response::Unavailable { message })
                    | Err(message) => message,
                    Ok(_) => String::new(),
                };
                if let Some(row) = target.upgrade() {
                    row.set_subtitle(&gtk::glib::markup_escape_text(&said));
                }
            },
        );
    });
}

pub fn build(store: &Rc<Store>, written: Rc<dyn Fn()>) -> View {
    let page = adw::PreferencesPage::new();
    let groups: Vec<_> = [
        ("", GENERAL),
        ("Size", SIZE),
        ("Animation", MOTION),
        ("Look", LOOK),
        ("Scrollback", SCROLLBACK),
    ]
    .into_iter()
    .map(|(title, settings)| {
        let group = Group::new(store, title, written.clone());
        group.add_all(settings);
        if title == "Look" && !halfling_niri::blur::offered() {
            for key in [&["terminal", "blur"], &["terminal", "blur_strength"]] {
                group.unavailable(
                    key,
                    "Unavailable: needs a compositor that blurs, such as niri 26.04 or later",
                );
            }
        }
        if title == "Animation" {
            try_it(&group.widget);
        }
        page.add(&group.widget);
        group
    })
    .collect();
    View::groups(&page, groups)
}
