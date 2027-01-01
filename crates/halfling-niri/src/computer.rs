//! The computer's own keyboard, from `org.freedesktop.locale1`.
//!
//! niri asks for it only when its config has no `xkb` setting at all. So with
//! no layout chosen but anything else set (an option, say), what halfling
//! writes has to carry the computer's layout itself.

use std::collections::HashMap;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use glib::Variant;
use glib::variant::ToVariant;
use halfling_config::niri::Keyboard;
use halfling_config::xkb::split_options;

/// The longest the bus is waited for.
const PATIENCE: Duration = Duration::from_secs(1);

const NAME: &str = "org.freedesktop.locale1";

/// The keyboard as set for the whole computer, as xkb writes it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Computer {
    pub layout: String,
    pub variant: String,
    pub model: String,
    pub options: String,
}

/// Fills in `keyboard` where it leaves the layout to the computer and still
/// sets something else. `read` is asked only then; without an answer, or with
/// no layout in it, `keyboard` stays as it was.
///
/// The computer's options come first, then `keyboard`'s. A model set in
/// `keyboard` stands.
pub fn fill(keyboard: &mut Keyboard, read: &dyn Fn() -> Option<Computer>) {
    let sets_something =
        !(keyboard.variant.is_empty() && keyboard.options.is_empty() && keyboard.model.is_empty());
    if !keyboard.layout.is_empty() || !sets_something {
        return;
    }
    let Some(computer) = read().filter(|computer| !computer.layout.is_empty()) else {
        return;
    };
    keyboard.options = merged(&computer.options, &keyboard.options);
    keyboard.layout = computer.layout;
    keyboard.variant = computer.variant;
    if keyboard.model.is_empty() {
        keyboard.model = computer.model;
    }
}

/// `theirs` followed by `ours`, each once.
fn merged(theirs: &str, ours: &str) -> String {
    let ours = split_options(ours);
    // Caps Lock does one thing only, and which of two settings would win is
    // not decided by their order here. Ours must.
    let caps = ours.iter().any(|option| option.starts_with("caps:"));
    let theirs = split_options(theirs)
        .into_iter()
        .filter(|option| !(caps && gives_caps_lock_away(option)));
    let mut all: Vec<String> = Vec::new();
    for option in theirs.chain(ours.iter().cloned()) {
        if !all.contains(&option) {
            all.push(option);
        }
    }
    all.join(",")
}

/// Whether an option makes Caps Lock something else, from any of its groups.
/// Those that need another key held with it (`grp:shift_caps_toggle`) leave
/// the key itself alone.
fn gives_caps_lock_away(option: &str) -> bool {
    const WHOLE: [&str; 7] = [
        "ctrl:nocaps",
        "ctrl:swapcaps",
        "ctrl:hyper_capscontrol",
        "ctrl:grouptoggle_capscontrol",
        "grp:caps_toggle",
        "grp:caps_switch",
        "grp:caps_select",
    ];
    const STARTS: [&str; 4] = [
        "caps:",
        "compose:caps",
        "lv3:caps_switch",
        "lv5:caps_switch",
    ];
    WHOLE.contains(&option) || STARTS.iter().any(|start| option.starts_with(start))
}

/// Asks the system bus. `None` if it does not answer in time.
pub fn read() -> Option<Computer> {
    let (send, receive) = mpsc::channel();
    // Connecting has no time limit of its own.
    let spawned = thread::Builder::new()
        .name("locale1".into())
        .spawn(move || drop(send.send(ask())));
    if let Err(error) = spawned {
        log::warn!("cannot ask for the computer's keyboard: {error}");
        return None;
    }
    match receive.recv_timeout(PATIENCE) {
        Ok(Ok(computer)) => computer,
        Ok(Err(error)) => {
            log::warn!("cannot ask for the computer's keyboard: {error}");
            None
        }
        Err(_) => {
            log::warn!("{NAME} did not answer in time");
            None
        }
    }
}

fn ask() -> Result<Option<Computer>, glib::Error> {
    let bus = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE)?;
    let reply = bus.call_sync(
        Some(NAME),
        "/org/freedesktop/locale1",
        "org.freedesktop.DBus.Properties",
        "GetAll",
        Some(&(NAME,).to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        i32::try_from(PATIENCE.as_millis()).unwrap_or(1000),
        gio::Cancellable::NONE,
    )?;
    Ok(from_reply(&reply))
}

