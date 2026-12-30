//! How far the dropdown is down, as a function of time. No GTK.
//!
//! The slide is a critically damped spring, solved exactly for each step, so
//! that a late frame lands where it should be by then and nothing depends on
//! the frame rate. Turning round keeps the position and the velocity.

/// The longest step taken at once: after a stall the motion goes on from where
/// it was seen rather than jumping.
const LONGEST_STEP: f64 = 0.05;
/// A fade's length, in seconds.
const FADE: f64 = 0.12;
/// The first steps of a motion take no more than a frame's time each. Taking
/// the picture and drawing it for the first time can make those frames late,
/// and the motion would begin with a jump.
const FIRST_STEPS: u32 = 3;

/// What the motion is seen on.
#[derive(Debug, Clone, Copy)]
pub struct Screen {
    /// The time between two frames, in seconds.
    pub frame: f64,
    /// One device pixel, in parts of the height.
    pub pixel: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Style {
    Slide { stiffness: f64 },
    Fade,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Gone; the surface can be unmapped.
    Hidden,
    Opening,
    Open,
    Closing,
}

#[derive(Debug, Clone, Default)]
pub struct Motion {
    /// 0 is hidden, 1 is fully shown.
    position: f64,
    velocity: f64,
    open: bool,
    /// The frame time of the last step, in microseconds; `None` at rest.
    last: Option<i64>,
    /// Steps taken since it was last at rest.
    steps: u32,
}

impl Motion {
    /// Heads for shown or hidden from wherever it is.
    pub fn head(&mut self, open: bool, style: Style) {
        self.open = open;
        if style == Style::None {
            self.settle();
        }
    }

    /// Gone at once, as for a lock.
    pub fn snap_hidden(&mut self) {
        self.open = false;
        self.settle();
    }

    fn settle(&mut self) {
        self.position = self.target();
        self.velocity = 0.0;
        self.last = None;
        self.steps = 0;
    }

    fn target(&self) -> f64 {
        if self.open { 1.0 } else { 0.0 }
    }

    /// Whether it is shown or on its way there.
    pub fn opening(&self) -> bool {
        self.open
    }

    /// How much is to be seen, 0 to 1.
    pub fn position(&self) -> f64 {
        self.position.clamp(0.0, 1.0)
    }

    pub fn phase(&self) -> Phase {
        let there = self.position == self.target() && self.velocity == 0.0;
        match (self.open, there) {
            (true, true) => Phase::Open,
            (true, false) => Phase::Opening,
            (false, true) => Phase::Hidden,
            (false, false) => Phase::Closing,
        }
    }

