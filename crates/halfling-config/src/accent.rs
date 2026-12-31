//! `appearance.accent`: one of GNOME's named accent colors or one's own, and
//! the color of text on it.

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// halfling's own amber, the default, then libadwaita's accents with its values.
pub const NAMED: [(&str, [u8; 3]); 10] = [
    ("amber", AMBER),
    ("blue", [0x35, 0x84, 0xe4]),
    ("teal", [0x21, 0x90, 0xa4]),
    ("green", [0x3a, 0x94, 0x4a]),
    ("yellow", [0xc8, 0x88, 0x00]),
    ("orange", [0xed, 0x5b, 0x00]),
    ("red", [0xe6, 0x2d, 0x42]),
    ("pink", [0xd5, 0x61, 0x99]),
    ("purple", [0x91, 0x41, 0xac]),
    ("slate", [0x6f, 0x83, 0x96]),
];

const AMBER: [u8; 3] = [0xf5, 0xa5, 0x24];
/// Amber as the logo has it on light backgrounds.
const AMBER_ON_LIGHT: [u8; 3] = [0xb8, 0x6e, 0x00];
/// libadwaita's light window background, the less forgiving of it and the
/// view's white.
const LIGHT_WINDOW: [u8; 3] = [0xfa, 0xfa, 0xfb];
/// The tile behind the application icon.
const TILE: [u8; 3] = [0x11, 0x13, 0x17];
/// For text on a background.
const TEXT: f64 = 4.5;
/// For marks that are not text, such as a cursor.
const MARK: f64 = 3.0;

/// `rgb`, darkened only as far as it takes to stand on a light window.
fn darkened(rgb: [u8; 3], wanted: f64) -> [u8; 3] {
    (0..=100)
        .rev()
        .map(|percent| rgb.map(|c| (u32::from(c) * percent / 100) as u8))
        .find(|&color| contrast(color, LIGHT_WINDOW) >= wanted)
        .unwrap_or([0; 3])
}

/// Hue in sixths of a turn, saturation and lightness.
fn to_hsl(rgb: [u8; 3]) -> (f64, f64, f64) {
    let [r, g, b] = rgb.map(|c| f64::from(c) / 255.0);
    let (most, least) = (r.max(g).max(b), r.min(g).min(b));
    let (chroma, lightness) = (most - least, (most + least) / 2.0);
    if chroma == 0.0 {
        return (0.0, 0.0, lightness);
    }
    let hue = if most == r {
        ((g - b) / chroma).rem_euclid(6.0)
    } else if most == g {
        (b - r) / chroma + 2.0
    } else {
        (r - g) / chroma + 4.0
    };
    (
        hue,
        chroma / (1.0 - (2.0 * lightness - 1.0).abs()),
        lightness,
    )
}

fn from_hsl((hue, saturation, lightness): (f64, f64, f64)) -> [u8; 3] {
    let chroma = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation;
    let second = chroma * (1.0 - (hue % 2.0 - 1.0).abs());
    let (r, g, b) = match hue as u32 {
        0 => (chroma, second, 0.0),
        1 => (second, chroma, 0.0),
        2 => (0.0, chroma, second),
        3 => (0.0, second, chroma),
        4 => (second, 0.0, chroma),
        _ => (chroma, 0.0, second),
    };
    let least = lightness - chroma / 2.0;
    [r, g, b].map(|c| ((c + least) * 255.0).round().clamp(0.0, 255.0) as u8)
}

