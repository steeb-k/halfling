//! Icons and pictures named by a sender. Files are checked before they are
//! read: what a sender points at is not to be trusted.

use std::cell::RefCell;
use std::fs;
use std::rc::Rc;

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

/// A picture file, if it is a sensible one, no larger than `side` a side.
/// Blocks: not for the main loop.
pub fn from_file(path: &str, side: i32) -> Option<gdk::Texture> {
    // Not a pipe or a device, which could be read for ever.
    let metadata = fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > FILE_BYTES {
        return None;
    }
    let (_, width, height) = Pixbuf::file_info(path)?;
    if width > FILE_SIDE || height > FILE_SIDE {
        return None;
    }
    let pixbuf = Pixbuf::from_file_at_scale(path, side, side, true).ok()?;
    Some(gdk::Texture::for_pixbuf(&pixbuf))
}

/// The files a card has shown last, so that filling it in anew does not make
/// them blink.
#[derive(Default)]
pub struct Files(Rc<RefCell<Vec<(String, gdk::Texture)>>>);

/// A card has an icon and a picture.
const FILES: usize = 2;

impl Files {
    /// Shows an icon name or a file. False if there is nothing to show. A file
    /// is read off the main loop, which one made to be slow would hold up; if it
    /// turns out to be no picture, the icon `otherwise` stands in for it, or the
    /// widget is hidden.
    pub fn show(&self, widget: &gtk::Image, source: &str, otherwise: Option<&'static str>) -> bool {
        if !source.starts_with('/') {
            return show_named(widget, source);
        }
        let known = self
            .0
            .borrow()
            .iter()
            .find(|(path, _)| path == source)
            .map(|(_, texture)| texture.clone());
        match &known {
            Some(texture) => widget.set_paintable(Some(texture)),
            None => widget.set_icon_name(otherwise),
        }
        let (path, shown, widget) = (source.to_owned(), self.0.clone(), widget.downgrade());
        glib::spawn_future_local(async move {
            let read = path.clone();
            let texture = gio::spawn_blocking(move || from_file(&read, SIDE)).await;
            // The card may have been filled in with something else since.
            let Some(widget) = widget.upgrade() else {
                return;
            };
            let mut shown = shown.borrow_mut();
            shown.retain(|(other, _)| *other != path);
            match texture.ok().flatten() {
                Some(texture) => {
                    widget.set_paintable(Some(&texture));
                    shown.insert(0, (path, texture));
                    shown.truncate(FILES);
                }
                None if otherwise.is_some() => widget.set_icon_name(otherwise),
                None => widget.set_visible(false),
            }
        });
        true
    }
}

fn show_named(widget: &gtk::Image, source: &str) -> bool {
    let known = gdk::Display::default()
        .is_some_and(|display| gtk::IconTheme::for_display(&display).has_icon(source));
    if known {
        widget.set_icon_name(Some(source));
    }
    known
}

/// Shows the icon of the application with this desktop entry.
pub fn show_application(widget: &gtk::Image, entry: &str) -> bool {
    if show_named(widget, entry) {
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
