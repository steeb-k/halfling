//! The animation: the column of short bars scrolls by whole slots past the
//! middle one, where a bar grows, takes the accent and reaches the tall bar.
//! All of it is arithmetic on the mark's units; nothing here draws.

/// Distance from one slot's top to the next, in the mark's units.
pub const PITCH: f64 = 40.0;
pub const BAR_HEIGHT: f64 = 28.0;
pub const BAR_RADIUS: f64 = 6.0;
/// The slot that joins the tall bar, counted from the top.
pub const CENTER: f64 = 2.0;
/// The length of the bar in that slot.
pub const FULL: f64 = 104.0;
/// The length of a bar half way to it, whatever its own is. It keeps the
/// nearer of two bars the longer one at every instant.
const HALFWAY: f64 = 81.0;
/// The slots the mark has.
const SLOTS: f64 = 5.0;
/// How far past the first and last slot a bar has faded out, in slots.
const FADE: f64 = 0.5;

/// The endless column's own lengths, repeating. Items 0, 1, 3 and 4 are the
/// mark's; item 2 is in the middle at rest, where its own length is not seen.
pub const STRIP: [f64; 8] = [58.0, 42.0, 34.0, 50.0, 34.0, 58.0, 42.0, 50.0];

/// Slots scrolled up, and then down again.
pub const REACH: u32 = 3;
/// Drawings from one slot to the next.
pub const STEPS: u32 = 9;
/// All the drawings: a rest at each of the four places and what is between.
pub const FRAMES: u32 = REACH * STEPS + 1;

/// Plymouth's refresh calls a second.
pub const TICKS_PER_SECOND: u32 = 50;
/// Calls a move rests before it starts.
pub const REST_TICKS: u32 = 7;
/// Calls one drawing of a move stays up.
pub const STEP_TICKS: u32 = 2;
/// Calls for one slot, rest and move: half a second.
pub const MOVE_TICKS: u32 = REST_TICKS + STEPS * STEP_TICKS;
/// Calls for the whole loop: three seconds.
pub const LOOP_TICKS: u32 = 2 * REACH * MOVE_TICKS;

fn smooth(t: f64) -> f64 {
    t * t * (3.0 - 2.0 * t)
}

/// How many slots the column has moved up in drawing `frame`.
pub fn offset(frame: u32) -> f64 {
    let frame = frame.min(FRAMES - 1);
    let (whole, part) = (frame / STEPS, frame % STEPS);
    f64::from(whole) + smooth(f64::from(part) / f64::from(STEPS))
}

/// The drawing shown on refresh call `tick`. The theme's script does the same
/// sum.
pub fn frame_at(tick: u32) -> u32 {
    let tick = tick % LOOP_TICKS;
    let (turn, within) = (tick / MOVE_TICKS, tick % MOVE_TICKS);
    let up = turn < REACH;
    let from = STEPS * if up { turn } else { 2 * REACH - turn };
    let step = if within < REST_TICKS {
        0
    } else {
        (within - REST_TICKS) / STEP_TICKS + 1
    };
    if up { from + step } else { from - step }
}

/// One short bar of a drawing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bar {
    /// Its place in slots from the top; between two while it moves.
    pub at: f64,
    pub width: f64,
    /// From ink (0) to accent (1).
    pub accent: f64,
    pub opacity: f64,
}

