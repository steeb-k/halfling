//! `appearance.accent`: one of GNOME's named accent colors or one's own, and
//! the color of text on it.

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// libadwaita's accents, with its values.
pub const NAMED: [(&str, [u8; 3]); 9] = [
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
        let [r, g, b] = self.rgb();
        format!("#{r:02x}{g:02x}{b:02x}")
    }

    /// Black or white, whichever can be read on it.
    pub fn foreground(self) -> &'static str {
        if contrast(self.rgb(), [255; 3]) >= WHITE_DOWN_TO {
            "#ffffff"
        } else {
            "#000000"
        }
    }

    /// The named accent closest to this one, for programs that only know
    /// those.
    pub fn nearest(self) -> &'static str {
        let Self::Custom([r, g, b]) = self else {
            return NAMED[match self {
                Self::Named(at) => at.min(NAMED.len() - 1),
                Self::Custom(_) => 0,
            }]
            .0;
        };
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
            .filter(|(name, _)| *name != "slate")
            .min_by_key(|(_, rgb)| distance(*rgb))
            .map_or("blue", |(name, _)| name)
    }

    /// Tells GTK and libadwaita, in both of the ways styles name the accent.
    pub fn css(self) -> String {
        let (color, over) = (self.hex(), self.foreground());
        format!(
            ":root {{ --accent-bg-color: {color}; --accent-fg-color: {over}; }}\n\
             @define-color accent_bg_color {color};\n\
             @define-color accent_fg_color {over};\n\
             @define-color accent_color {color};\n"
        )
    }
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
            assert_eq!((accent.text().as_str(), accent.nearest()), (name, name));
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