/// `rgb` with its lightness moved toward `end` (0 or 1), hue and saturation
/// kept, only as far as it takes to reach `wanted` against `background`.
fn shaded(rgb: [u8; 3], end: f64, background: [u8; 3], wanted: f64) -> [u8; 3] {
    let (hue, saturation, lightness) = to_hsl(rgb);
    (0..=200)
        .map(|step| {
            let to = lightness + (end - lightness) * f64::from(step) / 200.0;
            if step == 0 {
                rgb
            } else {
                from_hsl((hue, saturation, to))
            }
        })
        .find(|&color| contrast(color, background) >= wanted)
        .unwrap_or(if end > 0.5 { [255; 3] } else { [0; 3] })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Accent {
    /// An index into [`NAMED`].
    Named(usize),
    Custom([u8; 3]),
}

impl Default for Accent {
    fn default() -> Self {
        Self::Named(0)
    }
}

/// WCAG's relative luminance.
fn luminance(rgb: [u8; 3]) -> f64 {
    let part = |value: u8| {
        let c = f64::from(value) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * part(rgb[0]) + 0.7152 * part(rgb[1]) + 0.0722 * part(rgb[2])
}

/// From 1 to 21.
pub fn contrast(a: [u8; 3], b: [u8; 3]) -> f64 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// White text, as GNOME has it, is kept down to this contrast.
const WHITE_DOWN_TO: f64 = 3.0;

impl Accent {
    pub fn parse(text: &str) -> Result<Self, String> {
        if let Some(at) = NAMED.iter().position(|(name, _)| *name == text) {
            return Ok(Self::Named(at));
        }
        text.strip_prefix('#')
            .filter(|hex| hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|hex| u32::from_str_radix(hex, 16).ok())
            .map(|n| {
                let [_, r, g, b] = n.to_be_bytes();
                Self::Custom([r, g, b])
            })
            .ok_or_else(|| {
                let names: Vec<_> = NAMED.iter().map(|(name, _)| *name).collect();
                format!(
                    "\"{text}\" is not an accent color: {} or #rrggbb",
                    names.join(", ")
                )
            })
    }

    /// As written in the file.
    pub fn text(self) -> String {
        match self {
            Self::Named(at) => NAMED[at.min(NAMED.len() - 1)].0.into(),
            Self::Custom(_) => self.hex(),
        }
    }

    pub fn rgb(self) -> [u8; 3] {
        match self {
            Self::Named(at) => NAMED[at.min(NAMED.len() - 1)].1,
            Self::Custom(rgb) => rgb,
        }
    }

    pub fn hex(self) -> String {
        hex(self.rgb())
    }

    /// Black or white, whichever can be read on it.
    pub fn foreground(self) -> &'static str {
        if contrast(self.rgb(), [255; 3]) >= WHITE_DOWN_TO {
            "#ffffff"
        } else {
            "#000000"
        }
    }

    /// The accent of GNOME's closest to this one, for programs that only know
    /// those.
    pub fn nearest(self) -> &'static str {
        if let Self::Named(at) = self
            && self.rgb() != AMBER
        {
            return NAMED[at.min(NAMED.len() - 1)].0;
        }
        let [r, g, b] = self.rgb();
        // A gray is slate, whatever its number is near.
        if r.max(g).max(b) - r.min(g).min(b) < 40 {
            return "slate";
        }
        let distance = |[x, y, z]: [u8; 3]| {
            let d = |a: u8, b: u8| (i32::from(a) - i32::from(b)).pow(2);
            let mean = (i32::from(r) + i32::from(x)) / 2;
            (512 + mean) * d(r, x) / 256 + 4 * d(g, y) + (767 - mean) * d(b, z) / 256
        };
        NAMED
            .iter()
            .filter(|(name, _)| !matches!(*name, "slate" | "amber"))
            .min_by_key(|(_, rgb)| distance(*rgb))
            .map_or("blue", |(name, _)| name)
    }

    /// A color so light that what is drawn on it is dark.
    pub fn is_light(self) -> bool {
        self.foreground() == "#000000"
    }

    /// A light color in place of itself where it is drawn on the window: as it
    /// is in the dark style, darker in the light one.
    fn on_window(self, dark: bool, wanted: f64) -> [u8; 3] {
        let rgb = self.rgb();
        if dark || !self.is_light() {
            return rgb;
        }
        let from = if rgb == AMBER { AMBER_ON_LIGHT } else { rgb };
        darkened(from, wanted)
    }

    /// For accent-colored text and icons on a light accent's window, which
    /// libadwaita would otherwise derive: `None` leaves a darker color to it.
    pub fn text_color(self, dark: bool) -> Option<[u8; 3]> {
        self.is_light().then(|| self.on_window(dark, TEXT))
    }

    /// For a thin mark on the window, such as an underline cursor.
    pub fn mark_color(self, dark: bool) -> [u8; 3] {
        self.on_window(dark, MARK)
    }

    /// For a graphic, such as the logo, on a light background: at least as
    /// far from it as the logo's own amber is (3.8:1, past the 3:1 a graphic
    /// needs). Amber is that file's color exactly; a color already that far is
    /// left as it is.
    pub fn graphic_color(self) -> [u8; 3] {
        let rgb = self.rgb();
        if rgb == AMBER {
            return AMBER_ON_LIGHT;
        }
        shaded(
            rgb,
            0.0,
            LIGHT_WINDOW,
            contrast(AMBER_ON_LIGHT, LIGHT_WINDOW),
        )
    }

    /// For the application icon's dark tile: as it is, unless so dark that it
    /// would not be seen there.
    pub fn tile_color(self) -> [u8; 3] {
        let rgb = self.rgb();
        if contrast(rgb, TILE) >= 1.5 {
            return rgb;
        }
        shaded(rgb, 1.0, TILE, MARK)
    }

    /// Tells GTK and libadwaita, in both of the ways styles name the accent.
    /// To be loaded again when the style turns dark or light. It says all of
    /// it for every accent: one sheet is laid over another on the login screen.
    pub fn css(self, dark: bool) -> String {
        let (color, over) = (self.hex(), self.foreground());
        // Text in a light accent is our shade; in another, libadwaita's own
        // derivation of one.
        let (variable, named, knob) = match self.text_color(dark) {
            Some(text) => (hex(text), hex(text), over),
            None => {
                let lightness = if dark { "max(l, 0.85)" } else { "min(l, 0.5)" };
                (
                    "oklab(from var(--accent-bg-color) var(--standalone-color-oklab))".into(),
                    format!("oklab(from @accent_bg_color {lightness} a b)"),
                    "#ffffff",
                )
            }
        };
        format!(
            ":root {{ --accent-bg-color: {color}; --accent-fg-color: {over}; \
             --accent-color: {variable}; }}\n\
             @define-color accent_bg_color {color};\n\
             @define-color accent_fg_color {over};\n\
             @define-color accent_color {named};\n\
             switch:checked > slider {{ background-color: {knob}; }}\n"
        )
    }
}

