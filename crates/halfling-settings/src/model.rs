//! What the Displays page offers and what it would ask for, apart from any
//! widget.

use std::collections::{BTreeMap, BTreeSet};

use halfling_config::niri::Output;
use halfling_ipc::display::{Display, DisplayMode, OutputChange};

const SCALES: [f64; 9] = [1.0, 1.25, 1.5, 1.75, 2.0, 2.25, 2.5, 2.75, 3.0];
/// The smallest screen a scale may leave, in logical pixels, long side first.
const SMALLEST: (f64, f64) = (640.0, 360.0);

/// niri's orientations and their names here.
pub const ORIENTATIONS: [(&str, &str); 8] = [
    ("normal", "Landscape"),
    ("90", "Portrait (90°)"),
    ("180", "Upside down (180°)"),
    ("270", "Portrait (270°)"),
    ("flipped", "Flipped"),
    ("flipped-90", "Flipped, 90°"),
    ("flipped-180", "Flipped, 180°"),
    ("flipped-270", "Flipped, 270°"),
];

/// Each size once, largest first.
pub fn resolutions(modes: &[DisplayMode]) -> Vec<(u16, u16)> {
    let sizes: BTreeSet<(u32, u16, u16)> = modes
        .iter()
        .map(|mode| {
            let area = u32::from(mode.width) * u32::from(mode.height);
            (area, mode.width, mode.height)
        })
        .collect();
    sizes
        .into_iter()
        .rev()
        .map(|(_, width, height)| (width, height))
        .collect()
}

/// The modes of one size, fastest first.
pub fn refreshes(modes: &[DisplayMode], size: (u16, u16)) -> Vec<DisplayMode> {
    let mut found: Vec<_> = modes
        .iter()
        .copied()
        .filter(|mode| (mode.width, mode.height) == size)
        .collect();
    found.sort_by_key(|mode| std::cmp::Reverse(mode.refresh));
    found.dedup_by_key(|mode| mode.refresh);
    found
}

/// The mode to go to when the size changes: the rate nearest the one in use.
pub fn mode_for(modes: &[DisplayMode], size: (u16, u16), refresh: u32) -> Option<DisplayMode> {
    refreshes(modes, size)
        .into_iter()
        .min_by_key(|mode| mode.refresh.abs_diff(refresh))
}

/// The scales to offer for a mode, including the one in use.
pub fn scales(mode: Option<DisplayMode>, current: f64) -> Vec<f64> {
    let fits = |scale: f64| {
        let Some(mode) = mode else { return true };
        let long = f64::from(mode.width.max(mode.height)) / scale;
        let short = f64::from(mode.width.min(mode.height)) / scale;
        scale == 1.0 || (long >= SMALLEST.0 && short >= SMALLEST.1)
    };
    let mut scales: Vec<f64> = SCALES.into_iter().filter(|&scale| fits(scale)).collect();
    if !scales.iter().any(|&scale| same_scale(scale, current)) {
        scales.push(current);
        scales.sort_by(f64::total_cmp);
    }
    scales
}

pub fn same_scale(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.005
}

pub fn scale_label(scale: f64) -> String {
    format!("{}%", (scale * 100.0).round())
}

pub fn refresh_label(mode: DisplayMode) -> String {
    format!("{:.2} Hz", f64::from(mode.refresh) / 1000.0)
}

pub fn resolution_label((width, height): (u16, u16)) -> String {
    format!("{width} × {height}")
}

/// What one display's rows say.
#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    pub enabled: bool,
    pub mode: Option<DisplayMode>,
    pub scale: f64,
    pub transform: String,
    pub vrr: bool,
    pub position: (i32, i32),
}

/// The rows for a display as it is.
pub fn shown(display: &Display) -> Choice {
    let preferred = || {
        display
            .modes
            .iter()
            .find(|mode| mode.preferred)
            .or(display.modes.first())
            .copied()
    };
    Choice {
        enabled: display.enabled,
        mode: display.mode().or_else(preferred),
        scale: display.scale.unwrap_or(1.0),
        transform: display.transform.clone().unwrap_or_else(|| "normal".into()),
        vrr: display.vrr_enabled,
        position: display.position.unwrap_or_default(),
    }
}

