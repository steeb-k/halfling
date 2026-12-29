//! The rectangle chosen for a region recording: plain numbers, in the logical
//! pixels of one output.

/// The smallest side that can be chosen.
pub const LEAST: i32 = 16;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// The size of the output the rectangle stays on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bounds {
    pub width: i32,
    pub height: i32,
}

/// What a drag took hold of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grip {
    Move,
    /// A new rectangle from this corner.
    New(i32, i32),
    Edges {
        left: bool,
        right: bool,
        top: bool,
        bottom: bool,
    },
}

/// Half of the output, in its middle: there is something to adjust, and to
/// confirm, without a drag.
pub fn initial(bounds: Bounds) -> Rect {
    let (width, height) = (bounds.width / 2, bounds.height / 2);
    Rect {
        x: (bounds.width - width) / 2,
        y: (bounds.height - height) / 2,
        width,
        height,
    }
}

/// What a press at `(x, y)` takes hold of; `reach` is how near an edge counts.
pub fn hit(rect: Rect, x: i32, y: i32, reach: i32) -> Grip {
    let right_side = rect.x + rect.width;
    let bottom_side = rect.y + rect.height;
    let inside_x = x >= rect.x - reach && x <= right_side + reach;
    let inside_y = y >= rect.y - reach && y <= bottom_side + reach;
    if !(inside_x && inside_y) {
        return Grip::New(x, y);
    }
    // In a small rectangle the middle still moves it.
    let across = reach.min(rect.width / 3);
    let down = reach.min(rect.height / 3);
    let left = x <= rect.x + across;
    let right = !left && x >= right_side - across;
    let top = y <= rect.y + down;
    let bottom = !top && y >= bottom_side - down;
    if left || right || top || bottom {
        Grip::Edges {
            left,
            right,
            top,
            bottom,
        }
    } else {
        Grip::Move
    }
}

/// The span from `a` to `b`, whichever is first, within `0..=limit` and at
/// least [`LEAST`] long.
fn span(a: i32, b: i32, limit: i32) -> (i32, i32) {
    let (a, b) = (a.clamp(0, limit), b.clamp(0, limit));
    let start = a.min(b);
    let length = (a.max(b) - start).max(LEAST.min(limit));
    (start.min(limit - length), length)
}

fn between(x0: i32, y0: i32, x1: i32, y1: i32, bounds: Bounds) -> Rect {
    let (x, width) = span(x0, x1, bounds.width);
    let (y, height) = span(y0, y1, bounds.height);
    Rect {
        x,
        y,
        width,
        height,
    }
}

/// Where a drag of `(dx, dy)` from `start` has taken the rectangle.
pub fn drag(start: Rect, grip: Grip, dx: i32, dy: i32, bounds: Bounds) -> Rect {
    match grip {
        Grip::Move => move_by(start, dx, dy, bounds),
        Grip::New(x, y) => between(x, y, x + dx, y + dy, bounds),
        Grip::Edges {
            left,
            right,
            top,
            bottom,
        } => between(
            start.x + if left { dx } else { 0 },
            start.y + if top { dy } else { 0 },
            start.x + start.width + if right { dx } else { 0 },
            start.y + start.height + if bottom { dy } else { 0 },
            bounds,
        ),
    }
}

pub fn move_by(rect: Rect, dx: i32, dy: i32, bounds: Bounds) -> Rect {
    Rect {
        x: (rect.x + dx).clamp(0, (bounds.width - rect.width).max(0)),
        y: (rect.y + dy).clamp(0, (bounds.height - rect.height).max(0)),
        ..rect
    }
}

/// Grows or shrinks, from the right and bottom; at the far side of the output
/// it grows the other way.
pub fn resize_by(rect: Rect, dw: i32, dh: i32, bounds: Bounds) -> Rect {
    let width = (rect.width + dw).clamp(LEAST.min(bounds.width), bounds.width);
    let height = (rect.height + dh).clamp(LEAST.min(bounds.height), bounds.height);
    Rect {
        x: rect.x.min(bounds.width - width),
        y: rect.y.min(bounds.height - height),
        width,
        height,
    }
}

