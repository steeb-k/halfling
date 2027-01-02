//! Colors and the stylesheet. The palettes are data in the config crate; the
//! accent is the selection, and the cursor where the palette has none.

use gtk::gdk;
use halfling_config::{Accent, Terminal};

use halfling_config::palettes::Palette;

/// The colors to draw in: the chosen theme's variant for the style.
pub fn palette(config: &Terminal, dark: bool) -> &'static Palette {
    halfling_config::palettes::scheme(&config.colors).palette(dark)
}

/// GTK asks the compositor for blur behind whatever it blurs itself by at
/// least this much (a radius of 20, which is twice this). The compositor's own
/// settings say how strong its blur is.
const BLUR: u32 = 10;

pub fn rgba(text: &str) -> gdk::RGBA {
    gdk::RGBA::parse(text).unwrap_or(gdk::RGBA::BLACK)
}

/// The application's stylesheet. Targets are at least 44 px.
pub fn css(config: &Terminal, accent: Accent, dark: bool, opacity: u32) -> String {
    let palette = palette(config, dark);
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
    use halfling_config::palettes::{HALFLING_DARK as DARK, HALFLING_LIGHT as LIGHT};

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
        for scheme in halfling_config::palettes::SCHEMES {
            for palette in [&scheme.dark, &scheme.light].into_iter().flatten() {
                for color in palette
                    .colors
                    .iter()
                    .chain([&palette.foreground, &palette.background])
                    .chain(palette.cursor.as_ref())
                {
                    assert!(gdk::RGBA::parse(*color).is_ok(), "{color}");
                }
            }
        }
    }

    #[test]
    fn the_theme_and_the_style_choose_the_palette() {
        let mut config = Terminal::default();
        assert_eq!(palette(&config, true), &DARK);
        assert_eq!(palette(&config, false), &LIGHT);
        config.colors = "dracula".into();
        assert_eq!(palette(&config, false).background, "#282a36");
        let css = css(&config, Accent::default(), false, 100);
        assert!(css.contains("alpha(#282a36, 1)"), "{css}");
    }
}
