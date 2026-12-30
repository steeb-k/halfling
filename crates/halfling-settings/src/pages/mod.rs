//! The pages.

pub mod about;
pub mod appearance;
pub mod bar;
pub mod capture;
pub mod clipboard;
pub mod displays;
pub mod gestures;
pub mod idle;
pub mod launcher;
pub mod notifications;
pub mod rules;
pub mod wallpaper;

use adw::prelude::*;

/// Has `dialog` open with its button called `label` focused. By itself it can
/// open with a destructive one focused, whatever its default response, and Enter
/// presses that.
fn focus_first(dialog: &adw::AlertDialog, label: &'static str) {
    fn find(widget: &gtk::Widget, label: &str) -> Option<gtk::Button> {
        if let Some(button) = widget.downcast_ref::<gtk::Button>()
            && button.label().as_deref() == Some(label)
        {
            return Some(button.clone());
        }
        std::iter::successors(widget.first_child(), WidgetExt::next_sibling)
            .find_map(|child| find(&child, label))
    }
    // The buttons are not there before the dialog is on screen.
    let frames = std::cell::Cell::new(0);
    dialog.add_tick_callback(move |dialog, _| {
        frames.set(frames.get() + 1);
        let button = find(dialog.upcast_ref(), label);
        let found = button.is_some_and(|button| button.grab_focus());
        if found || frames.get() >= 10 {
            gtk::glib::ControlFlow::Break
        } else {
            gtk::glib::ControlFlow::Continue
        }
    });
}