/// The rows for a display with `change` staged.
pub fn staged(display: &Display, change: Option<&OutputChange>) -> Choice {
    let mut choice = shown(display);
    let Some(change) = change else {
        return choice;
    };
    choice.enabled = change.enabled.unwrap_or(choice.enabled);
    choice.mode = change.mode.or(choice.mode);
    choice.scale = change.scale.unwrap_or(choice.scale);
    if let Some(transform) = &change.transform {
        choice.transform = transform.clone();
    }
    choice.vrr = change.variable_refresh_rate.unwrap_or(choice.vrr);
    choice.position = change.position.unwrap_or(choice.position);
    choice
}

/// What has to change for the display to be as `choice` says.
pub fn change(display: &Display, choice: &Choice) -> OutputChange {
    let now = shown(display);
    let mut change = OutputChange::new(&display.name);
    change.enabled = (choice.enabled != now.enabled).then_some(choice.enabled);
    // Nothing else matters for a display that is to be off.
    if !choice.enabled {
        return change;
    }
    change.mode = choice.mode.filter(|_| choice.mode != now.mode);
    change.scale = (!same_scale(choice.scale, now.scale)).then_some(choice.scale);
    change.transform = (choice.transform != now.transform).then(|| choice.transform.clone());
    change.variable_refresh_rate =
        (display.vrr_supported && choice.vrr != now.vrr).then_some(choice.vrr);
    change.position = (choice.position != now.position).then_some(choice.position);
    change
}

/// The staged changes that still mean something for what is now connected.
pub fn rebase(
    staged_changes: &BTreeMap<String, OutputChange>,
    displays: &[Display],
) -> BTreeMap<String, OutputChange> {
    displays
        .iter()
        .filter_map(|display| {
            let old = staged_changes.get(&display.name)?;
            let mut choice = staged(display, Some(old));
            if choice
                .mode
                .is_some_and(|mode| !display.modes.contains(&mode))
            {
                choice.mode = shown(display).mode;
            }
            let new = change(display, &choice);
            (!new.is_empty()).then(|| (display.name.clone(), new))
        })
        .collect()
}

/// Whether a display's Enabled switch is offered: not for the only one that
/// stays on.
pub fn can_switch(
    display: &Display,
    displays: &[Display],
    staged_changes: &BTreeMap<String, OutputChange>,
) -> bool {
    let on = |display: &Display| staged(display, staged_changes.get(&display.name)).enabled;
    !on(display)
        || displays
            .iter()
            .any(|other| other.name != display.name && on(other))
}

