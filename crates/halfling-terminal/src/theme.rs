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

/// Darker inks, so that the colors stay readable on white, and over a black
/// window at the default opacity.
pub const LIGHT: Palette = Palette {
    foreground: "#1e1e1e",
    background: "#ffffff",
    colors: [
        "#1e1e1e", "#8c141d", "#115032", "#5f4100", "#134685", "#642f79", "#004e5b", "#474649",
        "#4f4d54", "#9d1319", "#155939", "#684902", "#1c4e8c", "#723388", "#005665", "#3d3846",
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

    /// WCAG's contrast of `color` on `palette`'s background at the default
    /// opacity, over a window of one gray.
    fn contrast(palette: &Palette, color: &str, behind: f32) -> f32 {
        let alpha = Terminal::default().opacity as f32 / 100.0;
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
        let under = of(palette.background).map(|c| c * alpha + behind * (1.0 - alpha));
        let (one, two) = (luminance(of(color)), luminance(under));
        (one.max(two) + 0.05) / (one.min(two) + 0.05)
    }

    #[test]
    fn colors_read_over_the_worst_window_behind() {
        let read = |palette: &Palette, color: &str, behind| {
            let found = contrast(palette, color, behind);
            assert!(found >= 4.5, "{color}: {found}");
        };
        read(&DARK, DARK.foreground, 1.0);
        // Not black and the grays and inks meant to be dim, nor red, blue and
        // magenta, which would have to turn pastel.
        for at in [2, 3, 6, 7, 10, 11, 14, 15] {
            read(&DARK, DARK.colors[at], 1.0);
        }
        for color in LIGHT.colors.iter().chain([&LIGHT.foreground]) {
            read(&LIGHT, color, 0.0);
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
