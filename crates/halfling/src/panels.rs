//! The surfaces that open over the desktop, one at a time: quick settings, the
//! notification list, the launcher, the clipboard picker, the capture toolbar and the
//! wallpaper browser. And where popups go meanwhile.

use halfling_config::{PopupPosition, Position};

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

/// Where popups (the critical ones) go while `open` is, so as not to cover it:
/// across from a panel at a side, and out of the middle for what is in the
/// middle.
pub fn popup_position(
    configured: PopupPosition,
    open: Option<Panel>,
    bar: Position,
) -> PopupPosition {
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
        Some(Panel::QuickSettings | Panel::Notifications) => side(!corner(bar).right),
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
                assert_eq!(popup_position(configured, None, bar), configured);
                for panel in [Panel::QuickSettings, Panel::Notifications] {
                    let at = popup_position(configured, Some(panel), bar);
                    // On the other side from the panel.
                    assert!(if corner(bar).right {
                        left(at)
                    } else {
                        right(at)
                    });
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
            popup_position(P::BottomLeft, Some(Panel::Launcher), Position::Top),
            P::BottomLeft
        );
    }
}
