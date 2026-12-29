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

/// Has `dialog` open with its button called `label` focused. By itself it was
/// seen to focus another than its default response, and Enter presses that.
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
    if let Some(button) = find(dialog.upcast_ref(), label) {
        dialog.set_focus(Some(&button));
    }
}