    /// Advances to the frame at `now` microseconds. The first call of a motion
    /// only notes the time. True while there is more to do.
    pub fn step(&mut self, now: i64, style: Style, screen: Screen) -> bool {
        if matches!(self.phase(), Phase::Open | Phase::Hidden) {
            self.last = None;
            return false;
        }
        let Some(last) = self.last.replace(now) else {
            return true;
        };
        self.steps += 1;
        let longest = if self.steps <= FIRST_STEPS {
            screen.frame.min(LONGEST_STEP)
        } else {
            LONGEST_STEP
        };
        let dt = ((now - last).max(0) as f64 / 1e6).min(longest);
        let target = self.target();
        match style {
            Style::Slide { stiffness } => {
                let w = stiffness.max(1.0).sqrt();
                let x = self.position - target;
                let c = self.velocity + w * x;
                let decay = (-w * dt).exp();
                self.position = target + (x + c * dt) * decay;
                self.velocity = (self.velocity - w * c * dt) * decay;
                // Arrived once what is left cannot be seen: less than half a
                // pixel, at a speed that would not carry it further.
                let near = screen.pixel / 2.0;
                if (self.position - target).abs() < near && self.velocity.abs() < near * w * 2.0 {
                    self.settle();
                }
            }
            Style::Fade => {
                let change = dt / FADE;
                self.velocity = 0.0;
                self.position = if self.open {
                    (self.position + change).min(1.0)
                } else {
                    (self.position - change).max(0.0)
                };
                if self.position == target {
                    self.settle();
                }
            }
            Style::None => self.settle(),
        }
        !matches!(self.phase(), Phase::Open | Phase::Hidden)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SLIDE: Style = Style::Slide { stiffness: 800.0 };
    const FRAME: i64 = 16_667;
    const SCREEN: Screen = Screen {
        frame: 1.0 / 60.0,
        pixel: 1.0 / 1000.0,
    };

    /// Steps until at rest; the positions seen.
    fn run(motion: &mut Motion, clock: &mut i64, style: Style) -> Vec<f64> {
        let mut seen = Vec::new();
        while motion.step(*clock, style, SCREEN) {
            seen.push(motion.position());
            *clock += FRAME;
            assert!(seen.len() < 200, "never arrives");
        }
        seen.push(motion.position());
        seen
    }

    #[test]
    fn it_opens_and_closes() {
        let (mut motion, mut clock) = (Motion::default(), 1_000_000);
        assert_eq!(motion.phase(), Phase::Hidden);
        motion.head(true, SLIDE);
        assert_eq!(motion.phase(), Phase::Opening);
        let seen = run(&mut motion, &mut clock, SLIDE);
        assert_eq!(seen[0], 0.0, "the first frame shows nothing");
        assert!(seen.windows(2).all(|w| w[1] >= w[0]), "no bounce");
        assert_eq!(motion.phase(), Phase::Open);
        // Around a third of a second.
        assert!((12..30).contains(&seen.len()), "{}", seen.len());

        motion.head(false, SLIDE);
        let seen = run(&mut motion, &mut clock, SLIDE);
        assert!(seen.windows(2).all(|w| w[1] <= w[0]));
        assert_eq!(motion.phase(), Phase::Hidden);
        assert_eq!(motion.position(), 0.0);
    }

    #[test]
    fn turning_round_keeps_position_and_velocity() {
        let (mut motion, mut clock) = (Motion::default(), 0);
        motion.head(true, SLIDE);
        for _ in 0..6 {
            motion.step(clock, SLIDE, SCREEN);
            clock += FRAME;
        }
        let (position, velocity) = (motion.position, motion.velocity);
        assert!(position > 0.1 && position < 0.9 && velocity > 0.0);
        motion.head(false, SLIDE);
        assert_eq!((motion.position, motion.velocity), (position, velocity));
        // Still going down for a moment, then back.
        motion.step(clock, SLIDE, SCREEN);
        assert!(motion.position > position);
        let seen = run(&mut motion, &mut clock, SLIDE);
        assert_eq!(*seen.last().unwrap(), 0.0);
        // No step is a jump.
        assert!(seen.windows(2).all(|w| (w[1] - w[0]).abs() < 0.2));
    }

    #[test]
    fn a_stall_does_not_throw_it_to_the_end() {
        let mut motion = Motion::default();
        motion.head(true, SLIDE);
        for frame in 0..5 {
            motion.step(frame * FRAME, SLIDE, SCREEN);
        }
        let before = motion.position();
        motion.step(2_000_000, SLIDE, SCREEN);
        assert!(motion.position() - before < 0.5);
    }

    #[test]
    fn late_first_frames_do_not_make_it_jump() {
        let mut motion = Motion::default();
        motion.head(true, SLIDE);
        motion.step(0, SLIDE, SCREEN);
        // The picture took 50 ms, and drawing it for the first time 30.
        motion.step(50_000, SLIDE, SCREEN);
        assert!(motion.position() < 0.1, "{}", motion.position());
        motion.step(80_000, SLIDE, SCREEN);
        assert!(motion.position() < 0.3, "{}", motion.position());
        // Turned round later, a late frame is caught up with as ever.
        motion.step(80_000 + FRAME, SLIDE, SCREEN);
        motion.head(false, SLIDE);
        assert!(motion.steps >= FIRST_STEPS);
    }

    #[test]
    fn the_last_step_is_not_seen() {
        for pixel in [1.0 / 200.0, 1.0 / 1000.0, 1.0 / 4000.0] {
            let screen = Screen { pixel, ..SCREEN };
            let (mut motion, mut clock) = (Motion::default(), 0);
            motion.head(true, SLIDE);
            let mut before = 0.0;
            while motion.step(clock, SLIDE, screen) {
                before = motion.position();
                clock += FRAME;
            }
            // One pixel at most, whatever the display.
            assert!(1.0 - before < pixel * 1.5, "{pixel} {before}");
        }
    }

    #[test]
    fn a_fade_is_short_and_none_is_at_once() {
        let (mut motion, mut clock) = (Motion::default(), 0);
        motion.head(true, Style::Fade);
        let seen = run(&mut motion, &mut clock, Style::Fade);
        assert!((7..=11).contains(&seen.len()), "{}", seen.len());

        motion.head(false, Style::None);
        assert_eq!(motion.phase(), Phase::Hidden);
        motion.head(true, Style::None);
        assert_eq!(motion.phase(), Phase::Open);
        assert!(!motion.step(0, Style::None, SCREEN));
    }

    #[test]
    fn a_lock_mid_slide_hides_at_once() {
        let mut motion = Motion::default();
        motion.head(true, SLIDE);
        motion.step(0, SLIDE, SCREEN);
        motion.step(FRAME, SLIDE, SCREEN);
        motion.snap_hidden();
        assert_eq!(motion.phase(), Phase::Hidden);
        assert_eq!(motion.position(), 0.0);
        assert!(!motion.step(2 * FRAME, SLIDE, SCREEN));
    }
}
