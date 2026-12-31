//! Colors and the stylesheet. Two built-in palettes, after GNOME's, with the
//! accent for the cursor and the selection.

use gtk::gdk;
use halfling_config::{Accent, Terminal};

/// GTK asks the compositor for blur behind whatever it blurs itself by at
/// least this much (a radius of 20, which is twice this). The compositor's own
/// settings say how strong its blur is.
const BLUR: u32 = 10;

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
pub fn css(config: &Terminal, accent: Accent, dark: bool, opacity: u32) -> String {
    let palette = if dark { &DARK } else { &LIGHT };
    let (background, foreground) = (palette.background, palette.foreground);
    let padding = config.padding;
    // The bars are one sheet with the terminal, as clear as it is.
    let alpha = f64::from(opacity) / 100.0;
    format!(
        "{accent}\
         window.halfling-terminal {{ background: transparent; box-shadow: none; }}\n\
         window.halfling-terminal .terminal-body {{ color: {foreground}; \
         border-bottom: 1px solid alpha({foreground}, 0.2); }}\n\
         window.halfling-terminal vte-terminal {{ padding: {padding}px; }}\n\
         window.halfling-terminal scrolledwindow {{ background: transparent; }}\n\
         .halfling-terminal .terminal-backdrop {{ backdrop-filter: blur({BLUR}px); }}\n\
         .halfling-terminal .terminal-bar, .halfling-terminal tabbar .box {{ \
         background: alpha({background}, {alpha}); }}\n\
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
        accent = accent.css(dark),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bars_are_as_clear_as_the_terminal() {
        let css = css(&Terminal::default(), Accent::default(), true, 80);
        assert!(css.contains("background: alpha(#1d1d20, 0.8)"), "{css}");
        assert!(css.contains("backdrop-filter: blur(10px)"), "{css}");
    }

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
