//! What the quick settings panel decides, apart from drawing it: where it goes,
//! what the switches say, the power menu's steps and what a click on the status
//! button means.

use std::time::{Duration, Instant};

use halfling_config::Position;
use halfling_services::{bluetooth, network, power_profile};

use crate::session::SessionAction;

/// The corner the panel is anchored to: next to the end of the bar, which is
/// where the status button is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Corner {
    pub top: bool,
    pub right: bool,
}

pub fn corner(bar: Position) -> Corner {
    let (top, right) = match bar {
        Position::Top => (true, true),
        Position::Bottom => (false, true),
        Position::Left => (false, false),
        Position::Right => (false, true),
    };
    Corner { top, right }
}

/// What one switch shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pill {
    pub icon: String,
    pub title: &'static str,
    pub subtitle: String,
    pub on: bool,
}

fn pill(
    icon: impl Into<String>,
    title: &'static str,
    subtitle: impl Into<String>,
    on: bool,
) -> Option<Pill> {
    Some(Pill {
        icon: icon.into(),
        title,
        subtitle: subtitle.into(),
        on,
    })
}

/// Only where there is a Wi-Fi device.
pub fn wifi(state: &network::State) -> Option<Pill> {
    if !state.available || !state.wifi_present {
        return None;
    }
    let (icon, subtitle) = match &state.wifi_name {
        _ if !state.wifi_enabled => ("network-wireless-disabled-symbolic", "Off".into()),
        Some(name) => ("network-wireless-symbolic", name.clone()),
        None => ("network-wireless-offline-symbolic", "Not connected".into()),
    };
    pill(icon, "Wi-Fi", subtitle, state.wifi_enabled)
}

/// The network without a switch, where there is no Wi-Fi.
pub fn wired(state: &network::State) -> Option<Pill> {
    use halfling_services::network::Kind;
    if !state.available || state.wifi_present {
        return None;
    }
    let wired = state.primary == Kind::Wired;
    let (icon, subtitle, on) = if wired && state.connecting {
        ("network-wired-acquiring-symbolic", "Connecting", false)
    } else if state.connected {
        ("network-wired-symbolic", "Connected", true)
    } else {
        ("network-wired-disconnected-symbolic", "Disconnected", false)
    };
    pill(icon, "Wired", subtitle, on)
}

pub fn bluetooth(state: &bluetooth::State) -> Option<Pill> {
    if !state.available {
        return None;
    }
    let subtitle = match state.connected_devices {
        _ if !state.powered => "Off".into(),
        0 => "On".into(),
        1 => "1 device".into(),
        n => format!("{n} devices"),
    };
    let icon = if state.powered {
        "bluetooth-active-symbolic"
    } else {
        "bluetooth-disabled-symbolic"
    };
    pill(icon, "Bluetooth", subtitle, state.powered)
}

pub fn power_mode(state: &power_profile::State) -> Option<Pill> {
    if !state.available {
        return None;
    }
    let active = state.active.as_deref()?;
    let (icon, name) = match active {
        "power-saver" => ("power-profile-power-saver-symbolic", "Power Saver"),
        "balanced" => ("power-profile-balanced-symbolic", "Balanced"),
        "performance" => ("power-profile-performance-symbolic", "Performance"),
        other => ("power-profile-balanced-symbolic", other),
    };
    // Lit, as in GNOME, when it is not the everyday one.
    pill(icon, "Power Mode", name, active != "balanced")
}

pub fn dark_style(dark: bool) -> Pill {
    Pill {
        icon: "weather-clear-night-symbolic".into(),
        title: "Dark Style",
        subtitle: if dark { "On" } else { "Off" }.into(),
        on: dark,
    }
}

pub fn keep_awake(on: bool) -> Pill {
    Pill {
        icon: "view-reveal-symbolic".into(),
        title: "Keep Awake",
        subtitle: if on { "On" } else { "Off" }.into(),
        on,
    }
}

pub fn do_not_disturb(on: bool) -> Pill {
    Pill {
        icon: "notifications-disabled-symbolic".into(),
        title: "Do Not Disturb",
        subtitle: if on { "On" } else { "Off" }.into(),
        on,
    }
}

/// How soon after a confirmation appears its button is believed, so that a
/// double click on the menu does not go straight through.
const ARMING: Duration = Duration::from_millis(400);

/// The power menu at the bottom of the panel.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PowerMenu {
    #[default]
    Closed,
    Open,
    /// Asking "are you sure", since when.
    Confirming(SessionAction, Instant),
}

impl PowerMenu {
    /// The header's Power button.
    pub fn toggle(&mut self) {
        *self = match self {
            Self::Closed => Self::Open,
            _ => Self::Closed,
        };
    }

    /// A row of the menu. Returns the action if it is to happen now. The rows
    /// are still there while the menu slides shut, but no longer do anything.
    pub fn choose(&mut self, action: SessionAction, now: Instant) -> Option<SessionAction> {
        if *self != Self::Open {
            return None;
        }
        if action.needs_confirmation() {
            *self = Self::Confirming(action, now);
            None
        } else {
            *self = Self::Closed;
            Some(action)
        }
    }

    /// Returns what was being asked about.
    pub fn cancel(&mut self) -> Option<SessionAction> {
        let asked = match *self {
            Self::Confirming(action, _) => Some(action),
            _ => None,
        };
        *self = Self::Open;
        asked
    }

