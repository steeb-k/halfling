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

/// Green, yellow, cyan and white are lighter than GNOME's, so that text in
/// them reads at the default opacity over a white window.
pub const DARK: Palette = Palette {
    foreground: "#f6f5f4",
    background: "#1d1d20",
    colors: [
        "#3d3846", "#e0434b", "#75deae", "#f5c51b", "#3584e4", "#a368c0", "#4fdbf7", "#cbcac8",
        "#77767b", "#f66151", "#88ebab", "#f8e45c", "#62a0ea", "#c061cb", "#90e3fe", "#ffffff",
    ],
};

/// Darker inks, so that the colors read on white. They are no darker than that:
/// programs also write in black on them (tmux's bar, htop's header), and both
/// that and the colors over a black window at the default opacity have to do.
pub const LIGHT: Palette = Palette {
    foreground: "#1e1e1e",
    background: "#ffffff",
    colors: [
        "#1e1e1e", "#c51d29", "#177348", "#875c00", "#1c64bc", "#8e44ac", "#006f81", "#6d6c71",
        "#5e5c64", "#d71a22", "#1d7c4f", "#906503", "#276dc4", "#9e47bb", "#00788d", "#3d3846",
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

    /// WCAG's contrast of `color` on `under` at `alpha`, over a window of one
    /// gray.
    fn contrast(color: &str, under: &str, alpha: f32, behind: f32) -> f32 {
        let luminance = |channels: [f32; 3]| {
            let [r, g, b] = channels.map(|value| {
                if value <= 0.04045 {
                    value / 12.92
                } else {
                    ((value + 0.055) / 1.055).powf(2.4)
                }
            });
            0.2126 * r + 0.7152 * g + 0.0722 * b
        };
        let of = |text: &str| {
            let color = rgba(text);
            [color.red(), color.green(), color.blue()]
        };
        let under = of(under).map(|c| c * alpha + behind * (1.0 - alpha));
        let (one, two) = (luminance(of(color)), luminance(under));
        (one.max(two) + 0.05) / (one.min(two) + 0.05)
    }

    #[test]
    fn colors_read_over_the_worst_window_behind() {
        let alpha = Terminal::default().opacity as f32 / 100.0;
        let read = |color: &str, under: &str, alpha, behind, least| {
            let found = contrast(color, under, alpha, behind);
            assert!(found >= least, "{color} on {under}: {found}");
        };
        read(DARK.foreground, DARK.background, alpha, 1.0, 4.5);
        // Not black and the grays and inks meant to be dim, nor red, blue and
        // magenta, which would have to turn pastel.
        for at in [2, 3, 6, 7, 10, 11, 14, 15] {
            read(DARK.colors[at], DARK.background, alpha, 1.0, 4.5);
        }
        for color in LIGHT.colors.iter().chain([&LIGHT.foreground]) {
            read(color, LIGHT.background, 1.0, 0.0, 4.5);
            read(color, LIGHT.background, alpha, 0.0, 2.8);
        }
        // Black on the colors, but for the grays near it in the light palette.
        for palette in [&DARK, &LIGHT] {
            for at in [1, 2, 3, 4, 5, 6, 7, 9, 10, 11, 12, 13, 14] {
                read(palette.colors[0], palette.colors[at], 1.0, 0.0, 2.7);
            }
        }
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
