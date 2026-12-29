//! The password entry.

use adw::prelude::*;
use gtk::glib;
use gtk::glib::translate::ToGlibPtr;
use halfling_auth::secret::Secret;

pub fn password_entry() -> gtk::PasswordEntry {
    let entry = gtk::PasswordEntry::new();
    entry.set_show_peek_icon(true);
    entry.set_width_request(320);
    entry.set_halign(gtk::Align::Center);
    entry.set_placeholder_text(Some("Password"));
    entry.update_property(&[gtk::accessible::Property::Label("Password")]);
    entry
}

/// The entry's text, copied straight from GTK's buffer (which is wiped by GTK)
/// into one of ours, with no other copy made. `None` if it is too long.
pub fn take_secret(entry: &gtk::PasswordEntry) -> Option<Secret> {
    let editable: &gtk::Editable = entry.upcast_ref();
    let pointer: *mut gtk::ffi::GtkEditable = editable.to_glib_none().0;
    // SAFETY: the pointer is valid while `entry` is, and the string it returns
    // until the entry changes, which cannot happen in between.
    unsafe {
        let text = gtk::ffi::gtk_editable_get_text(pointer);
        if text.is_null() {
            return Some(Secret::new());
        }
        Secret::copy_of(std::ffi::CStr::from_ptr(text).to_bytes())
    }
}

/// Nobody has said who they are yet. Pasting into the entry and showing it
/// would let anybody read the session's clipboard, copying would leave a
/// password there, and GTK's inspector opens with a key.
pub fn seal(window: &gtk::Window, entry: &gtk::PasswordEntry) {
    window.connect_enable_debugging(|window, _| {
        glib::signal::signal_stop_emission_by_name(window, "enable-debugging");
        true
    });
    let Some(text) = entry.first_child().and_downcast::<gtk::Text>() else {
        log::error!("the password entry is not built as expected; pasting works in it");
        return;
    };
    text.connect_paste_clipboard(|text| {
        glib::signal::signal_stop_emission_by_name(text, "paste-clipboard");
    });
    text.connect_copy_clipboard(|text| {
        glib::signal::signal_stop_emission_by_name(text, "copy-clipboard");
    });
    text.connect_cut_clipboard(|text| {
        glib::signal::signal_stop_emission_by_name(text, "cut-clipboard");
    });
}
