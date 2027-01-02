//! Dimming the backlight while nobody is there. Plain Rust: the levels go in,
//! what to set comes out. Setting it is the shell's work.

/// How much of the level stays while dimmed.
const FRACTION: f64 = 1.0 / 3.0;
/// The lowest level dimming goes to, as a share of the full backlight: below
/// this many screens are hard to see anything on.
const VISIBLE: f64 = 0.05;
/// Levels this close are the same; backlights move in steps and are read back
/// rounded.
const CLOSE: f64 = 0.02;

/// What the backlight was before dimming, and what dimming set it to.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Dimmed {
    before: f64,
    set: f64,
}

/// Remembers the level that dimming took the backlight from, so that it can be
/// given back, and is never taken for the level a person chose.
#[derive(Debug, Default)]
pub struct Dimmer {
    dimmed: Option<Dimmed>,
}

/// The level dimming goes to from `level`, with `min` (the lowest level
/// brightness is set to by hand, in percent) as a floor too. `None` where it
/// would not be lower.
pub fn dimmed(level: f64, min: u32) -> Option<f64> {
    let floor = VISIBLE.max(f64::from(min) / 100.0);
    // In thousandths, as the backlight reports its level.
    let target = ((level * FRACTION).max(floor) * 1000.0).round() / 1000.0;
    // Never up, and not for a change nobody would see.
    (target < level - CLOSE).then_some(target)
}

impl Dimmer {
    /// The backlight is at `level`, if there is one. Returns the level to set.
    pub fn dim(&mut self, level: Option<f64>, min: u32) -> Option<f64> {
        if self.dimmed.is_some() {
            return None;
        }
        let before = level?;
        let set = dimmed(before, min)?;
        self.dimmed = Some(Dimmed { before, set });
        Some(set)
    }

    /// Somebody is there, or the machine is to sleep. `level` is what the
    /// backlight is at now. Returns the level to set: the one from before
    /// dimming, unless it has been changed since, by a person's key or by
    /// the firmware, which is left as it is.
    pub fn restore(&mut self, level: Option<f64>) -> Option<f64> {
        let dimmed = self.dimmed.take()?;
        let level = level?;
        ((level - dimmed.set).abs() <= CLOSE).then_some(dimmed.before)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_goes_to_a_third_and_never_up() {
        assert_eq!(dimmed(0.9, 1), Some(0.3));
        assert_eq!(dimmed(0.3, 1), Some(0.1));
        // Already low: nothing to do, and certainly not brighter.
        assert_eq!(dimmed(0.05, 1), None);
        assert_eq!(dimmed(0.06, 1), None);
        assert_eq!(dimmed(0.0, 1), None);
    }

    #[test]
    fn it_keeps_to_the_lowest_level_that_can_be_seen() {
        assert_eq!(dimmed(0.3, 1), Some(0.1));
        // A third of 12% is 4%: too dark to see.
        assert_eq!(dimmed(0.12, 1), Some(VISIBLE));
        // The floor of the keys counts too.
        assert_eq!(dimmed(0.5, 30), Some(0.3));
        assert_eq!(dimmed(0.3, 30), None);
    }

    #[test]
    fn what_was_there_comes_back() {
        let mut dimmer = Dimmer::default();
        assert_eq!(dimmer.dim(Some(0.6), 1), Some(0.2));
        // Said again: dimmed once.
        assert_eq!(dimmer.dim(Some(0.2), 1), None);
        assert_eq!(dimmer.restore(Some(0.2)), Some(0.6));
        // And only once.
        assert_eq!(dimmer.restore(Some(0.6)), None);
        // A second time dims from the new level, not the old one.
        assert_eq!(dimmer.dim(Some(0.9), 1), Some(0.3));
    }

    #[test]
    fn a_level_chosen_meanwhile_is_not_taken_back() {
        let mut dimmer = Dimmer::default();
        dimmer.dim(Some(0.6), 1);
        // A key or the firmware moved it.
        assert_eq!(dimmer.restore(Some(0.5)), None);
        // Rounding by the device is not a choice.
        dimmer.dim(Some(0.6), 1);
        assert_eq!(dimmer.restore(Some(0.21)), Some(0.6));
    }

    #[test]
    fn no_backlight_means_nothing_to_do() {
        let mut dimmer = Dimmer::default();
        assert_eq!(dimmer.dim(None, 1), None);
        dimmer.dim(Some(0.6), 1);
        // It went away while dimmed.
        assert_eq!(dimmer.restore(None), None);
    }

    #[test]
    fn nothing_dimmed_nothing_restored() {
        let mut dimmer = Dimmer::default();
        assert_eq!(dimmer.restore(Some(0.4)), None);
        // Too low to dim: nothing to give back either.
        assert_eq!(dimmer.dim(Some(0.05), 1), None);
        assert_eq!(dimmer.restore(Some(0.05)), None);
    }
}
