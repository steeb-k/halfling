//! Colors and the stylesheet. Two built-in palettes, after GNOME's, with the
//! accent for the cursor and the selection.

use gtk::gdk;
use halfling_config::{Accent, Terminal};

pub struct Palette {
    pub foreground: &'static str,
    pub background: &'static str,
    pub colors: [&'static str; 16],
}

pub const DARK: Palette = Palette {
    foreground: "#f6f5f4",
    background: "#1d1d20",
    colors: [
        "#3d3846", "#e0434b", "#2ec27e", "#f5c211", "#3584e4", "#a368c0", "#0ab9dc", "#c0bfbc",
        "#77767b", "#f66151", "#57e389", "#f8e45c", "#62a0ea", "#c061cb", "#4fd2fd", "#ffffff",
    ],
};

/// Darker inks, so that yellow and the bright colors stay readable on white.
pub const LIGHT: Palette = Palette {
    foreground: "#1e1e1e",
    background: "#ffffff",
    colors: [
        "#1e1e1e", "#c01c28", "#1b7f50", "#8f6200", "#1a5fb4", "#813d9c", "#007184", "#77767b",
        "#5e5c64", "#e01b24", "#218a58", "#9c6e03", "#2a74d0", "#9141ac", "#00839a", "#3d3846",
    ],
};

pub fn rgba(text: &str) -> gdk::RGBA {
    gdk::RGBA::parse(text).unwrap_or(gdk::RGBA::BLACK)
}

/// The application's stylesheet. Targets are at least 44 px.
pub fn css(config: &Terminal, accent: Accent, dark: bool) -> String {
    let palette = if dark { &DARK } else { &LIGHT };
    let (background, foreground) = (palette.background, palette.foreground);
    let padding = config.padding;
    format!(
        "{accent}\
         window.halfling-terminal {{ background: transparent; box-shadow: none; }}\n\
         window.halfling-terminal .terminal-body {{ color: {foreground}; \
         border-bottom: 1px solid alpha({foreground}, 0.2); }}\n\
         window.halfling-terminal vte-terminal {{ padding: {padding}px; }}\n\
         window.halfling-terminal scrolledwindow {{ background: transparent; }}\n\
         .halfling-terminal .terminal-bar, .halfling-terminal tabbar .box {{ \
         background: {background}; }}\n\
         .halfling-terminal .terminal-bar {{ padding: 2px 6px; }}\n\
         .halfling-terminal .terminal-bar button, .halfling-terminal .terminal-bar entry {{ \
         min-height: 44px; min-width: 44px; }}\n\
         .halfling-terminal tabbar .box {{ padding-top: 0; padding-bottom: 0; }}\n\
         .halfling-terminal tabbar tab {{ min-height: 44px; padding-top: 0; \
         padding-bottom: 0; }}\n\
         .halfling-terminal tabbar .end-action {{ padding-top: 0; padding-bottom: 0; }}\n\
         .halfling-terminal tabbar tabbox {{ padding-top: 0; padding-bottom: 0; }}\n\
         .halfling-terminal tabbar tab button {{ min-width: 44px; min-height: 44px; }}\n\
         .halfling-terminal tabbar .end-action button {{ min-width: 44px; min-height: 44px; \
         padding: 0; }}\n\
         .halfling-terminal popover.menu modelbutton {{ min-height: 44px; }}\n",
        accent = accent.css(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_color_is_one() {
        for palette in [DARK, LIGHT] {
            for color in palette
                .colors
                .iter()
                .chain([&palette.foreground, &palette.background])
            {
                assert!(gdk::RGBA::parse(*color).is_ok(), "{color}");
            }
        }
    }
}
