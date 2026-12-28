//! The popups: a layer surface of their own, never taking the keyboard, on the
//! output that was focused when it appeared.

use std::rc::Rc;

use astal4::prelude::WindowExt as _;
use gtk::accessible::Property;
use gtk::prelude::*;
use halfling_config::PopupPosition;
use halfling_services::notifications::Shown;

use super::card::Card;
use crate::app::Msg;

const NAMESPACE: &str = "halfling-notifications";
/// Between the surface and the screen edges or bar; the cards have their own
/// margin for their shadows.
const MARGIN: i32 = 4;
const WIDTH: i32 = 360;

/// Where the surface sits and which way the cards run. It takes no space of its
/// own and keeps clear of other surfaces' space, so niri puts it beside a bar
/// on any side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placement {
    pub top: bool,
    pub bottom: bool,
    pub left: bool,
    pub right: bool,
    /// The newest card is at the edge the popups come from.
    pub newest_on_top: bool,
}

pub fn placement(position: PopupPosition) -> Placement {
    use PopupPosition as P;
    let top = matches!(position, P::TopRight | P::TopLeft | P::TopCenter);
    Placement {
        top,
        bottom: !top,
        left: matches!(position, P::TopLeft | P::BottomLeft),
        right: matches!(position, P::TopRight | P::BottomRight),
        newest_on_top: top,
    }
}

pub struct Popups {
    shell: relm4::Sender<Msg>,
    window: astal4::Window,
    column: gtk::Box,
    cards: Vec<Rc<Card>>,
    position: PopupPosition,
}

impl Popups {
    /// Built at once, and mapped only while there is something to show.
    pub fn new(shell: &relm4::Sender<Msg>) -> Self {
        let window = astal4::Window::builder().namespace(NAMESPACE).build();
        window.add_css_class("halfling-notifications");
        window.set_title(Some("halfling notifications"));
        window.update_property(&[Property::Label("Notification popups")]);
        window.set_layer(astal4::Layer::Overlay);
        window.set_keymode(astal4::Keymode::None);
        window.set_exclusivity(astal4::Exclusivity::Normal);
        astal4::prelude::WindowExt::set_margin(&window, MARGIN);
        // So that it shrinks when cards go.
        window.set_resizable(false);
        window.set_hide_on_close(true);
        let column = gtk::Box::new(gtk::Orientation::Vertical, 0);
        column.set_width_request(WIDTH);
        window.set_child(Some(&column));
        window.set_application(Some(&relm4::main_application()));
        let mut popups = Self {
            shell: shell.clone(),
            window,
            column,
            cards: Vec::new(),
            position: PopupPosition::TopRight,
        };
        popups.anchor();
        popups
    }

    pub fn set_position(&mut self, position: PopupPosition) {
        if self.position != position {
            self.position = position;
            self.anchor();
            self.order();
        }
    }

    fn anchor(&mut self) {
        use astal4::WindowAnchor as Anchor;
        let at = placement(self.position);
        let mut anchor = if at.top { Anchor::TOP } else { Anchor::BOTTOM };
        if at.left {
            anchor |= Anchor::LEFT;
        }
        if at.right {
            anchor |= Anchor::RIGHT;
        }
        self.window.set_anchor(anchor);
    }

    /// `popups` has the newest first.
    pub fn show(&mut self, popups: &[Shown]) {
        let kept: Vec<_> = popups
            .iter()
            .map(|shown| {
                let id = shown.notification.id;
                let card = self
                    .cards
                    .iter()
                    .find(|card| card.id == id)
                    .cloned()
                    .unwrap_or_else(|| Card::new(id, false, &self.shell));
                card.show(shown, &self.shell);
                card
            })
            .collect();
        for card in &self.cards {
            if !kept.iter().any(|other| other.id == card.id) {
                self.column.remove(&card.root);
            }
        }
        self.cards = kept;
        self.order();
        if self.cards.is_empty() {
            self.window.set_visible(false);
        } else if !self.window.is_visible() {
            // No monitor is set: niri puts it on the focused output.
            self.window.set_visible(true);
        }
    }

    fn order(&self) {
        let mut cards: Vec<_> = self.cards.iter().collect();
        if !placement(self.position).newest_on_top {
            cards.reverse();
        }
        let mut before: Option<&gtk::Box> = None;
        for card in cards {
            if card.root.parent().is_none() {
                self.column.append(&card.root);
            }
            self.column.reorder_child_after(&card.root, before);
            before = Some(&card.root);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_position_has_its_edges() {
        use PopupPosition as P;
        for (position, top, left, right) in [
            (P::TopRight, true, false, true),
            (P::TopLeft, true, true, false),
            (P::TopCenter, true, false, false),
            (P::BottomRight, false, false, true),
            (P::BottomLeft, false, true, false),
            (P::BottomCenter, false, false, false),
        ] {
            let at = placement(position);
            assert_eq!(
                (at.top, at.bottom, at.left, at.right, at.newest_on_top),
                (top, !top, left, right, top),
                "{position:?}"
            );
        }
    }
}
