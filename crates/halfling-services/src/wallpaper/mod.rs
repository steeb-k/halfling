//! What the wallpaper browser is made of, apart from pictures and widgets: the
//! search of the folders, the lists of backgrounds that GNOME's packages ship,
//! and the cache of small pictures. Everything here may block.

pub mod cache;
pub mod scan;
mod xml;

pub use scan::{Found, Limits, Places, Scan, Step, folder_pictures, scan, step};