fn physical_side(side: i32, scale: f64) -> i32 {
    (f64::from(side) * scale).round() as i32
}

/// The size of the video, in the output's own pixels.
pub fn physical(rect: Rect, scale: f64) -> (i32, i32) {
    (
        physical_side(rect.width, scale),
        physical_side(rect.height, scale),
    )
}

/// The nearest side, no longer than `limit`, that is an even number of pixels,
/// as video encoders want.
fn even_side(side: i32, scale: f64, limit: i32) -> i32 {
    (0..=8)
        .flat_map(|off| [side - off, side + off])
        .find(|&s| s >= 2 && s <= limit && physical_side(s, scale) % 2 == 0)
        .unwrap_or(side)
}

pub fn snap(rect: Rect, scale: f64, bounds: Bounds) -> Rect {
    let width = even_side(rect.width, scale, bounds.width);
    let height = even_side(rect.height, scale, bounds.height);
    Rect {
        x: rect.x.min(bounds.width - width).max(0),
        y: rect.y.min(bounds.height - height).max(0),
        width,
        height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Bounds = Bounds {
        width: 640,
        height: 400,
    };

    fn rect(x: i32, y: i32, width: i32, height: i32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn a_press_takes_an_edge_a_corner_the_middle_or_starts_anew() {
        let at = rect(100, 100, 200, 100);
        assert_eq!(hit(at, 200, 150, 24), Grip::Move);
        assert_eq!(hit(at, 500, 50, 24), Grip::New(500, 50));
        let edges = |left, right, top, bottom| Grip::Edges {
            left,
            right,
            top,
            bottom,
        };
        assert_eq!(hit(at, 90, 90, 24), edges(true, false, true, false));
        assert_eq!(hit(at, 310, 150, 24), edges(false, true, false, false));
        assert_eq!(hit(at, 200, 205, 24), edges(false, false, false, true));
        // A tiny one can still be moved.
        assert_eq!(hit(rect(10, 10, 20, 20), 20, 20, 24), Grip::Move);
    }

    #[test]
    fn nothing_leaves_the_output_or_gets_too_small() {
        let at = rect(100, 100, 200, 100);
        assert_eq!(
            drag(at, Grip::Move, -500, 900, SCREEN),
            rect(0, 300, 200, 100)
        );
        // An edge dragged past the other one turns the rectangle round.
        let left = Grip::Edges {
            left: true,
            right: false,
            top: false,
            bottom: false,
        };
        assert_eq!(drag(at, left, 250, 0, SCREEN), rect(300, 100, 50, 100));
        assert_eq!(drag(at, left, -900, 0, SCREEN), rect(0, 100, 300, 100));
        assert_eq!(
            drag(at, Grip::New(630, 390), 100, 100, SCREEN),
            rect(624, 384, LEAST, LEAST)
        );
        assert_eq!(resize_by(at, 900, -900, SCREEN), rect(0, 100, 640, LEAST));
        assert_eq!(resize_by(rect(440, 0, 200, 100), 10, 0, SCREEN).x, 430);
        assert_eq!(move_by(at, 1000, 0, SCREEN).x, 440);
        assert_eq!(initial(SCREEN), rect(160, 100, 320, 200));
    }

    #[test]
    fn sizes_are_even_in_the_outputs_pixels() {
        let at = rect(1, 3, 101, 33);
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0, 3.0] {
            let snapped = snap(at, scale, SCREEN);
            let (width, height) = physical(snapped, scale);
            assert!(width % 2 == 0 && height % 2 == 0, "{scale}: {snapped:?}");
            assert!((snapped.width - 101).abs() <= 3 && (snapped.height - 33).abs() <= 3);
        }
        assert_eq!(snap(at, 2.0, SCREEN), at);
        assert_eq!(snap(at, 1.0, SCREEN), rect(1, 3, 100, 32));
        assert_eq!(physical(rect(0, 0, 320, 200), 2.0), (640, 400));
        // The whole output stays on it.
        let whole = snap(
            rect(0, 0, 639, 399),
            1.0,
            Bounds {
                width: 639,
                height: 399,
            },
        );
        assert_eq!((whole.width, whole.height), (638, 398));
    }
}
