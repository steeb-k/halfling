//! The shell prompt's colors: starship's `gruvbox-rainbow` preset with its
//! palette replaced by ours, written as halfling's own file. Plain text in and
//! out; nothing here draws.
//!
//! This file holds the only definition of the prompt's colors, [`DARK`] and
//! [`LIGHT`]. The preset's text, [`TEMPLATE`], is upstream's as it is, and is
//! changed only here, in [`render`]: its palette section is replaced, and the
//! text in each segment is named after the segment it is on, so that the
//! accent's segment can have text of its own.

use std::fs;
use std::io;
use std::path::Path;

use crate::Accent;

/// What `starship preset gruvbox-rainbow` prints (starship 1.28.1).
const TEMPLATE: &str = include_str!("prompt/gruvbox-rainbow.toml");

/// The file's name, in halfling's state directory.
pub const FILE_NAME: &str = "starship.toml";

/// One of the six segments of the prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Segment {
    /// The user's accent, with black or white text, whichever can be read.
    Accent,
    Color {
        background: &'static str,
        text: &'static str,
    },
}

/// The colors of the prompt in one style.
#[derive(Debug, PartialEq, Eq)]
pub struct Palette {
    /// The system's logo and the user's name.
    pub os: Segment,
    pub directory: Segment,
    /// The branch and what changed.
    pub git: Segment,
    /// The languages' versions.
    pub languages: Segment,
    /// Docker and conda.
    pub containers: Segment,
    pub time: Segment,
    /// The prompt character after a command that worked.
    pub success: &'static str,
    /// And after one that failed.
    pub error: &'static str,
}

const fn on(background: &'static str, text: &'static str) -> Segment {
    Segment::Color { background, text }
}

pub const DARK: Palette = Palette {
    os: Segment::Accent,
    directory: on("#504e58", "#ffffff"),
    git: on("#434149", "#ffffff"),
    languages: on("#37353d", "#ffffff"),
    containers: on("#2d2b32", "#ffffff"),
    time: on("#252329", "#ffffff"),
    success: "#75deae",
    error: "#f66151",
};

/// Light grays, from the directory's to the time's, with dark text.
pub const LIGHT: Palette = Palette {
    os: Segment::Accent,
    directory: on("#9a9996", "#1e1e1e"),
    git: on("#acaba8", "#1e1e1e"),
    languages: on("#bebdba", "#1e1e1e"),
    containers: on("#cfcecb", "#1e1e1e"),
    time: on("#deddda", "#1e1e1e"),
    success: "#177348",
    error: "#c51d29",
};

pub fn palette(dark: bool) -> &'static Palette {
    if dark { &DARK } else { &LIGHT }
}

/// The preset's name for each segment's background. Its prompt character
/// uses `color_green` and `color_red`, and its vim modes `color_purple` and
/// `color_yellow`, which are drawn in the error and success colors here.
const NAMES: [&str; 6] = [
    "color_orange",
    "color_yellow",
    "color_aqua",
    "color_blue",
    "color_bg3",
    "color_bg1",
];

/// The text on a segment, as the palette section names it.
fn text_name(background: &str) -> String {
    format!("color_fg_{}", background.trim_start_matches("color_"))
}

/// The preset with this palette and this accent.
pub fn render(palette: &Palette, accent: Accent) -> String {
    let segments = [
        palette.os,
        palette.directory,
        palette.git,
        palette.languages,
        palette.containers,
        palette.time,
    ];
    let hue = |segment: Segment| match segment {
        Segment::Accent => accent.hex(),
        Segment::Color { background, .. } => background.to_owned(),
    };
    let mut section = String::from("palette = 'halfling'\n\n[palettes.halfling]\n");
    let mut entry = |name: &str, color: &str, about: &str| {
        section.push_str(&format!("{name} = '{color}'  # {about}\n"));
    };
    let about = [
        "the system and the user",
        "the directory",
        "git",
        "languages",
        "docker and conda",
        "the time",
    ];
    for ((name, segment), about) in NAMES.iter().zip(segments).zip(about) {
        entry(name, &hue(segment), about);
        let text = match segment {
            Segment::Accent => accent.foreground(),
            Segment::Color { text, .. } => text,
        };
        entry(&text_name(name), text, &format!("text on {about}"));
    }
    entry("color_green", palette.success, "the prompt character");
    entry("color_red", palette.error, "after a failed command");
    entry("color_purple", palette.error, "in vim's replace mode");
    section.push('\n');

    let start = TEMPLATE
        .find("palette = 'gruvbox_dark'")
        .expect("the preset names its palette");
    let end = TEMPLATE.find("[os]").expect("the preset has an [os] table");
    let mut out = String::with_capacity(TEMPLATE.len() + section.len());
    out.push_str(
        "# Written by halfling from starship's gruvbox-rainbow preset, in the colors of\n",
    );
    out.push_str("# its style and accent; changes here are overwritten. To use your own prompt,\n");
    out.push_str("# make ~/.config/starship.toml.\n");
    out.push_str(&TEMPLATE[..start]);
    out.push_str(&section);
    out.push_str(&TEMPLATE[end..]);
    // The preset has no symbol for NixOS, where starship's own is an emoji:
    // in color, and wider than the terminal counts it.
    let out = out.replacen("[os.symbols]\n", "[os.symbols]\nNixOS = \"\u{f313} \"\n", 1);
    // The preset's round ends come from the symbols font at its own height,
    // shorter than the row in the dropdown terminal. The pointed ones are drawn
    // by the terminal itself, as the separators are, and fill the row.
    let out = out
        .replacen("[\u{e0b6}](color_orange)", "[\u{e0b2}](color_orange)", 1)
        .replacen("[\u{e0b4} ](fg:color_bg1)", "[\u{e0b0} ](fg:color_bg1)", 1);
    name_the_text(&out)
}

