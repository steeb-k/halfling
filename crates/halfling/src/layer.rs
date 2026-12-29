//! Layer-shell windows: what each surface asks of the compositor.

use gtk::gdk;
use gtk::prelude::*;
use gtk4_layer_shell::LayerShell;
pub use gtk4_layer_shell::{Edge, KeyboardMode, Layer};

/// What a surface does about room at the screen's edges.
#[derive(Debug, Clone, Copy)]
pub enum Zone {
    /// Reserves its own size, as a bar does.
    Reserve,
    /// Reserves nothing and stays clear of what others reserved.
    Clear,
    /// Reserves nothing and covers what others reserved.
    Ignore,
}

/// A hidden window that will be a layer surface once mapped. niri puts it on
/// the focused output unless [`place_on`] says otherwise.
pub fn window(namespace: &str, layer: Layer, keyboard: KeyboardMode, zone: Zone) -> gtk::Window {
    let window = gtk::Window::new();
    // A surface mapped with no size at all never shows, even once it has
    // content.
    window.set_size_request(1, 1);
    // Has to happen before the window is realized.
    window.init_layer_shell();
    window.set_namespace(Some(namespace));
    window.set_layer(layer);
    window.set_keyboard_mode(keyboard);
    match zone {
        Zone::Reserve => window.auto_exclusive_zone_enable(),
        Zone::Clear => window.set_exclusive_zone(0),
        Zone::Ignore => window.set_exclusive_zone(-1),
    }
    window
}

/// Anchors to exactly these edges. Two opposite ones stretch the surface.
pub fn anchor(window: &gtk::Window, edges: &[Edge]) {
    for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
        window.set_anchor(edge, edges.contains(&edge));
    }
}

/// Distance from these edges of the screen, in logical pixels.
pub fn margin(window: &gtk::Window, edges: &[Edge], pixels: i32) {
    for &edge in edges {
        // Named in full: widgets have margins of their own.
        LayerShell::set_margin(window, edge, pixels);
    }
}

pub fn place_on(window: &gtk::Window, monitor: &gdk::Monitor) {
    window.set_monitor(Some(monitor));
}

/// On `monitor`, or wherever niri puts it.
pub fn place(window: &gtk::Window, monitor: Option<&gdk::Monitor>) {
    window.set_monitor(monitor);
}

/// Every edge.
pub const ALL: [Edge; 4] = [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right];
