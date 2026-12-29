//! Application icons. Neither decoding a themed icon nor reading a file holds
//! up the main loop.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};

use crate::notifications::picture;

const GENERIC: &str = "application-x-executable";
/// Logical pixels.
pub const SIZE: i32 = 32;

/// Pictures read from files, by path.
#[derive(Default)]
pub struct Icons(Rc<RefCell<HashMap<String, gdk::Texture>>>);

impl Icons {
    /// Shows an icon name or a file in `image`, or the generic icon. The image
    /// may be given something else before a file has been read.
    pub fn show(&self, image: &gtk::Image, icon: Option<&str>) {
        // Says what the image is to show, for a file read meanwhile.
        image.set_widget_name(icon.unwrap_or_default());
        match icon {
            Some(path) if path.starts_with('/') => self.show_file(image, path),
            icon => show_named(image, icon),
        }
    }

    fn show_file(&self, image: &gtk::Image, path: &str) {
        if let Some(texture) = self.0.borrow().get(path) {
            image.set_paintable(Some(texture));
            return;
        }
        show_named(image, None);
        let (path, known, image) = (path.to_owned(), self.0.clone(), image.downgrade());
        glib::spawn_future_local(async move {
            let read = path.clone();
            let texture = gio::spawn_blocking(move || picture::from_file(&read, SIZE * 2)).await;
            let Some(texture) = texture.ok().flatten() else {
                return;
            };
            if let Some(image) = image.upgrade()
                && image.widget_name() == path.as_str()
            {
                image.set_paintable(Some(&texture));
            }
            known.borrow_mut().insert(path, texture);
        });
    }
}

fn show_named(image: &gtk::Image, name: Option<&str>) {
    let theme = gtk::IconTheme::for_display(&image.display());
    // Some entries give a file name where a name is meant.
    let name = name
        .map(|name| {
            [".png", ".svg", ".xpm"]
                .iter()
                .find_map(|end| name.strip_suffix(end))
                .unwrap_or(name)
        })
        .filter(|name| theme.has_icon(name))
        .unwrap_or(GENERIC);
    // Preloading decodes on a thread of GTK's. No fallback is named: GTK prefers
    // one from the desktop's theme to an application's own icon, which is in
    // `hicolor`.
    let paintable = theme.lookup_icon(
        name,
        &[],
        SIZE,
        image.scale_factor(),
        image.direction(),
        gtk::IconLookupFlags::PRELOAD,
    );
    image.set_paintable(Some(&paintable));
}
