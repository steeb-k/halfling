//! The pages.

pub mod about;
pub mod appearance;
pub mod bar;
pub mod clipboard;
pub mod displays;
pub mod idle;
pub mod launcher;
pub mod notifications;

use adw::prelude::*;

/// Has `dialog` open with its button called `label` focused. By itself it loses
/// the focus to the last one in a narrow window, where the buttons move to
/// another box once the dialog has its size, and Enter presses that.
fn focus_first(dialog: &adw::AlertDialog, label: &str) {
    fn find(widget: &gtk::Widget, label: &str) -> Option<gtk::Button> {
        if let Some(button) = widget.downcast_ref::<gtk::Button>()
            && button.label().as_deref() == Some(label)
        {
            return Some(button.clone());
        }
        let children = std::iter::successors(widget.first_child(), WidgetExt::next_sibling);
        children.into_iter().find_map(|child| find(&child, label))
    }
    let Some(button) = find(dialog.upcast_ref(), label) else {
        return;
    };
    let frames = std::cell::Cell::new(0);
    dialog.add_tick_callback(move |_, _| {
        // Called ahead of the layout, so the first has been done by the second.
        frames.set(frames.get() + 1);
        if frames.get() < 3 {
            return gtk::glib::ControlFlow::Continue;
        }
        button.grab_focus();
        gtk::glib::ControlFlow::Break
    });
}
