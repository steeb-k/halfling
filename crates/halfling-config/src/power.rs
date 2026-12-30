//! `[power]`: what halfling does with the power button, the suspend key and
//! the lid, in place of logind.

use serde::{Deserialize, Serialize};

use crate::niri::{Arg, Bind, Niri};
use crate::shortcuts::same_keys;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PowerAction {
    /// Left to the system: halfling keeps out of it.
    #[default]
    System,
    /// A dialog with power off, restart and suspend. Not for the lid.
    Ask,
    Nothing,
    Lock,
    Suspend,
    Hibernate,
    HybridSleep,
    SuspendThenHibernate,
}

impl PowerAction {
    pub const ALL: [(Self, &str, &str); 8] = [
        (Self::System, "system", "As the system has it"),
        (Self::Ask, "ask", "Ask"),
        (Self::Nothing, "nothing", "Do nothing"),
        (Self::Lock, "lock", "Lock"),
        (Self::Suspend, "suspend", "Suspend"),
        (Self::Hibernate, "hibernate", "Hibernate"),
        (Self::HybridSleep, "hybrid-sleep", "Hybrid sleep"),
        (
            Self::SuspendThenHibernate,
            "suspend-then-hibernate",
            "Suspend, then hibernate",
        ),
    ];

    /// As written in the file.
    pub fn key(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|(action, ..)| *action == self)
            .map_or("system", |(_, key, _)| key)
    }
}

fn not_ask<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<PowerAction, D::Error> {
    match PowerAction::deserialize(deserializer)? {
        PowerAction::Ask => Err(serde::de::Error::custom(
            "nobody can be asked with the lid closed",
        )),
        action => Ok(action),
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Power {
    pub button: PowerAction,
    pub suspend_key: PowerAction,
    /// The lid closed on battery, on power, and with another display on.
    #[serde(deserialize_with = "not_ask")]
    pub lid: PowerAction,
    #[serde(deserialize_with = "not_ask")]
    pub lid_on_power: PowerAction,
    #[serde(deserialize_with = "not_ask")]
    pub lid_external_display: PowerAction,
}

impl Power {
    pub fn handles_lid(&self) -> bool {
        [self.lid, self.lid_on_power, self.lid_external_display]
            .iter()
            .any(|&a| a != PowerAction::System)
    }

    /// What logind is to be told to leave to halfling: the `what` of an
    /// inhibitor, empty for none. Without a lid that can be followed (`lid`),
    /// the lid stays logind's: nobody else would act on it.
    pub fn inhibits(&self, lid: bool) -> String {
        [
            (self.button != PowerAction::System, "handle-power-key"),
            (
                self.suspend_key != PowerAction::System,
                "handle-suspend-key",
            ),
            (lid && self.handles_lid(), "handle-lid-switch"),
        ]
        .iter()
        .filter(|(on, _)| *on)
        .map(|(_, what)| *what)
        .collect::<Vec<_>>()
        .join(":")
    }

    /// The keys niri is to pass to the shell.
    pub(crate) fn apply(&self, niri: &mut Niri) {
        for (action, key, name) in [
            (self.button, "XF86PowerOff", "power"),
            (self.suspend_key, "XF86Sleep", "suspend"),
        ] {
            if action == PowerAction::System {
                continue;
            }
            // niri suspends on the power button itself unless told not to.
            if name == "power" {
                niri.input.disable_power_key_handling = true;
            }
            // A bind of the owner's for the key stands.
            if niri.binds.keys().any(|bound| same_keys(bound, key)) {
                continue;
            }
            let words = ["halflingctl", "power-key", name];
            niri.binds.insert(
                key.to_owned(),
                Bind {
                    action: "spawn".into(),
                    args: words.iter().map(|w| Arg::Text((*w).into())).collect(),
                    repeat: false,
                    allow_when_locked: true,
                    ..Bind::default()
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_touched_until_something_is_chosen() {
        let power = Power::default();
        let mut niri = Niri::default();
        power.apply(&mut niri);
        assert_eq!(niri, Niri::default());
        assert_eq!(power.inhibits(true), "");
    }

    #[test]
    fn a_chosen_key_is_bound_and_inhibited() {
        let power = Power {
            button: PowerAction::Ask,
            lid: PowerAction::Lock,
            ..Power::default()
        };
        let mut niri = Niri::default();
        power.apply(&mut niri);
        assert!(niri.input.disable_power_key_handling);
        let bind = &niri.binds["XF86PowerOff"];
        assert!(bind.allow_when_locked && bind.action == "spawn");
        assert!(!niri.binds.contains_key("XF86Sleep"));
        assert_eq!(power.inhibits(true), "handle-power-key:handle-lid-switch");
        assert_eq!(power.inhibits(false), "handle-power-key");
        // The owner's own bind is kept.
        let mut niri = Niri::default();
        niri.binds.insert("XF86PowerOff".into(), Bind::default());
        power.apply(&mut niri);
        assert_eq!(niri.binds["XF86PowerOff"], Bind::default());
    }

    #[test]
    fn the_lid_cannot_ask() {
        assert!(toml::from_str::<Power>("lid = \"ask\"").is_err());
        assert!(toml::from_str::<Power>("button = \"ask\"").is_ok());
        for (action, key, _) in PowerAction::ALL {
            let parsed: Power = toml::from_str(&format!("button = \"{key}\"")).unwrap();
            assert_eq!(parsed.button, action);
        }
    }
}
