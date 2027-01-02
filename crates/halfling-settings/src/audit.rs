//! The audit: every key of the config has a control on a page, or is listed
//! here with the reason it has none.
//!
//! The sample below names every field of every section without `..`, so a new
//! key does not compile until it is added, and then the test fails until a
//! page takes it or an exception explains why none does.

use std::collections::BTreeMap;

use halfling_config::niri::*;
use halfling_config::*;
use halfling_ipc::SettingsPage;

use crate::pages;

/// Keys no page writes, and why.
const EXCEPTIONS: &[(&str, &str)] = &[
    (
        "niri.manage",
        "halfling owns niri's config; the switch is gone from the About page, and the key stays for \
         people who edit the file by hand",
    ),
    (
        "wallpaper.use_on_login",
        "the login screen reads the system's file alone: the switch is on the Login Screen page",
    ),
    (
        "wallpaper.directories",
        "the folders are managed in the shell's wallpaper browser, which the Wallpaper page opens",
    ),
    (
        "wallpaper.outputs",
        "a display's own picture is chosen in the wallpaper browser; the Wallpaper page shows it \
         and can drop it",
    ),
];

/// A config with every optional value said, so that none is left out when
/// written.
fn sample() -> Config {
    let d = Config::default();
    let ring = d.niri.layout.focus_ring.clone();
    let border = d.niri.layout.border.clone();
    Config {
        power: halfling_config::Power {
            button: PowerAction::Ask,
            suspend_key: PowerAction::Suspend,
            lid: PowerAction::Lock,
            lid_on_power: PowerAction::Nothing,
            lid_external_display: PowerAction::Nothing,
        },
        appearance: Appearance {
            color_scheme: d.appearance.color_scheme,
            font: d.appearance.font,
            accent: d.appearance.accent,
        },
        weather: Weather {
            city: d.weather.city,
            latitude: Some(1.5),
            longitude: Some(2.5),
            units: d.weather.units,
        },
        bar: Bar {
            enabled: true,
            position: d.bar.position,
            size: d.bar.size,
            start: d.bar.start,
            center: d.bar.center,
            end: d.bar.end,
            clock: Clock {
                timezone: d.bar.clock.timezone,
                format: d.bar.clock.format,
                format_vertical: d.bar.clock.format_vertical,
            },
        },
        audio: Audio { step: 5, max: 100 },
        brightness: Brightness { step: 5, min: 1 },
        osd: Osd {
            enabled: true,
            timeout_ms: 1500,
        },
        session: Session {
            lock_command: d.session.lock_command,
        },
        lock: Lock {
            fingerprint_max_attempts: 5,
            face_max_attempts: 3,
        },
        idle: Idle {
            lock_after: 1,
            display_off_after: 1,
            suspend_after: 1,
            lock_before_sleep: true,
            locked_display_off_after: 1,
        },
        greeter: Greeter {
            show_user_list: true,
            default_session: "x".into(),
            show_logo: true,
        },
        notifications: Notifications {
            position: d.notifications.position,
            timeout_ms: 5000,
            max_visible: 3,
            history_max: 50,
            hide_content: true,
            hide_content_apps: d.notifications.hide_content_apps,
        },
        launcher: Launcher {
            terminal: d.launcher.terminal,
            max_results: 10,
            show_actions: true,
            overview_search: false,
        },
        clipboard: Clipboard {
            enabled: true,
            persist: true,
            max_entries: d.clipboard.max_entries,
            max_text_bytes: d.clipboard.max_text_bytes,
            max_image_bytes: d.clipboard.max_image_bytes,
            images: true,
            keep_alive: true,
        },
        capture: Capture {
            directory: d.capture.directory,
            filename: d.capture.filename,
            video_directory: d.capture.video_directory,
            copy_to_clipboard: true,
            video_filename: d.capture.video_filename,
            video_format: d.capture.video_format,
            frame_rate: d.capture.frame_rate,
            max_minutes: d.capture.max_minutes,
            hide_notifications: true,
        },
        wallpaper: Wallpaper {
            enabled: true,
            path: d.wallpaper.path,
            path_dark: d.wallpaper.path_dark,
            seed: 3,
            fit: d.wallpaper.fit,
            color: d.wallpaper.color,
            in_overview_backdrop: true,
            directories: d.wallpaper.directories,
            use_on_lock: true,
            use_on_login: true,
            outputs: d.wallpaper.outputs,
        },
        gestures: Gestures {
            enabled: true,
            layout: d.gestures.layout,
            swap_directions: false,
            indicator: false,
            lock_volume: false,
            lock_repeat_distance: 50,
            distance: d.gestures.distance,
            apps: d.gestures.apps,
        },
        terminal: Terminal {
            enabled: true,
            caps_lock: false,
            command: vec!["x".into()],
            height: 50,
            width: 100,
            over_bar: false,
            hide_on_focus_loss: false,
            animation: TerminalAnimation::Slide,
            stiffness: 800,
            font: d.terminal.font,
            font_size: 11,
            opacity: 100,
            blur: true,
            blur_strength: 5,
            padding: 8,
            cursor_shape: CursorShape::Block,
            cursor_blink: true,
            bold_is_bright: false,
            scrollback: 1,
            scrollback_unlimited: false,
            confirm_multiline_paste: true,
            bell_notification: false,
            output: "focused".into(),
        },
        niri: Niri {
            manage: true,
            input: Input {
                keyboard: Keyboard {
                    layout: "us".into(),
                    variant: String::new(),
                    options: String::new(),
                    numlock: false,
                    model: "pc105".into(),
                    repeat_delay: Some(600),
                    repeat_rate: Some(25),
                    track_layout: Default::default(),
                },
                touchpad: Touchpad {
                    tap: Default::default(),
                    natural_scroll: Default::default(),
                    click_method: d.niri.input.touchpad.click_method,
                    dwt: Default::default(),
                    dwtp: Default::default(),
                    drag: Default::default(),
                    drag_lock: Default::default(),
                    accel_speed: Some(0.0),
                    accel_profile: Default::default(),
                    scroll_method: Default::default(),
                    scroll_factor: Some(1.0),
                    tap_button_map: Default::default(),
                    left_handed: Default::default(),
                    disabled_on_external_mouse: Default::default(),
                    middle_emulation: Default::default(),
                },
                mouse: Mouse {
                    natural_scroll: false,
                    accel_speed: Some(0.0),
                    accel_profile: Default::default(),
                    left_handed: false,
                    middle_emulation: false,
                    scroll_factor: Some(1.0),
                },
                focus_follows_mouse: false,
                warp_mouse_to_focus: false,
                workspace_auto_back_and_forth: false,
                disable_power_key_handling: false,
            },
            layout: Layout {
                gaps: 8,
                center_focused_column: d.niri.layout.center_focused_column,
                default_column_width: d.niri.layout.default_column_width,
                preset_column_widths: d.niri.layout.preset_column_widths,
                background_color: String::new(),
                follow_accent: Some(true),
                focus_ring: Ring {
                    enabled: ring.enabled,
                    width: ring.width,
                    active_color: ring.active_color,
                    inactive_color: ring.inactive_color,
                    urgent_color: ring.urgent_color,
                },
                border: Border {
                    enabled: border.enabled,
                    width: border.width,
                    active_color: border.active_color,
                    inactive_color: border.inactive_color,
                    urgent_color: border.urgent_color,
                },
                shadow: Shadow {
                    enabled: Default::default(),
                    softness: Some(1.0),
                    spread: Some(1.0),
                    offset_x: Some(1.0),
                    offset_y: Some(1.0),
                    color: String::new(),
                    draw_behind_window: false,
                },
                preset_window_heights: Vec::new(),
                always_center_single_column: false,
                empty_workspace_above_first: false,
                default_column_display: Default::default(),
                struts: Struts {
                    left: 0,
                    right: 0,
                    top: 0,
                    bottom: 0,
                },
            },
            window: Window {
                corner_radius: 0,
                prefer_no_csd: false,
                maximize_keeps_border: false,
                remember_size: false,
            },
            cursor: Cursor {
                theme: "Adwaita".into(),
                size: 24,
                hide_when_typing: false,
                hide_after_inactive_ms: Some(1000),
            },
            misc: Misc {
                hotkey_overlay_at_startup: false,
                hot_corners: true,
            },
            animations: Animations {
                enabled: true,
                slowdown: Some(1.0),
            },
            overview: Overview { zoom: Some(0.5) },
            outputs: BTreeMap::from([("eDP-1".to_owned(), Output::default())]),
            binds: d.niri.binds,
            window_rules: d.niri.window_rules,
            terminal_blur: None,
            overview_search: false,
            maximize_request: false,
            window_memory: false,
        },
    }
}

