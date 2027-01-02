//! The dropdown terminal's color themes: the published color values of
//! well-known terminal palettes, as data. A theme with a dark and a light
//! variant follows the style; one with a single variant is used as it is.

/// The colors of one variant of a theme.
#[derive(Debug, PartialEq, Eq)]
pub struct Palette {
    pub foreground: &'static str,
    pub background: &'static str,
    /// The cursor's color; `None` is the accent.
    pub cursor: Option<&'static str>,
    /// The 16 ANSI colors: black to white, then the bright ones.
    pub colors: [&'static str; 16],
}

/// A named theme.
#[derive(Debug, PartialEq, Eq)]
pub struct Scheme {
    /// What the config file says.
    pub id: &'static str,
    /// What the settings app shows.
    pub name: &'static str,
    pub dark: Option<Palette>,
    pub light: Option<Palette>,
}

impl Scheme {
    /// The variant to draw in the dark or the light style: the one of that
    /// style if there is one, else the only one there is.
    pub fn palette(&self, dark: bool) -> &Palette {
        let (wanted, other) = if dark {
            (&self.dark, &self.light)
        } else {
            (&self.light, &self.dark)
        };
        wanted
            .as_ref()
            .or(other.as_ref())
            .expect("a theme has a variant")
    }

    /// Whether the theme has both a dark and a light variant.
    pub fn follows_style(&self) -> bool {
        self.dark.is_some() && self.light.is_some()
    }
}

/// The id of the theme that is ours, and the default.
pub const DEFAULT: &str = "halfling";

/// The theme with this id.
pub fn find(id: &str) -> Option<&'static Scheme> {
    SCHEMES.iter().find(|scheme| scheme.id == id)
}

/// The theme with this id, or ours if there is none.
pub fn scheme(id: &str) -> &'static Scheme {
    find(id).unwrap_or(&SCHEMES[0])
}

/// Green, yellow, cyan and white are lighter than GNOME's, so that text in
/// them reads at the default opacity over a white window.
pub const HALFLING_DARK: Palette = Palette {
    foreground: "#f6f5f4",
    background: "#1d1d20",
    cursor: None,
    colors: [
        "#3d3846", "#e0434b", "#75deae", "#f5c51b", "#3584e4", "#a368c0", "#4fdbf7", "#cbcac8",
        "#77767b", "#f66151", "#88ebab", "#f8e45c", "#62a0ea", "#c061cb", "#90e3fe", "#ffffff",
    ],
};

/// Darker inks, so that the colors read on white. They are no darker than that:
/// programs also write in black on them (tmux's bar, htop's header), and both
/// that and the colors over a black window at the default opacity have to do.
pub const HALFLING_LIGHT: Palette = Palette {
    foreground: "#1e1e1e",
    background: "#ffffff",
    cursor: None,
    colors: [
        "#1e1e1e", "#c51d29", "#177348", "#875c00", "#1c64bc", "#8e44ac", "#006f81", "#6d6c71",
        "#5e5c64", "#d71a22", "#1d7c4f", "#906503", "#276dc4", "#9e47bb", "#00788d", "#3d3846",
    ],
};

const GNOME_COLORS: [&str; 16] = [
    "#171421", "#c01c28", "#26a269", "#a2734c", "#12488b", "#a347ba", "#2aa1b3", "#d0cfcc",
    "#5e5c64", "#f66151", "#33d17a", "#e9ad0c", "#2a7bde", "#c061cb", "#33c7de", "#ffffff",
];

/// Solarized's sixteen colors are the same in both of its variants.
const SOLARIZED_COLORS: [&str; 16] = [
    "#073642", "#dc322f", "#859900", "#b58900", "#268bd2", "#d33682", "#2aa198", "#eee8d5",
    "#002b36", "#cb4b16", "#586e75", "#657b83", "#839496", "#6c71c4", "#93a1a1", "#fdf6e3",
];