/// Each line that draws text on a segment names the text after the segment.
fn name_the_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        let background = NAMES
            .iter()
            .find(|name| line.contains(&format!("bg:{name}")));
        let replaced = match background {
            Some(name) => {
                let text_color = format!("fg:{}", text_name(name));
                // The docker and conda text is a color of gruvbox's.
                line.replace("fg:color_fg0", &text_color)
                    .replace("fg:#83a598", &text_color)
            }
            // The preset draws vim's visual mode in the directory's color,
            // which is a background here and too dim to be seen on the
            // terminal's.
            None => line.replace("bold fg:color_yellow", "bold fg:color_green"),
        };
        out.push_str(&replaced);
        out.push('\n');
    }
    out
}

/// The file for this style and accent.
pub fn file(dark: bool, accent: Accent) -> String {
    render(palette(dark), accent)
}

/// Writes [`FILE_NAME`] in `dir`, if it is not what it should be. Whether it
/// was written. Starship reads the file at every prompt.
pub fn sync(dir: &Path, dark: bool, accent: Accent) -> io::Result<bool> {
    let wanted = file(dark, accent);
    let path = dir.join(FILE_NAME);
    if fs::read_to_string(&path).is_ok_and(|known| known == wanted) {
        return Ok(false);
    }
    fs::create_dir_all(dir)?;
    let temporary = dir.join(format!(".{FILE_NAME}.{}", std::process::id()));
    let written = fs::write(&temporary, wanted).and_then(|()| fs::rename(&temporary, &path));
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written.map(|()| true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accent::contrast;

    fn parse(text: &str) -> toml::Table {
        text.parse().expect("the prompt file is TOML")
    }

    fn rgb(hex: &str) -> [u8; 3] {
        let n = u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap();
        let [_, r, g, b] = n.to_be_bytes();
        [r, g, b]
    }

    fn accents() -> Vec<Accent> {
        let mut all: Vec<Accent> = crate::accent::NAMED
            .iter()
            .map(|(name, _)| Accent::parse(name).unwrap())
            .collect();
        all.extend([[255; 3], [0; 3], [255, 255, 0]].map(Accent::Custom));
        all
    }

    /// Every table of the preset is still there, and nothing else changed.
    #[test]
    fn the_preset_is_kept() {
        let template = parse(TEMPLATE);
        for dark in [true, false] {
            for accent in accents() {
                let made = parse(&file(dark, accent));
                for (key, value) in &template {
                    if key == "palettes" || key == "palette" {
                        continue;
                    }
                    assert!(made.contains_key(key), "{key}");
                    // Only the colors' names differ.
                    if key != "format" && !value.is_table() {
                        assert_eq!(made[key], *value, "{key}");
                    }
                }
                assert_eq!(made["palette"].as_str(), Some("halfling"));
            }
        }
    }

    #[test]
    fn the_format_and_symbols_are_upstreams() {
        let made = file(true, Accent::default());
        // The lines that carry no text color: the format and the symbols.
        let unchanged =
            |line: &&str| (line.contains('\\') || line.contains("symbol")) && !line.contains("fg:");
        // But for the two ends, which are pointed here.
        let round = |line: &&str| line.contains('\u{e0b6}') || line.contains('\u{e0b4}');
        for line in TEMPLATE
            .lines()
            .filter(unchanged)
            .filter(|line| !round(line))
        {
            assert!(made.contains(line), "{line}");
        }
        assert!(made.contains("[\u{e0b2}](color_orange)"));
        assert!(!made.contains('\u{e0b6}') && !made.contains('\u{e0b4}'));
    }

    /// Every color a line names is in the palette, and none is left of
    /// gruvbox's.
    #[test]
    fn every_color_is_ours() {
        for dark in [true, false] {
            let text = file(dark, Accent::default());
            let table = parse(&text);
            let palette = table["palettes"]["halfling"].as_table().unwrap();
            let defined: Vec<&str> = palette.keys().map(String::as_str).collect();
            for word in text.split(|c: char| !c.is_ascii_alphanumeric() && c != '_') {
                if word.starts_with("color_") {
                    assert!(defined.contains(&word), "{word}");
                }
            }
            assert!(!text.contains("color_fg0") && !text.contains("#83a598"));
            assert!(!text.contains("gruvbox_dark"));
            for value in palette.values() {
                let value = value.as_str().unwrap();
                assert!(value.len() == 7 && value.starts_with('#'), "{value}");
            }
        }
    }

    #[test]
    fn the_accent_is_the_first_segment() {
        let blue = Accent::parse("blue").unwrap();
        let table = parse(&file(true, blue));
        let palette = &table["palettes"]["halfling"];
        assert_eq!(palette["color_orange"].as_str(), Some("#3584e4"));
        assert_eq!(palette["color_fg_orange"].as_str(), Some("#ffffff"));
        // A light accent has black text.
        let table = parse(&file(true, Accent::default()));
        let palette = &table["palettes"]["halfling"];
        assert_eq!(palette["color_orange"].as_str(), Some("#f5a524"));
        assert_eq!(palette["color_fg_orange"].as_str(), Some("#000000"));
        assert_eq!(
            table["os"]["style"].as_str(),
            Some("bg:color_orange fg:color_fg_orange")
        );
        // The other segments do not follow it.
        assert_eq!(palette["color_yellow"].as_str(), Some("#504e58"));
        assert_eq!(
            table["directory"]["style"].as_str(),
            Some("fg:color_fg_yellow bg:color_yellow")
        );
    }

    #[test]
    fn text_can_be_read_on_every_segment() {
        for dark in [true, false] {
            for accent in accents() {
                let table = parse(&file(dark, accent));
                let palette = table["palettes"]["halfling"].as_table().unwrap();
                for name in NAMES {
                    let color = |name: &str| rgb(palette[name].as_str().unwrap());
                    let ratio = contrast(color(name), color(&text_name(name)));
                    // The bar of white text on GNOME's blue; the light style
                    // is darker than that.
                    let wanted = if dark || name == NAMES[0] { 3.0 } else { 4.5 };
                    assert!(ratio >= wanted, "{dark} {name} {ratio}");
                }
                let terminal = if dark { "#1d1d20" } else { "#ffffff" };
                for name in ["color_green", "color_red"] {
                    let ratio = contrast(rgb(palette[name].as_str().unwrap()), rgb(terminal));
                    assert!(ratio >= 4.5, "{dark} {name} {ratio}");
                }
            }
        }
    }

    #[test]
    fn nixos_has_a_symbol_of_the_symbols_font() {
        let table = parse(&file(true, Accent::default()));
        assert_eq!(table["os"]["symbols"]["NixOS"].as_str(), Some("\u{f313} "));
        assert!(!TEMPLATE.contains("NixOS"));
    }

    #[test]
    fn the_dark_style_and_the_light_one_differ() {
        assert_ne!(
            file(true, Accent::default()),
            file(false, Accent::default())
        );
    }

    #[test]
    fn it_is_written_once_and_again_when_it_changes() {
        let dir = std::env::temp_dir().join(format!("halfling-prompt-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let blue = Accent::parse("blue").unwrap();
        assert!(sync(&dir, true, blue).unwrap());
        assert!(!sync(&dir, true, blue).unwrap());
        assert_eq!(
            fs::read_to_string(dir.join(FILE_NAME)).unwrap(),
            file(true, blue)
        );
        assert!(sync(&dir, false, blue).unwrap());
        assert!(sync(&dir, false, Accent::default()).unwrap());
        // No temporary file is left.
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    /// `data/starship.toml` is what a terminal gets before the shell has
    /// written the person's own file.
    #[test]
    fn the_shipped_default_is_what_the_code_renders() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/starship.toml");
        let wanted = file(true, Accent::default());
        if std::env::var_os("HALFLING_REGENERATE").is_some() {
            fs::write(&path, &wanted).unwrap();
        }
        assert!(
            fs::read_to_string(&path).is_ok_and(|shipped| shipped == wanted),
            "data/starship.toml is not what prompt::file(dark, default accent) renders; \
             regenerate it with: HALFLING_REGENERATE=1 cargo test -p halfling-config the_shipped_default"
        );
    }
}
