//! WCAG's contrast ratio, to check that words can be read over what is behind
//! them.

/// The relative luminance of an sRGB color.
pub fn luminance(color: [u8; 3]) -> f64 {
    let [r, g, b] = color.map(|part| {
        let part = f64::from(part) / 255.0;
        if part <= 0.04045 {
            part / 12.92
        } else {
            ((part + 0.055) / 1.055).powf(2.4)
        }
    });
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
/// A password entry is the text color at this opacity over what is behind it,
pub const ENTRY_FILL: f64 = 0.1;
/// and its placeholder, "Password", the text color at this one.
pub const DIM_TEXT: f64 = 0.55;

/// The least contrast of the words over any part of `pixels` (three bytes
/// each): white, an error, and the entry's placeholder.
pub fn worst(pixels: &[u8]) -> (f64, f64, f64) {
    let mut worst = (f64::MAX, f64::MAX, f64::MAX);
    for &pixel in pixels.as_chunks::<3>().0 {
        let entry = over(WHITE, ENTRY_FILL, pixel);
        let placeholder = over(WHITE, DIM_TEXT, entry);
        worst = (
            worst.0.min(ratio(WHITE, pixel)),
            worst.1.min(ratio(ERROR, pixel)),
            worst.2.min(ratio(placeholder, entry)),
        );
    }
    worst
}

#[cfg(test)]
mod tests {
    use halfling_config::Accent;

    use super::*;
    use crate::generated::{self, DEFAULT_SEED, Spec};

    /// Nothing is put behind the words over the blurred wallpaper: they read
    /// without. The default arrangement, and a sample of others at the
    /// smallest size, where the blur leaves the most.
    #[test]
    fn words_read_over_the_blurred_wallpaper() {
        let amber = Accent::default();
        let sizes = [(1280, 800, 2.0), (1280, 800, 1.0), (1920, 1080, 1.0)];
        let defaults = sizes
            .into_iter()
            .map(|(w, h, s)| Spec::new((w, h), s, DEFAULT_SEED, amber));
        let others = (0..100).map(|seed| Spec::new((1280, 800), 2.0, seed, amber));
        for spec in defaults.chain(others) {
            let field = generated::blurred_field(&spec.clear_of_the_prompt()).unwrap();
            let (white, error, placeholder) = worst(&field.data);
            assert!(white >= 4.5 && error >= 4.5, "{spec:?} {white} {error}");
            assert!(placeholder >= 4.5, "{spec:?} {placeholder}");
        }
    }

    /// White words read over any field at all, in any accent: under the dim no
    /// pixel is lighter than white is.
    #[test]
    fn white_reads_over_any_dimmed_color() {
        let lightest = [crate::backdrop::dimmed(255); 3];
        assert!(ratio(WHITE, lightest) >= 4.5);
        assert!((ratio([0; 3], WHITE) - 21.0).abs() < 1e-9);
    }
}
