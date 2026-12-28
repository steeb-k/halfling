//! The arithmetic of volume and brightness keys. Levels are fractions (1.0 is
//! 100%); steps and limits are whole percents, as in the config.

/// The nearest whole percent, so that steps do not drift.
fn percent(level: f64) -> i64 {
    (level * 100.0).round() as i64
}

fn level(percent: i64) -> f64 {
    percent as f64 / 100.0
}

pub fn volume_up(current: f64, step: u32, max: u32) -> f64 {
    let (current, max) = (percent(current), i64::from(max));
    // Something else may have set it above the limit; up must not lower it.
    if current >= max {
        level(current)
    } else {
        level((current + i64::from(step)).min(max))
    }
}

pub fn volume_down(current: f64, step: u32) -> f64 {
    level((percent(current) - i64::from(step)).max(0))
}

pub fn volume_set(to: u32, max: u32) -> f64 {
    level(i64::from(to.min(max)))
}

pub fn brightness_up(current: f64, step: u32, min: u32) -> f64 {
    level((percent(current) + i64::from(step)).clamp(i64::from(min), 100))
}

pub fn brightness_down(current: f64, step: u32, min: u32) -> f64 {
    level((percent(current) - i64::from(step)).clamp(i64::from(min), 100))
}

pub fn brightness_set(to: u32, min: u32) -> f64 {
    level(i64::from(to.clamp(min.min(100), 100)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_steps_and_stops_at_the_limits() {
        assert_eq!(volume_up(0.40, 5, 100), 0.45);
        assert_eq!(volume_up(0.98, 5, 100), 1.0);
        assert_eq!(volume_up(1.0, 5, 100), 1.0);
        assert_eq!(volume_up(1.2, 5, 100), 1.2);
        assert_eq!(volume_up(1.2, 5, 150), 1.25);
        assert_eq!(volume_down(0.03, 5), 0.0);
        assert_eq!(volume_down(1.2, 5), 1.15);
        assert_eq!(volume_set(40, 100), 0.4);
        assert_eq!(volume_set(130, 100), 1.0);
    }

    #[test]
    fn steps_do_not_drift() {
        let mut volume = 0.0;
        for _ in 0..20 {
            volume = volume_up(volume + 0.001, 5, 100);
        }
        assert_eq!(volume, 1.0);
    }

    #[test]
    fn brightness_never_goes_below_the_minimum() {
        assert_eq!(brightness_down(0.04, 5, 1), 0.01);
        assert_eq!(brightness_down(0.01, 5, 1), 0.01);
        assert_eq!(brightness_down(0.0, 5, 1), 0.01);
        assert_eq!(brightness_up(0.98, 5, 1), 1.0);
        assert_eq!(brightness_set(0, 1), 0.01);
        assert_eq!(brightness_set(100, 1), 1.0);
        assert_eq!(brightness_set(0, 0), 0.0);
    }
}