/// The dotted path of every value in `table`; a list counts as one value.
fn leaves(table: &toml::Table, at: &str, found: &mut Vec<String>) {
    for (key, value) in table {
        let path = if at.is_empty() {
            key.clone()
        } else {
            format!("{at}.{key}")
        };
        match value {
            toml::Value::Table(table) if !table.is_empty() => leaves(table, &path, found),
            _ => found.push(path),
        }
    }
}

/// Whether `key` is `leaf` or a table around it.
fn covers(key: &str, leaf: &str) -> bool {
    leaf.strip_prefix(key)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

#[test]
fn every_key_has_a_control_or_a_reason() {
    let toml::Value::Table(table) = toml::Value::try_from(sample()).unwrap() else {
        panic!("a config is a table");
    };
    let mut keys = Vec::new();
    leaves(&table, "", &mut keys);
    let bound: Vec<(SettingsPage, String)> = SettingsPage::ALL
        .into_iter()
        .flat_map(|page| {
            pages::keys(page)
                .into_iter()
                .map(move |key| (page, key.join(".")))
        })
        .collect();

    let missing: Vec<_> = keys
        .iter()
        .filter(|leaf| {
            !bound.iter().any(|(_, key)| covers(key, leaf))
                && !EXCEPTIONS.iter().any(|(key, _)| covers(key, leaf))
        })
        .collect();
    assert!(missing.is_empty(), "no control and no reason: {missing:?}");

    // Nothing is listed that is not there: empty lists and maps are keys too.
    let there = |key: &str| keys.iter().any(|leaf| covers(key, leaf));
    for (page, key) in &bound {
        assert!(there(key), "{page:?} lists {key}, which is no key");
    }
    for (key, why) in EXCEPTIONS {
        assert!(there(key), "{key} is no key");
        assert!(!why.is_empty());
        assert!(
            !bound.iter().any(|(_, known)| known == key),
            "{key} has a control after all"
        );
    }
    // A key belongs to one page, so a reset of one does not reach another.
    for (at, (page, key)) in bound.iter().enumerate() {
        for (other, known) in &bound[at + 1..] {
            assert!(
                !covers(key, known) && !covers(known, key),
                "{key} on {page:?} and {known} on {other:?}"
            );
        }
    }
}