fn hex([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

impl Serialize for Accent {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.text())
    }
}

impl<'de> Deserialize<'de> for Accent {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::parse(&String::deserialize(deserializer)?).map_err(D::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_colors() {
        for (name, _) in NAMED {
            let accent = Accent::parse(name).unwrap();
            assert_eq!(accent.text(), name);
            // Amber is halfling's alone; see below.
            if name != "amber" {
                assert_eq!(accent.nearest(), name);
            }
        }
        assert_eq!(Accent::parse("#FF8000").unwrap().text(), "#ff8000");
        for bad in ["", "Blue", "#fff", "#gggggg", "ff8000", "#+12345", "red;}"] {
            assert!(Accent::parse(bad).is_err(), "{bad}");
        }
        assert_eq!(Accent::Custom([250, 100, 10]).nearest(), "orange");
        assert_eq!(Accent::Custom([250, 250, 250]).nearest(), "slate");
        assert_eq!(Accent::Custom([10, 200, 40]).nearest(), "green");
    }

    #[test]
    fn amber_is_the_default_and_the_first() {
        let amber = Accent::default();
        assert_eq!(amber.text(), "amber");
        assert_eq!(amber.hex(), "#f5a524");
        assert_eq!(amber.foreground(), "#000000");
        // GNOME has no amber.
        assert_eq!(amber.nearest(), "yellow");
        assert_eq!(Accent::Custom(AMBER).nearest(), "yellow");
    }

    #[test]
    fn amber_can_be_read_in_both_styles() {
        let (amber, white) = (Accent::default(), [255; 3]);
        // On a background filled with it, in either style.
        assert!(contrast(AMBER, [0; 3]) >= 10.0);
        // The logo's light shade alone is short of 4.5 on both backgrounds.
        assert!((3.8..3.9).contains(&contrast(AMBER_ON_LIGHT, LIGHT_WINDOW)));
        assert!((3.9..4.1).contains(&contrast(AMBER_ON_LIGHT, white)));
        let light = amber.text_color(false).unwrap();
        assert_eq!(hex(light), "#a76400");
        assert!(contrast(light, LIGHT_WINDOW) >= 4.5 && contrast(light, white) >= 4.5);
        assert_eq!(amber.text_color(true), Some(AMBER));
        // libadwaita's dark window and view.
        assert!(contrast(AMBER, [0x22, 0x22, 0x26]) >= 7.5);
        assert!(contrast(AMBER, [0x1d, 0x1d, 0x20]) >= 8.0);
        assert_eq!(amber.mark_color(false), AMBER_ON_LIGHT);
        assert_eq!(amber.mark_color(true), AMBER);
    }

    #[test]
    fn a_light_color_of_ones_own_is_darkened_for_text() {
        for rgb in [[255; 3], [254, 254, 200], [255, 255, 0], [0, 255, 255]] {
            let accent = Accent::Custom(rgb);
            let light = accent.text_color(false).unwrap();
            assert!(contrast(light, LIGHT_WINDOW) >= 4.5, "{rgb:?}");
            assert!(contrast(light, [255; 3]) >= 4.5, "{rgb:?}");
            assert_eq!(accent.text_color(true), Some(rgb));
            assert!(contrast(rgb, [0; 3]) >= 4.5);
            assert!(accent.css(false).contains("--accent-color"));
        }
        // A darker one is libadwaita's to derive.
        let blue = Accent::parse("blue").unwrap();
        assert_eq!(blue.text_color(false), None);
        assert_eq!(blue.mark_color(false), blue.rgb());
        assert!(
            blue.css(false)
                .contains("oklab(from @accent_bg_color min(l, 0.5) a b)")
        );
        assert!(blue.css(true).contains("max(l, 0.85)"));
        // Laid over amber's sheet, nothing of amber's is left.
        for said in ["--accent-color:", "define-color accent_color", "> slider"] {
            assert!(blue.css(false).contains(said), "{said}");
            assert!(Accent::default().css(false).contains(said), "{said}");
        }
    }

    #[test]
    fn graphics_on_light_backgrounds() {
        assert_eq!(Accent::default().graphic_color(), AMBER_ON_LIGHT);
        // The method that derives the others comes close to the owner's shade.
        let target = contrast(AMBER_ON_LIGHT, LIGHT_WINDOW);
        let derived = shaded(AMBER, 0.0, LIGHT_WINDOW, target);
        for (a, b) in derived.into_iter().zip(AMBER_ON_LIGHT) {
            assert!(a.abs_diff(b) <= 10, "{derived:?}");
        }
        let hostile = [[255; 3], [255, 255, 0], [0, 255, 255], [128, 128, 128]];
        let all = NAMED
            .iter()
            .map(|(name, _)| Accent::parse(name).unwrap())
            .chain(hostile.map(Accent::Custom));
        for accent in all {
            assert!(
                contrast(accent.graphic_color(), LIGHT_WINDOW) >= 3.0,
                "{accent:?}"
            );
        }
        // Dark enough already.
        let purple = Accent::parse("purple").unwrap();
        assert_eq!(purple.graphic_color(), purple.rgb());
    }

    #[test]
    fn text_on_the_accent_can_be_read() {
        let hostile = [
            [255, 255, 255],
            [0, 0, 0],
            [254, 254, 200],
            [1, 1, 40],
            [255, 255, 0],
            [128, 128, 128],
        ];
        let all = NAMED
            .iter()
            .map(|(name, _)| Accent::parse(name).unwrap())
            .chain(hostile.map(Accent::Custom));
        for accent in all {
            let over = if accent.foreground() == "#ffffff" {
                [255; 3]
            } else {
                [0; 3]
            };
            assert!(contrast(accent.rgb(), over) >= 3.0, "{accent:?}");
        }
        // Every color there is has one of the two well apart.
        for r in (0..=255).step_by(17) {
            for g in (0..=255).step_by(17) {
                for b in (0..=255).step_by(17) {
                    let accent = Accent::Custom([r, g, b]);
                    let over = if accent.foreground() == "#ffffff" {
                        [255; 3]
                    } else {
                        [0; 3]
                    };
                    assert!(contrast([r, g, b], over) >= 3.0);
                }
            }
        }
    }
}