/// The bars that show with the column moved up by `offset` slots.
pub fn bars(offset: f64) -> Vec<Bar> {
    // Items from just above the first slot to just below the last.
    let first = (offset - FADE).floor() as i32;
    let last = (offset + SLOTS - 1.0 + FADE).ceil() as i32;
    (first..=last)
        .filter_map(|item| {
            let at = f64::from(item) - offset;
            let beyond = (-at).max(at - (SLOTS - 1.0)).max(0.0);
            let opacity = 1.0 - beyond / FADE;
            if opacity <= 0.0 {
                return None;
            }
            let own = STRIP[item.rem_euclid(STRIP.len() as i32) as usize];
            let away = (at - CENTER).abs();
            let width = if away <= 0.5 {
                FULL + (HALFWAY - FULL) * (2.0 * away)
            } else if away < 1.0 {
                HALFWAY + (own - HALFWAY) * (2.0 * away - 1.0)
            } else {
                own
            };
            Some(Bar {
                at,
                width,
                accent: (1.0 - away).clamp(0.0, 1.0),
                opacity,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Where the tall bar starts.
    const TALL: f64 = 102.0;

    fn every_offset() -> impl Iterator<Item = f64> {
        // Every drawing, and much finer than them.
        (0..FRAMES)
            .map(offset)
            .chain((0..=3000).map(|n| f64::from(n) / 1000.0))
    }

    #[test]
    fn at_rest_one_bar_is_joined_and_in_the_accent() {
        for place in 0..=REACH {
            let bars = bars(offset(place * STEPS));
            assert_eq!(bars.len(), 5);
            let joined: Vec<_> = bars.iter().filter(|b| b.width >= TALL).collect();
            assert_eq!(joined.len(), 1);
            assert_eq!((joined[0].at, joined[0].width), (CENTER, FULL));
            assert_eq!(joined[0].accent, 1.0);
            let others = bars.iter().filter(|b| b.at != CENTER);
            for bar in others {
                assert!(bar.accent == 0.0 && bar.width <= 58.0 && bar.opacity == 1.0);
            }
        }
    }

    #[test]
    fn only_the_middle_bar_reaches_the_tall_one() {
        for offset in every_offset() {
            let bars = bars(offset);
            let nearest = bars
                .iter()
                .min_by(|a, b| (a.at - CENTER).abs().total_cmp(&(b.at - CENTER).abs()))
                .unwrap();
            for bar in &bars {
                assert!(bar.width <= nearest.width + 1e-9, "longest at {offset}");
                assert!(
                    bar.accent <= nearest.accent + 1e-9,
                    "most accent at {offset}"
                );
                if (bar.at - CENTER).abs() > (nearest.at - CENTER).abs() + 1e-9 {
                    // More than a pixel of background at the smallest size.
                    assert!(bar.width < TALL - 3.0, "{} at {offset}", bar.width);
                }
            }
            assert!(bars.iter().filter(|b| b.width >= TALL).count() <= 1);
        }
    }

    #[test]
    fn the_loop_closes_and_moves_one_step_at_a_time() {
        assert_eq!(frame_at(0), 0);
        assert_eq!(LOOP_TICKS, 150);
        let mut seen = [false; FRAMES as usize];
        for tick in 0..LOOP_TICKS {
            let (now, next) = (frame_at(tick), frame_at(tick + 1));
            assert!(now.abs_diff(next) <= 1, "{tick}: {now} then {next}");
            seen[now as usize] = true;
        }
        assert!(seen.iter().all(|&s| s));
        assert_eq!(frame_at(LOOP_TICKS - 1), 0);
        assert_eq!(offset(FRAMES - 1), f64::from(REACH));
    }

    /// Down is up played backwards, which the easing must allow.
    #[test]
    fn the_easing_is_the_same_both_ways() {
        for step in 0..=STEPS {
            let there = offset(step);
            let back = offset(STEPS - step);
            assert!((there + back - 1.0).abs() < 1e-12);
        }
    }

    #[test]
    fn the_strips_first_items_are_the_marks() {
        assert_eq!(
            [STRIP[0], STRIP[1], STRIP[3], STRIP[4]],
            [58.0, 42.0, 50.0, 34.0]
        );
        for (at, width) in STRIP.iter().enumerate() {
            assert!([34.0, 42.0, 50.0, 58.0].contains(width));
            assert_ne!(*width, STRIP[(at + 1) % STRIP.len()]);
        }
    }
}