/// Why niri may not show what halfling is configured to, if it does not.
pub fn override_note(
    display: &Display,
    outputs: &BTreeMap<String, Output>,
    user_blocks: &[String],
    revert_waiting: bool,
) -> Option<String> {
    // What differs then is the change that is still to be taken back, which
    // nothing overrides.
    if revert_waiting {
        return Some("Waiting to revert the last change.".into());
    }
    if halfling_niri::named(user_blocks, display) {
        return Some(
            "Overridden: user.kdl has an output block for this display, \
             which niri uses instead of these settings."
                .into(),
        );
    }
    let configured = outputs.get(halfling_niri::config_key(outputs, display))?;
    let differ = halfling_niri::differences(configured, display);
    (!differ.is_empty()).then(|| {
        format!(
            "Overridden: niri is not using the configured {}. Another setting takes precedence.",
            differ.join(", ")
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(width: u16, height: u16, refresh: u32, preferred: bool) -> DisplayMode {
        DisplayMode {
            width,
            height,
            refresh,
            preferred,
        }
    }

    fn display(name: &str) -> Display {
        Display {
            name: name.into(),
            modes: vec![
                mode(1280, 800, 60000, false),
                mode(1920, 1200, 59950, true),
                mode(1920, 1200, 120000, false),
                mode(1920, 1080, 60000, false),
            ],
            current_mode: Some(1),
            enabled: true,
            scale: Some(2.0),
            position: Some((0, 0)),
            transform: Some("normal".into()),
            ..Display::default()
        }
    }

    #[test]
    fn modes_are_listed_by_size_and_rate() {
        let modes = display("a").modes;
        assert_eq!(
            resolutions(&modes),
            [(1920, 1200), (1920, 1080), (1280, 800)]
        );
        let rates: Vec<_> = refreshes(&modes, (1920, 1200))
            .iter()
            .map(|mode| mode.refresh)
            .collect();
        assert_eq!(rates, [120000, 59950]);
        assert_eq!(
            mode_for(&modes, (1920, 1200), 60000).map(|m| m.refresh),
            Some(59950)
        );
        assert_eq!(
            mode_for(&modes, (1280, 800), 120000).map(|m| m.refresh),
            Some(60000)
        );
        assert_eq!(mode_for(&modes, (1, 1), 60000), None);
        assert_eq!(refresh_label(modes[1]), "59.95 Hz");
        assert_eq!(resolution_label((1920, 1200)), "1920 × 1200");
    }

    #[test]
    fn scales_stop_where_the_screen_gets_too_small() {
        let big = Some(mode(3840, 2160, 60000, true));
        assert_eq!(scales(big, 1.0), SCALES);
        let small = Some(mode(1280, 800, 60000, true));
        assert_eq!(scales(small, 1.0), [1.0, 1.25, 1.5, 1.75, 2.0]);
        // Portrait or not is the same screen.
        let tall = Some(mode(800, 1280, 60000, true));
        assert_eq!(scales(tall, 1.0), scales(small, 1.0));
        // The one in use is always there, in its place.
        assert_eq!(scales(small, 2.5), [1.0, 1.25, 1.5, 1.75, 2.0, 2.5]);
        assert!(scales(small, 1.1).contains(&1.1));
        assert_eq!(scales(Some(mode(320, 200, 1, true)), 1.0), [1.0]);
        assert_eq!(scale_label(1.25), "125%");
    }

    #[test]
    fn only_what_differs_is_asked_for() {
        let display = display("a");
        let mut choice = shown(&display);
        assert!(change(&display, &choice).is_empty());
        choice.scale = 1.5;
        choice.transform = "90".into();
        // Not supported here.
        choice.vrr = true;
        let asked = change(&display, &choice);
        assert_eq!(asked.scale, Some(1.5));
        assert_eq!(asked.transform.as_deref(), Some("90"));
        assert_eq!(asked.variable_refresh_rate, None);
        assert_eq!(
            (asked.mode, asked.enabled, asked.position),
            (None, None, None)
        );
        assert_eq!(
            staged(&display, Some(&asked)),
            Choice {
                vrr: false,
                ..choice.clone()
            }
        );

        choice.enabled = false;
        let off = change(&display, &choice);
        assert_eq!(off.enabled, Some(false));
        assert_eq!(off.scale, None);
    }

    #[test]
    fn staged_changes_follow_the_displays() {
        let mut one = display("a");
        let mut choice = shown(&one);
        choice.scale = 1.5;
        choice.mode = Some(one.modes[0]);
        let staged_changes = BTreeMap::from([("a".to_owned(), change(&one, &choice))]);
        assert_eq!(
            rebase(&staged_changes, std::slice::from_ref(&one)),
            staged_changes
        );
        // The mode went away, and the scale is now what was wanted.
        one.modes.remove(0);
        one.current_mode = Some(0);
        one.scale = Some(1.5);
        assert!(rebase(&staged_changes, std::slice::from_ref(&one)).is_empty());
        assert!(rebase(&staged_changes, &[]).is_empty());
    }

    #[test]
    fn the_last_display_cannot_be_switched_off() {
        let one = [display("a")];
        assert!(!can_switch(&one[0], &one, &BTreeMap::new()));
        let two = [display("a"), display("b")];
        assert!(can_switch(&two[0], &two, &BTreeMap::new()));
        let mut off = OutputChange::new("b");
        off.enabled = Some(false);
        let staged_changes = BTreeMap::from([("b".to_owned(), off)]);
        assert!(!can_switch(&two[0], &two, &staged_changes));
        // The one staged off can be switched back.
        assert!(can_switch(&two[1], &two, &staged_changes));
    }

    #[test]
    fn overrides_are_noticed() {
        let shown = display("Virtual-1");
        let outputs = BTreeMap::from([(
            "Virtual-1".to_owned(),
            Output {
                scale: Some(2.0),
                ..Output::default()
            },
        )]);
        assert_eq!(override_note(&shown, &outputs, &[], false), None);
        assert!(override_note(&shown, &outputs, &["virtual-1".into()], false).is_some());
        let other = Display {
            scale: Some(1.25),
            ..shown.clone()
        };
        assert!(
            override_note(&other, &outputs, &[], false)
                .unwrap()
                .contains("scale")
        );
        assert_eq!(override_note(&other, &BTreeMap::new(), &[], false), None);
        assert!(
            override_note(&shown, &outputs, &["virtual-1".into()], true)
                .unwrap()
                .starts_with("Waiting")
        );
    }
}
