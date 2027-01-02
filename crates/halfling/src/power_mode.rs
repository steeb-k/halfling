//! Which power mode to have for the power source, on computers with a battery.

use halfling_config::Power;

/// What to do about the mode, now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Nothing is applied automatically: there is no battery.
    Skip,
    /// The daemon is not there or offers nothing yet; try again when it is.
    Wait,
    /// The active mode is the one wanted already, or none can stand in.
    Keep,
    /// Switch to this profile.
    Set(String),
}

/// What to set, given the source, the choices, and what the daemon offers
/// and has active. A mode the daemon lacks is replaced by the nearest it has.
pub fn decide(
    has_battery: bool,
    on_battery: bool,
    config: &Power,
    available: bool,
    offered: &[String],
    active: Option<&str>,
) -> Decision {
    if !has_battery {
        return Decision::Skip;
    }
    if !available || offered.is_empty() {
        return Decision::Wait;
    }
    match config.mode(on_battery).pick(offered) {
        None => Decision::Keep,
        Some(mode) if Some(mode.key()) == active => Decision::Keep,
        Some(mode) => Decision::Set(mode.key().to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use halfling_config::PowerMode;

    use super::*;

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    const ALL: [&str; 3] = ["power-saver", "balanced", "performance"];

    #[test]
    fn the_defaults_follow_the_source() {
        let config = Power::default();
        let all = names(&ALL);
        let set = |on_battery, active| decide(true, on_battery, &config, true, &all, active);
        assert_eq!(
            set(true, Some("balanced")),
            Decision::Set("power-saver".into())
        );
        assert_eq!(
            set(false, Some("balanced")),
            Decision::Set("performance".into())
        );
        assert_eq!(set(false, Some("performance")), Decision::Keep);
        assert_eq!(set(true, None), Decision::Set("power-saver".into()));
    }

    #[test]
    fn without_a_battery_nothing_is_applied() {
        let all = names(&ALL);
        let config = Power::default();
        assert_eq!(
            decide(false, true, &config, true, &all, Some("balanced")),
            Decision::Skip
        );
    }

    #[test]
    fn a_missing_daemon_waits() {
        let config = Power::default();
        assert_eq!(
            decide(true, true, &config, false, &[], None),
            Decision::Wait
        );
        assert_eq!(decide(true, true, &config, true, &[], None), Decision::Wait);
    }

    #[test]
    fn a_mode_the_daemon_lacks_becomes_the_nearest() {
        let two = names(&["power-saver", "balanced"]);
        let config = Power::default();
        assert_eq!(
            decide(true, false, &config, true, &two, Some("power-saver")),
            Decision::Set("balanced".into())
        );
        assert_eq!(
            decide(true, false, &config, true, &two, Some("balanced")),
            Decision::Keep
        );
        let config = Power {
            battery_mode: PowerMode::PowerSaver,
            ..Power::default()
        };
        let no_saver = names(&["balanced", "performance"]);
        assert_eq!(
            decide(true, true, &config, true, &no_saver, Some("performance")),
            Decision::Set("balanced".into())
        );
    }
}