    /// The confirmation's own button.
    pub fn confirm(&mut self, now: Instant) -> Option<SessionAction> {
        match *self {
            Self::Confirming(action, since) if now.duration_since(since) >= ARMING => {
                *self = Self::Closed;
                Some(action)
            }
            _ => None,
        }
    }
}

/// How long after the panel lost the focus a press on the status button still
/// counts as the press that took it away.
const SAME_PRESS: Duration = Duration::from_millis(200);

/// What a click on the status button does. Pressing the button takes the focus
/// from the panel, which closes it before the click is complete; without this
/// the click would then open it again.
#[derive(Debug, Default)]
pub struct StatusClick {
    lost_focus: Option<Instant>,
    open_at_press: Option<bool>,
}

impl StatusClick {
    pub fn press(&mut self, visible: bool, now: Instant) {
        let just_closed = self
            .lost_focus
            .is_some_and(|at| now.duration_since(at) < SAME_PRESS);
        self.open_at_press = Some(visible || just_closed);
    }

    /// The panel was closed for losing the focus.
    pub fn focus_lost(&mut self, now: Instant) {
        self.lost_focus = Some(now);
    }

    /// Whether the panel should be open after this click. A click from the
    /// keyboard has had no press.
    pub fn click(&mut self, visible: bool) -> bool {
        !self.open_at_press.take().unwrap_or(visible)
    }
}

#[cfg(test)]
mod tests {
    use halfling_services::network::Kind;

    use super::*;

    #[test]
    fn the_panel_sits_by_the_status_button() {
        for (bar, top, right) in [
            (Position::Top, true, true),
            (Position::Bottom, false, true),
            (Position::Left, false, false),
            (Position::Right, false, true),
        ] {
            assert_eq!(corner(bar), Corner { top, right }, "{bar:?}");
        }
    }

    #[test]
    fn the_network_switch_is_wifi_where_there_is_wifi() {
        let mut state = network::State {
            available: true,
            connected: true,
            primary: Kind::Wired,
            ..Default::default()
        };
        assert_eq!(wifi(&state), None);
        let shown = wired(&state).unwrap();
        assert_eq!(
            (shown.title, shown.subtitle.as_str()),
            ("Wired", "Connected")
        );

        state.wifi_present = true;
        assert_eq!(wired(&state), None);
        assert_eq!(wifi(&state).unwrap().subtitle, "Off");
        state.wifi_enabled = true;
        assert_eq!(wifi(&state).unwrap().subtitle, "Not connected");
        state.wifi_name = Some("home".into());
        let shown = wifi(&state).unwrap();
        assert_eq!((shown.subtitle.as_str(), shown.on), ("home", true));

        state.available = false;
        assert_eq!((wifi(&state), wired(&state)), (None, None));
    }

    #[test]
    fn what_is_missing_has_no_switch() {
        assert_eq!(bluetooth(&bluetooth::State::default()), None);
        assert_eq!(power_mode(&power_profile::State::default()), None);
        let off = bluetooth::State {
            available: true,
            ..Default::default()
        };
        assert_eq!(bluetooth(&off).unwrap().subtitle, "Off");
        let saving = power_profile::State {
            available: true,
            active: Some("power-saver".into()),
            profiles: vec!["power-saver".into(), "balanced".into()],
        };
        let shown = power_mode(&saving).unwrap();
        assert_eq!((shown.subtitle.as_str(), shown.on), ("Power Saver", true));
    }

    #[test]
    fn ending_actions_take_two_deliberate_clicks() {
        let start = Instant::now();
        let later = |ms| start + Duration::from_millis(ms);
        let mut menu = PowerMenu::default();
        menu.toggle();
        assert_eq!(menu, PowerMenu::Open);
        assert_eq!(menu.confirm(later(1000)), None);

        assert_eq!(menu.choose(SessionAction::Restart, start), None);
        // The second half of a double click.
        assert_eq!(menu.confirm(later(100)), None);
        assert_eq!(menu.cancel(), Some(SessionAction::Restart));
        assert_eq!(menu, PowerMenu::Open);
        assert_eq!(menu.confirm(later(1000)), None);

        assert_eq!(menu.choose(SessionAction::LogOut, start), None);
        assert_eq!(menu.confirm(later(500)), Some(SessionAction::LogOut));
        assert_eq!(menu, PowerMenu::Closed);

        menu.toggle();
        assert_eq!(
            menu.choose(SessionAction::Suspend, start),
            Some(SessionAction::Suspend)
        );
        // A second click on it, while the menu closes.
        assert_eq!(menu.choose(SessionAction::Suspend, later(100)), None);
        assert_eq!(menu, PowerMenu::Closed);
    }

    #[test]
    fn a_click_that_closed_the_panel_does_not_reopen_it() {
        let start = Instant::now();
        let later = |ms| start + Duration::from_millis(ms);
        let mut click = StatusClick::default();

        // Closed, so it opens.
        click.press(false, start);
        assert!(click.click(false));

        // The focus leaves after the press is seen.
        click.press(true, later(1000));
        click.focus_lost(later(1001));
        assert!(!click.click(false));

        // Or before.
        click.focus_lost(later(2000));
        click.press(false, later(2005));
        assert!(!click.click(false));

        // Closed by a click elsewhere a while ago.
        click.focus_lost(later(3000));
        click.press(false, later(4000));
        assert!(click.click(false));

        // From the keyboard.
        assert!(click.click(false));
        assert!(!click.click(true));
    }
}
