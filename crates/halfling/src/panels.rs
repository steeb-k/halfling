//! The surfaces that open over the desktop, one at a time: quick settings, the
//! notification list, the launcher, the clipboard picker, the capture toolbar and the
//! wallpaper browser. And where popups go meanwhile.

use halfling_config::{Bar, Module, Part, PopupPosition, Position};

use crate::layer::Edge;
use crate::quick_settings::corner;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    QuickSettings,
    Notifications,
    Launcher,
    Clipboard,
    Capture,
    Wallpapers,
    RulePicker,
}

const ALL: [Panel; 7] = [
    Panel::QuickSettings,
    Panel::Notifications,
    Panel::Launcher,
    Panel::Clipboard,
    Panel::Capture,
    Panel::Wallpapers,
    Panel::RulePicker,
];

/// What gives way when `opening` opens.
pub fn others(opening: Panel) -> impl Iterator<Item = Panel> {
    ALL.into_iter().filter(move |&panel| panel != opening)
}

/// The edges the panel behind the clock is anchored to: at the bar, and by the
/// part of it the clock is in, or the bell. Away from the ends it is centered.
pub fn clock_edges(bar: &Bar) -> Vec<Edge> {
    let part = bar
        .part_of(Module::Clock)
        .or_else(|| bar.part_of(Module::Notifications))
        .unwrap_or(Part::End);
    let (at_bar, start, end) = match bar.position {
        Position::Top => (Edge::Top, Edge::Left, Edge::Right),
        Position::Bottom => (Edge::Bottom, Edge::Left, Edge::Right),
        Position::Left => (Edge::Left, Edge::Top, Edge::Bottom),
        Position::Right => (Edge::Right, Edge::Top, Edge::Bottom),
    };
    match part {
        Part::Start => vec![at_bar, start],
        Part::Center => vec![at_bar],
        Part::End => vec![at_bar, end],
    }
}

/// Where popups (the critical ones) go while `open` is, so as not to cover it:
/// across from a panel at a side, and out of the middle for what is in the
/// middle.
pub fn popup_position(configured: PopupPosition, open: Option<Panel>, bar: &Bar) -> PopupPosition {
    use PopupPosition as P;
    let top = matches!(configured, P::TopRight | P::TopLeft | P::TopCenter);
    let side = |right: bool| match (top, right) {
        (true, true) => P::TopRight,
        (true, false) => P::TopLeft,
        (false, true) => P::BottomRight,
        (false, false) => P::BottomLeft,
    };
    match open {
        None => configured,
        Some(Panel::QuickSettings) => side(!corner(bar.position).right),
        Some(Panel::Notifications) => {
            let edges = clock_edges(bar);
            if edges.contains(&Edge::Right) {
                side(false)
            } else if edges.contains(&Edge::Left) {
                side(true)
            } else if edges.contains(&Edge::Top) {
                // In the middle, and wide: what room there is is across.
                P::BottomRight
            } else {
                P::TopRight
            }
        }
        Some(
            Panel::Launcher
            | Panel::Clipboard
            | Panel::Capture
            | Panel::Wallpapers
            | Panel::RulePicker,
        ) => match configured {
            P::TopCenter | P::BottomCenter => side(true),
            at_a_side => at_a_side,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_panel_at_a_time() {
        for opening in ALL {
            let closed: Vec<_> = others(opening).collect();
            assert_eq!(closed.len(), 6);
            assert!(!closed.contains(&opening));
        }
    }

    #[test]
    fn popups_keep_clear_of_the_open_panel() {
        use PopupPosition as P;
        let all = [
            P::TopRight,
            P::TopLeft,
            P::TopCenter,
            P::BottomRight,
            P::BottomLeft,
            P::BottomCenter,
        ];
        let right = |p| matches!(p, P::TopRight | P::BottomRight);
        let left = |p| matches!(p, P::TopLeft | P::BottomLeft);
        for configured in all {
            for bar in [
                Position::Top,
                Position::Bottom,
                Position::Left,
                Position::Right,
            ] {
                let bar = Bar {
                    position: bar,
                    ..Bar::default()
                };
                let bar = &bar;
                assert_eq!(popup_position(configured, None, bar), configured);
                let at = popup_position(configured, Some(Panel::QuickSettings), bar);
                // On the other side from the panel.
                assert!(if corner(bar.position).right {
                    left(at)
                } else {
                    right(at)
                });
                let at = popup_position(configured, Some(Panel::Notifications), bar);
                match bar.position {
                    Position::Top => assert_eq!(at, P::BottomRight),
                    Position::Bottom => assert_eq!(at, P::TopRight),
                    Position::Left => assert!(right(at)),
                    Position::Right => assert!(left(at)),
                }
                for panel in [
                    Panel::Launcher,
                    Panel::Clipboard,
                    Panel::Capture,
                    Panel::Wallpapers,
                ] {
                    let at = popup_position(configured, Some(panel), bar);
                    assert!(left(at) || right(at));
                }
            }
        }
        assert_eq!(
            popup_position(P::BottomLeft, Some(Panel::Launcher), &Bar::default()),
            P::BottomLeft
        );
    }

    #[test]
    fn the_clocks_panel_opens_at_the_clock() {
        let bar = |position, start: &[Module], center: &[Module], end: &[Module]| Bar {
            position,
            start: start.into(),
            center: center.into(),
            end: end.into(),
            ..Bar::default()
        };
        use Module::{Clock, Notifications as Bell};
        let edges = |bar: &Bar| clock_edges(bar);
        assert_eq!(edges(&Bar::default()), [Edge::Top]);
        // One of an older config, whose bell is the clock's now.
        let old = bar(Position::Top, &[], &[Clock], &[Bell]);
        assert_eq!(edges(&old), [Edge::Top]);
        let ends = bar(Position::Bottom, &[Clock], &[], &[]);
        assert_eq!(edges(&ends), [Edge::Bottom, Edge::Left]);
        let side = bar(Position::Left, &[], &[], &[Clock]);
        assert_eq!(edges(&side), [Edge::Left, Edge::Bottom]);
        let bell = bar(Position::Right, &[Bell], &[], &[]);
        assert_eq!(edges(&bell), [Edge::Right, Edge::Top]);
        let neither = bar(Position::Top, &[], &[], &[]);
        assert_eq!(edges(&neither), [Edge::Top, Edge::Right]);
    }
}
