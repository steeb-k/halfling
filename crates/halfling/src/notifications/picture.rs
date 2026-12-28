//! Icons and pictures named by a sender. Files are checked before they are
//! read: what a sender points at is not to be trusted.

use std::fs;

use gtk::gdk::gdk_pixbuf::Pixbuf;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use halfling_services::notifications::Image;

/// Largest picture file read, in bytes and in pixels a side.
const FILE_BYTES: u64 = 5 * 1024 * 1024;
const FILE_SIDE: i32 = 4096;
/// Pictures are decoded no larger than this.
const SIDE: i32 = 128;

/// Shows data sent with a notification.
pub fn show_data(widget: &gtk::Image, image: &Image) {
    let texture = gdk::MemoryTexture::new(
        image.width as i32,
        image.height as i32,
        gdk::MemoryFormat::R8g8b8a8,
        &glib::Bytes::from(&image.rgba[..]),
        image.width as usize * 4,
    );
    widget.set_paintable(Some(&texture));
}

fn from_file(path: &str) -> Option<gdk::Texture> {
    // Not a pipe or a device, which could be read for ever.
    let metadata = fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > FILE_BYTES {
        return None;
    }
    let (_, width, height) = Pixbuf::file_info(path)?;
    if width > FILE_SIDE || height > FILE_SIDE {
        return None;
    }
    let pixbuf = Pixbuf::from_file_at_scale(path, SIDE, SIDE, true).ok()?;
    Some(gdk::Texture::for_pixbuf(&pixbuf))
}

/// Shows an icon name or a file. False if there is nothing to show.
pub fn show(widget: &gtk::Image, source: &str) -> bool {
    if source.starts_with('/') {
        let texture = from_file(source);
        widget.set_paintable(texture.as_ref());
        return texture.is_some();
    }
    let known = gdk::Display::default()
        .is_some_and(|display| gtk::IconTheme::for_display(&display).has_icon(source));
    if known {
        widget.set_icon_name(Some(source));
    }
    known
}

/// Shows the icon of the application with this desktop entry.
pub fn show_application(widget: &gtk::Image, entry: &str) -> bool {
    if show(widget, entry) {
        return true;
    }
    let id = format!("{entry}.desktop");
    let icon = gio::AppInfo::all()
        .into_iter()
        .find(|app| app.id().is_some_and(|known| known == id.as_str()))
        .and_then(|app| app.icon());
    if let Some(icon) = &icon {
        widget.set_from_gicon(icon);
    }
    icon.is_some()
}
