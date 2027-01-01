//! WCAG's contrast ratio, to check that words can be read over what is behind
//! them.

use crate::generated::constants::BACKGROUND;

/// One part of an sRGB color as light.
pub fn linear(part: u8) -> f64 {
    let part = f64::from(part) / 255.0;
    if part <= 0.04045 {
        part / 12.92
    } else {
        ((part + 0.055) / 1.055).powf(2.4)
    }
}

/// The relative luminance of an sRGB color.
pub fn luminance(color: [u8; 3]) -> f64 {
    let [r, g, b] = color.map(linear);
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// From 1, alike, to 21, black and white.
pub fn ratio(one: [u8; 3], other: [u8; 3]) -> f64 {
    let (one, other) = (luminance(one), luminance(other));
    (one.max(other) + 0.05) / (one.min(other) + 0.05)
}

/// `top` at this opacity over `under`.
pub fn over(top: [u8; 3], opacity: f64, under: [u8; 3]) -> [u8; 3] {
    std::array::from_fn(|at| {
        (f64::from(top[at]) * opacity + f64::from(under[at]) * (1.0 - opacity)).round() as u8
    })
}

/// The colors of the words on the lock and login screens, in the dark style.
pub const WHITE: [u8; 3] = [255; 3];
/// libadwaita's red for errors, the darkest it has had.
pub const ERROR: [u8; 3] = [0xff, 0x7b, 0x63];
/// Over halfling's own wallpaper the password entry is solid, in `style.css`,
pub const ENTRY: [u8; 3] = [0x23, 0x24, 0x27];
/// and errors and warnings stand on its background color at this opacity.
pub const MESSAGE_BACKING: f64 = 0.9;
/// An entry's placeholder, "Password", is the text color at this opacity.
pub const DIM_TEXT: f64 = 0.55;

/// The contrast of "Password" in the entry.
pub fn placeholder() -> f64 {
    ratio(over(WHITE, DIM_TEXT, ENTRY), ENTRY)
}

/// The least contrast over any part of `pixels` (three bytes each) of white
/// words straight on it, and of an error on its backing there.
pub fn worst(pixels: &[u8]) -> (f64, f64) {
    let mut worst = (f64::MAX, f64::MAX);
    for &pixel in pixels.as_chunks::<3>().0 {
        let backed = over(BACKGROUND, MESSAGE_BACKING, pixel);
        worst = (
            worst.0.min(ratio(WHITE, pixel)),
            worst.1.min(ratio(ERROR, backed)),
        );
    }
    worst
}

#[cfg(test)]
mod tests {
    use halfling_config::Accent;

    use super::*;
    use crate::generated::{self, DEFAULT_SEED, Spec};

    /// Over the softened wallpaper white words stand as they are, errors and
    /// warnings on their backing and the entry solid. The default arrangement,
    /// and a sample of others at the smallest size.
    #[test]
    fn words_read_over_the_softened_wallpaper() {
        for name in ["amber", "#f9f06b", "#0047ff"] {
            let accent = Accent::parse(name).unwrap();
            let sizes = [(1280, 800, 2.0), (1280, 800, 1.0), (1920, 1080, 1.0)];
            let defaults = sizes
                .into_iter()
                .map(|(w, h, s)| Spec::new((w, h), s, DEFAULT_SEED, accent));
            let others = (0..50).map(|seed| Spec::new((1280, 800), 2.0, seed, accent));
            for spec in defaults.chain(others) {
                let field = generated::blurred_field(&spec.clear_of_the_prompt()).unwrap();
                let (white, error) = worst(&field.data);
                assert!(white >= 4.5 && error >= 4.5, "{spec:?} {white} {error}");
            }
        }
        assert!(placeholder() >= 4.5);
        assert!(ratio(ERROR, ENTRY) >= 4.5);
    }

    /// The numbers above are the style sheet's.
    #[test]
    fn the_style_sheet_has_the_backings() {
        let css = include_str!("style.css");
        let hex = |[r, g, b]: [u8; 3]| format!("#{r:02x}{g:02x}{b:02x}");
        assert!(css.contains(&format!("background-color: {};", hex(ENTRY))));
        assert!(css.contains(&format!("background-color: {};", hex(BACKGROUND))));
        let [r, g, b] = BACKGROUND;
        let backing = (MESSAGE_BACKING * 100.0).round();
        assert!(css.contains(&format!("rgb({r} {g} {b} / {backing}%)")));
        assert!((ratio([0; 3], WHITE) - 21.0).abs() < 1e-9);
    }
}
