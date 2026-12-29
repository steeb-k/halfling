//! GNOME's status cluster: network, Bluetooth, volume and battery, in one
//! button that opens quick settings.

use gtk::accessible::Property;
use gtk::glib;
use gtk::prelude::*;
use halfling_services::{audio, battery, bluetooth, network};

use super::{BarModule, Context, Topic, Update};
use crate::app::Msg;

/// How far a touchpad moves for one volume step, in pixels.
const PIXELS_PER_STEP: f64 = 30.0;

/// One icon and what it means in words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Indicator {
    pub icon: String,
    pub text: String,
}

fn indicator(icon: impl Into<String>, text: impl Into<String>) -> Option<Indicator> {
    Some(Indicator {
        icon: icon.into(),
        text: text.into(),
    })
}

fn percent(level: f64) -> u32 {
    (level * 100.0).round().max(0.0) as u32
}

pub fn volume_icon(volume: f64, muted: bool) -> &'static str {
    match percent(volume) {
        _ if muted => "audio-volume-muted-symbolic",
        0 => "audio-volume-muted-symbolic",
        1..=33 => "audio-volume-low-symbolic",
        34..=66 => "audio-volume-medium-symbolic",
        67..=100 => "audio-volume-high-symbolic",
        _ => "audio-volume-overamplified-symbolic",
    }
}

fn volume(state: &audio::State) -> Option<Indicator> {
    if !state.available {
        return None;
    }
    let text = if state.muted {
        "Volume muted".into()
    } else {
        format!("Volume {}%", percent(state.volume))
    };
    indicator(volume_icon(state.volume, state.muted), text)
}

fn network(state: &network::State) -> Option<Indicator> {
    use halfling_services::network::Kind;
    if !state.available {
        return None;
    }
    let online = state.connected || state.connecting;
    match state.primary {
        Kind::Wired if online => {
            if state.connecting {
                indicator(
                    "network-wired-acquiring-symbolic",
                    "Wired network connecting",
                )
            } else {
                indicator("network-wired-symbolic", "Wired network connected")
            }
        }
        Kind::Wifi if online => {
            let name = state.wifi_name.as_deref().unwrap_or("a network");
            if state.connecting {
                return indicator(
                    "network-wireless-acquiring-symbolic",
                    format!("Wi-Fi connecting to {name}"),
                );
            }
            let strength = state.wifi_strength.unwrap_or(0);
            let bars = match strength {
                80.. => "excellent",
                60.. => "good",
                40.. => "ok",
                20.. => "weak",
                _ => "none",
            };
            indicator(
                format!("network-wireless-signal-{bars}-symbolic"),
                format!("Wi-Fi connected to {name}, signal {strength}%"),
            )
        }
        _ if state.connected => indicator("network-wired-symbolic", "Network connected"),
        _ if state.wifi_present && !state.wifi_enabled => indicator(
            "network-wireless-disabled-symbolic",
            "Network disconnected, Wi-Fi off",
        ),
        _ if state.wifi_present => {
            indicator("network-wireless-offline-symbolic", "Network disconnected")
        }
        _ => indicator(
            "network-wired-disconnected-symbolic",
            "Network disconnected",
        ),
    }
}

/// Only while the adapter is on.
fn bluetooth(state: &bluetooth::State) -> Option<Indicator> {
    if !state.available || !state.powered {
        return None;
    }
    let text = match state.connected_devices {
        0 => "Bluetooth on".into(),
        1 => "Bluetooth on, 1 device connected".into(),
        n => format!("Bluetooth on, {n} devices connected"),
    };
    indicator("bluetooth-active-symbolic", text)
}