/// Reads the answer to `GetAll`, `(a{sv})`.
fn from_reply(reply: &Variant) -> Option<Computer> {
    let (properties,) = reply.get::<(HashMap<String, Variant>,)>()?;
    let text = |name: &str| {
        properties
            .get(name)
            .and_then(|value| value.str())
            .unwrap_or_default()
            .to_owned()
    };
    Some(Computer {
        layout: text("X11Layout"),
        variant: text("X11Variant"),
        model: text("X11Model"),
        options: text("X11Options"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keyboard(layout: &str, options: &str) -> Keyboard {
        Keyboard {
            layout: layout.into(),
            options: options.into(),
            ..Keyboard::default()
        }
    }

    fn german() -> Computer {
        Computer {
            layout: "de,us".into(),
            variant: "nodeadkeys,".into(),
            model: "pc105".into(),
            options: "grp:alt_shift_toggle,compose:ralt".into(),
        }
    }

    fn filled(mut keyboard: Keyboard, computer: Option<Computer>) -> Keyboard {
        fill(&mut keyboard, &|| computer.clone());
        keyboard
    }

    #[test]
    fn a_chosen_layout_or_nothing_set_asks_nobody() {
        for (layout, options) in [("fr", ""), ("fr", "caps:menu"), ("", "")] {
            let mut kept = keyboard(layout, options);
            fill(&mut kept, &|| panic!("asked"));
            assert_eq!(kept, keyboard(layout, options));
        }
    }

    #[test]
    fn options_without_a_layout_carry_the_computers() {
        // Caps Lock for the terminal.
        let found = filled(keyboard("", "caps:menu"), Some(german()));
        assert_eq!(found.layout, "de,us");
        assert_eq!(found.variant, "nodeadkeys,");
        assert_eq!(found.model, "pc105");
        assert_eq!(found.options, "grp:alt_shift_toggle,compose:ralt,caps:menu");
    }

    #[test]
    fn a_variant_or_model_alone_counts_as_set() {
        let mut model = keyboard("", "");
        model.model = "pc104".into();
        let found = filled(model, Some(german()));
        assert_eq!(
            (found.layout.as_str(), found.model.as_str()),
            ("de,us", "pc104")
        );
        assert_eq!(found.options, german().options);

        let mut variant = keyboard("", "");
        variant.variant = "dvorak".into();
        let found = filled(variant, Some(german()));
        assert_eq!(found.variant, "nodeadkeys,");
    }

    #[test]
    fn without_the_computers_layout_it_stays_as_it_was() {
        let none = Computer {
            layout: String::new(),
            ..german()
        };
        for computer in [None, Some(none)] {
            let kept = filled(keyboard("", "caps:menu"), computer);
            assert_eq!(kept, keyboard("", "caps:menu"));
        }
    }

    #[test]
    fn overlapping_options_appear_once() {
        let computer = Computer {
            options: "compose:ralt, grp:alt_shift_toggle,compose:ralt".into(),
            ..german()
        };
        let found = filled(
            keyboard("", "grp:alt_shift_toggle,lv3:ralt_switch"),
            Some(computer),
        );
        assert_eq!(
            found.options,
            "compose:ralt,grp:alt_shift_toggle,lv3:ralt_switch"
        );
    }

    #[test]
    fn our_caps_lock_setting_replaces_the_computers() {
        let computer = "caps:escape,ctrl:nocaps,ctrl:swapcaps,compose:ralt";
        assert_eq!(merged(computer, "caps:menu"), "compose:ralt,caps:menu");
        assert_eq!(
            merged(computer, "lv3:ralt_switch"),
            format!("{computer},lv3:ralt_switch")
        );
        let others =
            "grp:caps_toggle,compose:caps-altgr,lv3:caps_switch_latch,grp:shift_caps_toggle";
        assert_eq!(
            merged(others, "caps:menu"),
            "grp:shift_caps_toggle,caps:menu"
        );
    }

    #[test]
    fn the_rendered_block() {
        let mut niri = halfling_config::niri::Niri::default();
        niri.input.keyboard = keyboard("", "caps:menu");
        fill(&mut niri.input.keyboard, &|| Some(german()));
        let files = crate::render(&niri, None, false).unwrap();
        let text = &files["halfling/input.kdl"];
        for line in [
            "layout \"de,us\"",
            "variant \"nodeadkeys,\"",
            "model \"pc105\"",
            "options \"grp:alt_shift_toggle,compose:ralt,caps:menu\"",
        ] {
            assert!(text.contains(line), "{line}: {text}");
        }
        niri.input.keyboard = keyboard("", "");
        let files = crate::render(&niri, None, false).unwrap();
        assert!(!files["halfling/input.kdl"].contains("xkb"));
    }

    #[test]
    fn the_answer_is_read() {
        let mut properties = HashMap::new();
        properties.insert("X11Layout".to_owned(), "de".to_variant());
        properties.insert("X11Options".to_owned(), "compose:ralt".to_variant());
        properties.insert("VConsoleKeymap".to_owned(), "de".to_variant());
        assert_eq!(
            from_reply(&(properties,).to_variant()),
            Some(Computer {
                layout: "de".into(),
                options: "compose:ralt".into(),
                ..Computer::default()
            })
        );
        assert_eq!(from_reply(&"no".to_variant()), None);
    }
}