pub const SCHEMES: &[Scheme] = &[
    Scheme {
        id: DEFAULT,
        name: "halfling",
        dark: Some(HALFLING_DARK),
        light: Some(HALFLING_LIGHT),
    },
    Scheme {
        id: "gnome",
        name: "GNOME",
        dark: Some(Palette {
            foreground: "#ffffff",
            background: "#171421",
            cursor: Some("#ffffff"),
            colors: GNOME_COLORS,
        }),
        light: Some(Palette {
            foreground: "#171421",
            background: "#ffffff",
            cursor: Some("#171421"),
            colors: GNOME_COLORS,
        }),
    },
    Scheme {
        id: "solarized",
        name: "Solarized",
        dark: Some(Palette {
            foreground: "#839496",
            background: "#002b36",
            cursor: Some("#93a1a1"),
            colors: SOLARIZED_COLORS,
        }),
        light: Some(Palette {
            foreground: "#657b83",
            background: "#fdf6e3",
            cursor: Some("#586e75"),
            colors: SOLARIZED_COLORS,
        }),
    },
    Scheme {
        id: "gruvbox",
        name: "Gruvbox",
        dark: Some(Palette {
            foreground: "#ebdbb2",
            background: "#282828",
            cursor: Some("#ebdbb2"),
            colors: [
                "#282828", "#cc241d", "#98971a", "#d79921", "#458588", "#b16286", "#689d6a",
                "#a89984", "#928374", "#fb4934", "#b8bb26", "#fabd2f", "#83a598", "#d3869b",
                "#8ec07c", "#ebdbb2",
            ],
        }),
        light: Some(Palette {
            foreground: "#3c3836",
            background: "#fbf1c7",
            cursor: Some("#3c3836"),
            colors: [
                "#fbf1c7", "#cc241d", "#98971a", "#d79921", "#458588", "#b16286", "#689d6a",
                "#7c6f64", "#928374", "#9d0006", "#79740e", "#b57614", "#076678", "#8f3f71",
                "#427b58", "#3c3836",
            ],
        }),
    },
    Scheme {
        id: "tokyo-night",
        name: "Tokyo Night",
        dark: Some(Palette {
            foreground: "#c0caf5",
            background: "#1a1b26",
            cursor: Some("#c0caf5"),
            colors: [
                "#15161e", "#f7768e", "#9ece6a", "#e0af68", "#7aa2f7", "#bb9af7", "#7dcfff",
                "#a9b1d6", "#414868", "#f7768e", "#9ece6a", "#e0af68", "#7aa2f7", "#bb9af7",
                "#7dcfff", "#c0caf5",
            ],
        }),
        light: None,
    },
    Scheme {
        id: "catppuccin",
        name: "Catppuccin",
        // Mocha, and Latte.
        dark: Some(Palette {
            foreground: "#cdd6f4",
            background: "#1e1e2e",
            cursor: Some("#f5e0dc"),
            colors: [
                "#45475a", "#f38ba8", "#a6e3a1", "#f9e2af", "#89b4fa", "#f5c2e7", "#94e2d5",
                "#bac2de", "#585b70", "#f38ba8", "#a6e3a1", "#f9e2af", "#89b4fa", "#f5c2e7",
                "#94e2d5", "#a6adc8",
            ],
        }),
        light: Some(Palette {
            foreground: "#4c4f69",
            background: "#eff1f5",
            cursor: Some("#dc8a78"),
            colors: [
                "#bcc0cc", "#d20f39", "#40a02b", "#df8e1d", "#1e66f5", "#ea76cb", "#179299",
                "#5c5f77", "#acb0be", "#d20f39", "#40a02b", "#df8e1d", "#1e66f5", "#ea76cb",
                "#179299", "#6c6f85",
            ],
        }),
    },
    Scheme {
        id: "dracula",
        name: "Dracula",
        dark: Some(Palette {
            foreground: "#f8f8f2",
            background: "#282a36",
            cursor: Some("#f8f8f2"),
            colors: [
                "#21222c", "#ff5555", "#50fa7b", "#f1fa8c", "#bd93f9", "#ff79c6", "#8be9fd",
                "#f8f8f2", "#6272a4", "#ff6e6e", "#69ff94", "#ffffa5", "#d6acff", "#ff92df",
                "#a4ffff", "#ffffff",
            ],
        }),
        light: None,
    },
    Scheme {
        id: "nord",
        name: "Nord",
        dark: Some(Palette {
            foreground: "#d8dee9",
            background: "#2e3440",
            cursor: Some("#d8dee9"),
            colors: [
                "#3b4252", "#bf616a", "#a3be8c", "#ebcb8b", "#81a1c1", "#b48ead", "#88c0d0",
                "#e5e9f0", "#4c566a", "#bf616a", "#a3be8c", "#ebcb8b", "#81a1c1", "#b48ead",
                "#8fbcbb", "#eceff4",
            ],
        }),
        light: None,
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    fn is_color(text: &str) -> bool {
        text.len() == 7 && text.starts_with('#') && text[1..].chars().all(|c| c.is_ascii_hexdigit())
    }

    #[test]
    fn every_color_is_a_color() {
        for scheme in SCHEMES {
            for palette in [&scheme.dark, &scheme.light].into_iter().flatten() {
                let all = palette
                    .colors
                    .iter()
                    .chain([&palette.foreground, &palette.background])
                    .chain(palette.cursor.as_ref());
                for color in all {
                    assert!(is_color(color), "{}: {color}", scheme.id);
                }
            }
        }
    }

    #[test]
    fn ids_are_unique_and_ours_is_first() {
        assert_eq!(SCHEMES[0].id, DEFAULT);
        for (at, scheme) in SCHEMES.iter().enumerate() {
            assert!(SCHEMES[..at].iter().all(|other| other.id != scheme.id));
            assert!(scheme.dark.is_some() || scheme.light.is_some());
        }
    }

    #[test]
    fn a_single_variant_is_used_in_both_styles() {
        let nord = scheme("nord");
        assert!(!nord.follows_style());
        assert_eq!(nord.palette(true), nord.palette(false));
        let solarized = scheme("solarized");
        assert!(solarized.follows_style());
        assert_eq!(solarized.palette(true).background, "#002b36");
        assert_eq!(solarized.palette(false).background, "#fdf6e3");
        assert_eq!(scheme("nonsense").id, DEFAULT);
    }
}