fn duration(seconds: u64) -> String {
    let minutes = seconds.div_ceil(60);
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

/// Also what the quick settings panel says about the battery.
pub fn battery_indicator(state: &battery::State) -> Option<Indicator> {
    if !state.available {
        return None;
    }
    let level = percent(state.level).min(100);
    // The theme has an icon for every tenth.
    let step = (level + 5) / 10 * 10;
    let icon = match (state.charging, step) {
        (true, 100) => "battery-level-100-charged-symbolic".into(),
        (true, _) => format!("battery-level-{step}-charging-symbolic"),
        (false, _) => format!("battery-level-{step}-symbolic"),
    };
    let mut text = format!("Battery {level}%");
    if state.charging {
        text.push_str(", charging");
        if let Some(seconds) = state.seconds_to_full {
            text.push_str(&format!(", {} until full", duration(seconds)));
        }
    } else if let Some(seconds) = state.seconds_to_empty {
        text.push_str(&format!(", {} left", duration(seconds)));
    }
    indicator(icon, text)
}

/// Turns scroll distances into whole volume steps, keeping the rest. Scrolling
/// up (a negative distance) is a positive step.
fn steps(carried: &mut f64, delta: f64, per_step: f64) -> i32 {
    // A change of direction starts over.
    if *carried * delta < 0.0 {
        *carried = 0.0;
    }
    *carried += delta / per_step;
    let whole = carried.trunc();
    *carried -= whole;
    -(whole as i32)
}

pub struct Status {
    button: gtk::Button,
    /// Shown when there is nothing else to show: the button is the way into
    /// quick settings.
    fallback: gtk::Image,
    /// Network, Bluetooth, volume and battery, in that order.
    images: [gtk::Image; 4],
    indicators: [Option<Indicator>; 4],
}

impl Status {
    pub fn new(context: &Context) -> Self {
        let icons = gtk::Box::new(context.orientation(), 8);
        let images = std::array::from_fn(|_| {
            let image = gtk::Image::new();
            image.set_visible(false);
            icons.append(&image);
            image
        });
        let fallback = gtk::Image::from_icon_name("emblem-system-symbolic");
        icons.append(&fallback);

        let button = gtk::Button::new();
        button.set_child(Some(&icons));
        button.add_css_class("flat");
        button.add_css_class("status");
        button.set_halign(gtk::Align::Center);
        button.set_valign(gtk::Align::Center);
        button.update_property(&[Property::Label("System status")]);
        // The press is told apart from the click: pressing takes the focus from
        // an open panel, which closes it before the click is complete. Capture,
        // so that the button's own gesture cannot keep it from being seen.
        let press = gtk::GestureClick::new();
        press.set_propagation_phase(gtk::PropagationPhase::Capture);
        let shell = context.shell.clone();
        press.connect_pressed(move |_, _, _, _| {
            // Fails only during shutdown.
            let _ = shell.send(Msg::StatusPressed);
        });
        button.add_controller(press);
        let shell = context.shell.clone();
        button.connect_clicked(move |_| {
            let _ = shell.send(Msg::StatusClicked);
        });

        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        let shell = context.shell.clone();
        let carried = std::cell::Cell::new(0.0);
        scroll.connect_scroll(move |scroll, _, dy| {
            let per_step = match scroll.unit() {
                gtk::gdk::ScrollUnit::Surface => PIXELS_PER_STEP,
                _ => 1.0,
            };
            let mut rest = carried.get();
            let count = steps(&mut rest, dy, per_step);
            carried.set(rest);
            if count != 0 {
                // Fails only during shutdown.
                let _ = shell.send(Msg::ScrollVolume(count));
            }
            glib::Propagation::Stop
        });
        button.add_controller(scroll);

        Self {
            button,
            fallback,
            images,
            indicators: Default::default(),
        }
    }

    fn show(&mut self, slot: usize, indicator: Option<Indicator>) {
        if self.indicators[slot] == indicator {
            return;
        }
        let image = &self.images[slot];
        if let Some(indicator) = &indicator {
            image.set_icon_name(Some(&indicator.icon));
            image.set_tooltip_text(Some(&indicator.text));
            image.update_property(&[Property::Label(&indicator.text)]);
        }
        image.set_visible(indicator.is_some());
        self.indicators[slot] = indicator;

        let words: Vec<_> = self
            .indicators
            .iter()
            .flatten()
            .map(|indicator| indicator.text.as_str())
            .collect();
        self.fallback.set_visible(words.is_empty());
        self.button
            .update_property(&[Property::Description(&words.join(". "))]);
    }
}

impl BarModule for Status {
    fn widget(&self) -> gtk::Widget {
        self.button.clone().upcast()
    }

    fn topics(&self) -> &'static [Topic] {
        &[
            Topic::Network,
            Topic::Bluetooth,
            Topic::Audio,
            Topic::Battery,
        ]
    }

    fn update(&mut self, update: &Update) {
        match update {
            Update::Network(state) => self.show(0, network(state)),
            Update::Bluetooth(state) => self.show(1, bluetooth(state)),
            Update::Audio(state) => self.show(2, volume(state)),
            Update::Battery(state) => self.show(3, battery_indicator(state)),
            Update::Niri(_)
            | Update::PowerProfile(_)
            | Update::Brightness(_)
            | Update::Notifications(_)
            | Update::Recording(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use halfling_services::network::Kind;

    use super::*;

    fn icon(indicator: Option<Indicator>) -> String {
        indicator.map(|i| i.icon).unwrap_or_default()
    }

    #[test]
    fn volume_has_four_levels_and_muted() {
        for (volume, muted, name) in [
            (0.5, true, "muted"),
            (0.0, false, "muted"),
            (0.01, false, "low"),
            (0.33, false, "low"),
            (0.34, false, "medium"),
            (0.66, false, "medium"),
            (0.67, false, "high"),
            (1.0, false, "high"),
            (1.01, false, "overamplified"),
        ] {
            assert_eq!(
                volume_icon(volume, muted),
                format!("audio-volume-{name}-symbolic"),
                "{volume}"
            );
        }
        let state = audio::State {
            available: true,
            volume: 0.4,
            ..Default::default()
        };
        assert_eq!(super::volume(&state).unwrap().text, "Volume 40%");
        assert_eq!(super::volume(&audio::State::default()), None);
    }

    #[test]
    fn network_follows_the_state() {
        let mut state = network::State {
            available: true,
            connected: true,
            primary: Kind::Wired,
            ..Default::default()
        };
        assert_eq!(icon(network(&state)), "network-wired-symbolic");
        state.primary = Kind::Wifi;
        state.wifi_present = true;
        state.wifi_enabled = true;
        state.wifi_name = Some("home".into());
        for (strength, bars) in [(100, "excellent"), (60, "good"), (59, "ok"), (5, "none")] {
            state.wifi_strength = Some(strength);
            assert_eq!(
                icon(network(&state)),
                format!("network-wireless-signal-{bars}-symbolic")
            );
        }
        state.connected = false;
        state.primary = Kind::None;
        assert_eq!(icon(network(&state)), "network-wireless-offline-symbolic");
        state.wifi_enabled = false;
        assert_eq!(icon(network(&state)), "network-wireless-disabled-symbolic");
        state.wifi_present = false;
        let gone = network(&state).unwrap();
        assert_eq!(gone.icon, "network-wired-disconnected-symbolic");
        assert_eq!(gone.text, "Network disconnected");
        state.available = false;
        assert_eq!(network(&state), None);
    }

    #[test]
    fn bluetooth_shows_only_when_powered() {
        let mut state = bluetooth::State {
            available: true,
            ..Default::default()
        };
        assert_eq!(bluetooth(&state), None);
        state.powered = true;
        state.connected_devices = 2;
        assert_eq!(
            bluetooth(&state).unwrap().text,
            "Bluetooth on, 2 devices connected"
        );
    }

    #[test]
    fn battery_rounds_to_the_themes_tenths() {
        let mut state = battery::State {
            available: true,
            level: 0.84,
            seconds_to_empty: Some(4800),
            ..Default::default()
        };
        let shown = battery_indicator(&state).unwrap();
        assert_eq!(shown.icon, "battery-level-80-symbolic");
        assert_eq!(shown.text, "Battery 84%, 1 h 20 min left");
        state.charging = true;
        state.level = 0.45;
        state.seconds_to_full = Some(600);
        let shown = battery_indicator(&state).unwrap();
        assert_eq!(shown.icon, "battery-level-50-charging-symbolic");
        assert_eq!(shown.text, "Battery 45%, charging, 10 min until full");
        state.level = 0.97;
        assert_eq!(
            icon(battery_indicator(&state)),
            "battery-level-100-charged-symbolic"
        );
        assert_eq!(battery_indicator(&battery::State::default()), None);
    }

    #[test]
    fn scrolling_accumulates_into_steps() {
        let mut carried = 0.0;
        assert_eq!(steps(&mut carried, -1.0, 1.0), 1);
        assert_eq!(steps(&mut carried, 1.0, 1.0), -1);
        assert_eq!(steps(&mut carried, -0.5, 1.0), 0);
        assert_eq!(steps(&mut carried, -0.5, 1.0), 1);
        assert_eq!(steps(&mut carried, -20.0, 30.0), 0);
        // Turning round drops what was gathered.
        assert_eq!(steps(&mut carried, 20.0, 30.0), 0);
        assert_eq!(steps(&mut carried, 20.0, 30.0), -1);
    }
}
