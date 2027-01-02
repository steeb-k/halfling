//! `[terminal]`: the dropdown terminal.

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};

use crate::niri::{Arg, Bind, Niri};
use crate::shortcuts::same_keys;
use crate::xkb;

/// The dropdown's layer surface, as niri's rules name it.
pub const NAMESPACE: &str = "halfling-terminal";
/// A very slight blur: two passes at offset 2.
pub const DEFAULT_BLUR_STRENGTH: u32 = 2;
/// The strength that is niri's own, at which halfling writes none.
pub const NIRI_BLUR_STRENGTH: u32 = 5;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Terminal {
    pub enabled: bool,
    /// Caps Lock opens and closes it, and no longer locks capitals.
    pub caps_lock: bool,
    /// The program and its arguments, run as written, with no shell in
    /// between. Empty runs fish, or the login shell where there is no fish.
    #[serde(deserialize_with = "argument_list")]
    pub command: Vec<String>,
    /// Percent of the display's height.
    #[serde(deserialize_with = "height")]
    pub height: u32,
    /// Percent of the width there is.
    #[serde(deserialize_with = "width")]
    pub width: u32,
    /// Covers the bar instead of starting below it.
    pub over_bar: bool,
    pub hide_on_focus_loss: bool,
    pub animation: TerminalAnimation,
    /// Of the slide's spring; higher is quicker.
    #[serde(deserialize_with = "stiffness")]
    pub stiffness: u32,
    #[serde(deserialize_with = "font")]
    pub font: String,
    /// In points.
    #[serde(deserialize_with = "font_size")]
    pub font_size: u32,
    /// Of the background, in percent.
    #[serde(deserialize_with = "opacity")]
    pub opacity: u32,
    /// Blurs what shows through a background that is not opaque.
    pub blur: bool,
    /// From 1 to 10. niri has one strength for all it blurs, so any but
    /// [`NIRI_BLUR_STRENGTH`] applies to other blurred surfaces too, as the
    /// slight default does.
    #[serde(deserialize_with = "blur_strength")]
    pub blur_strength: u32,
    /// Around the text, in pixels.
    #[serde(deserialize_with = "padding")]
    pub padding: u32,
    pub cursor_shape: CursorShape,
    pub cursor_blink: bool,
    pub bold_is_bright: bool,
    /// Lines kept in each tab.
    #[serde(deserialize_with = "scrollback")]
    pub scrollback: u32,
    /// Keeps every line, whatever `scrollback` says.
    pub scrollback_unlimited: bool,
    /// Asks before pasting several lines into a program that would run them
    /// one by one.
    pub confirm_multiline_paste: bool,
    /// Sends a notification for a bell that cannot be seen.
    pub bell_notification: bool,
    /// Also copies text to the clipboard once it is selected.
    pub copy_on_select: bool,
    /// The id of a color theme, from [`crate::palettes::SCHEMES`].
    #[serde(deserialize_with = "colors")]
    pub colors: String,
}

/// The line counts the terminal can be told to keep; any other is taken as the
/// nearest of them.
pub const SCROLLBACK_STEPS: [u32; 5] = [1000, 5000, 10_000, 50_000, 100_000];

/// How quickly the slide goes, as stiffness: slow, normal and fast.
pub const SPEEDS: [u32; 3] = [300, 800, 2000];

impl Default for Terminal {
    fn default() -> Self {
        Self {
            enabled: true,
            caps_lock: false,
            command: Vec::new(),
            height: 50,
            width: 100,
            over_bar: false,
            hide_on_focus_loss: false,
            animation: TerminalAnimation::Slide,
            stiffness: 800,
            font: "IBM Plex Mono".into(),
            font_size: 11,
            opacity: 75,
            blur: true,
            blur_strength: DEFAULT_BLUR_STRENGTH,
            padding: 8,
            cursor_shape: CursorShape::Block,
            cursor_blink: true,
            bold_is_bright: false,
            scrollback: 10_000,
            scrollback_unlimited: false,
            confirm_multiline_paste: true,
            bell_notification: false,
            copy_on_select: false,
            colors: crate::palettes::DEFAULT.into(),
        }
    }
}

impl Terminal {
    /// Of the background, in percent: opaque where high contrast is asked for.
    pub fn effective_opacity(&self, high_contrast: bool) -> u32 {
        if high_contrast { 100 } else { self.opacity }
    }

    /// Whether there is anything to blur behind, and it is asked for.
    pub fn wants_blur(&self, high_contrast: bool) -> bool {
        self.blur && self.effective_opacity(high_contrast) < 100
    }

    /// Whether Caps Lock is the terminal's key.
    pub fn takes_caps_lock(&self) -> bool {
        self.enabled && self.caps_lock
    }

    /// Gives the terminal Caps Lock. A bind of Caps Lock itself would lock
    /// capitals too, so the key is made a Menu key, and that is bound.
    pub(crate) fn apply(&self, niri: &mut Niri) {
        const KEY: &str = "Menu";
        if !self.takes_caps_lock() {
            return;
        }
        let options = &mut niri.input.keyboard.options;
        *options = xkb::with_choice(options, "caps", Some("caps:menu"));
        // A bind of the owner's for the key stands.
        if niri.binds.keys().any(|bound| same_keys(bound, KEY)) {
            return;
        }
        let words = ["halflingctl", "terminal", "toggle"];
        niri.binds.insert(
            KEY.to_owned(),
            Bind {
                action: "spawn".into(),
                args: words.iter().map(|w| Arg::Text((*w).into())).collect(),
                // Held down, it would open and close by turns.
                repeat: false,
                ..Bind::default()
            },
        );
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TerminalAnimation {
    Slide,
    Fade,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CursorShape {
    Block,
    Ibeam,
    Underline,
}

fn argument_list<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<String>, D::Error> {
    let command = Vec::<String>::deserialize(deserializer)?;
    if command.first().is_some_and(|program| program.is_empty()) {
        return Err(D::Error::custom("the program's name is empty"));
    }
    if command.iter().any(|argument| argument.contains('\0')) {
        return Err(D::Error::custom("an argument holds a NUL byte"));
    }
    Ok(command)
}

fn within<'de, D: Deserializer<'de>>(
    deserializer: D,
    what: &str,
    range: std::ops::RangeInclusive<u32>,
) -> Result<u32, D::Error> {
    let number = u32::deserialize(deserializer)?;
    if !range.contains(&number) {
        return Err(D::Error::custom(format!(
            "{what} {number} is out of range ({} to {})",
            range.start(),
            range.end()
        )));
    }
    Ok(number)
}

fn height<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    within(deserializer, "height", 20..=100)
}

fn width<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    within(deserializer, "width", 30..=100)
}

fn stiffness<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    within(deserializer, "stiffness", 100..=5000)
}

fn font_size<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    within(deserializer, "font size", 6..=48)
}

fn opacity<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    within(deserializer, "opacity", 30..=100)
}

fn blur_strength<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    within(deserializer, "blur strength", 1..=10)
}

fn padding<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    within(deserializer, "padding", 0..=64)
}

fn scrollback<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    let lines = within(deserializer, "number of lines", 0..=1_000_000)?;
    Ok(crate::schema::nearest(&SCROLLBACK_STEPS, lines))
}

/// The name goes into a font description, where a comma would end it.
fn font<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let font = String::deserialize(deserializer)?;
    if font.trim().is_empty() || font.chars().any(|c| c.is_control() || c == ',') {
        return Err(D::Error::custom(format!("invalid font family {font:?}")));
    }
    Ok(font)
}

fn colors<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let id = String::deserialize(deserializer)?;
    if crate::palettes::find(&id).is_none() {
        return Err(D::Error::custom(format!("no color theme {id:?}")));
    }
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Config, load_layers};

    fn layer(text: &str) -> crate::Loaded {
        load_layers([("t.toml".into(), Ok(text.to_owned()))])
    }

    #[test]
    fn caps_lock_is_the_terminals_only_when_asked() {
        let mut niri = Niri::default();
        Terminal::default().apply(&mut niri);
        let mut terminal = Terminal {
            caps_lock: true,
            enabled: false,
            ..Terminal::default()
        };
        terminal.apply(&mut niri);
        assert_eq!(niri, Niri::default());

        terminal.enabled = true;
        niri.input.keyboard.options = "caps:escape,compose:ralt".into();
        terminal.apply(&mut niri);
        assert_eq!(niri.input.keyboard.options, "compose:ralt,caps:menu");
        assert!(!niri.binds["Menu"].repeat && !niri.binds["Menu"].allow_when_locked);

        // The owner's own bind is kept.
        let mut niri = Niri::default();
        niri.binds.insert("menu".into(), Bind::default());
        terminal.apply(&mut niri);
        assert!(!niri.binds.contains_key("Menu"));
    }

    #[test]
    fn the_defaults_and_a_full_section_round_trip() {
        let written = Config::default().to_toml();
        let loaded = layer(&written);
        assert!(loaded.errors.is_empty(), "{:?}", loaded.errors);
        assert_eq!(loaded.config.terminal, Terminal::default());

        let loaded = layer(
            "[terminal]\ncommand = [\"zsh\", \"-l\", \"a b\"]\nheight = 70\nwidth = 60\n\
             over_bar = true\nanimation = \"fade\"\ncursor_shape = \"ibeam\"\n\
             scrollback = 7000\nscrollback_unlimited = true\ncolors = \"nord\"\noutput = \"eDP-1\"\n",
        );
        assert!(loaded.errors.is_empty(), "{:?}", loaded.errors);
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        let terminal = &loaded.config.terminal;
        assert_eq!(
            (terminal.scrollback, terminal.colors.as_str()),
            (5000, "nord")
        );
        assert_eq!(terminal.command, ["zsh", "-l", "a b"]);
        assert_eq!((terminal.height, terminal.width), (70, 60));
        assert_eq!(terminal.animation, TerminalAnimation::Fade);
        assert_eq!(terminal.cursor_shape, CursorShape::Ibeam);
        let again = layer(&loaded.config.to_toml());
        assert_eq!(&again.config.terminal, terminal);
    }

    #[test]
    fn copy_on_select_is_off_until_asked() {
        assert!(!Terminal::default().copy_on_select);
        let loaded = layer("[terminal]\ncopy_on_select = true\n");
        assert!(loaded.errors.is_empty(), "{:?}", loaded.errors);
        assert!(loaded.config.terminal.copy_on_select);
        let again = layer(&loaded.config.to_toml());
        assert!(again.config.terminal.copy_on_select);
        assert_eq!(layer("[terminal]\ncopy_on_select = 1\n").errors.len(), 1);
    }

    #[test]
    fn opacity_and_blur() {
        let default = Terminal::default();
        assert_eq!((default.opacity, default.blur), (75, true));
        assert_eq!(default.blur_strength, DEFAULT_BLUR_STRENGTH);
        assert!(default.wants_blur(false) && !default.wants_blur(true));

        let loaded = layer("[terminal]\nopacity = 30\nblur_strength = 10\n");
        let terminal = &loaded.config.terminal;
        assert!(terminal.wants_blur(false));
        assert_eq!(terminal.effective_opacity(false), 30);
        // High contrast is opaque, with nothing to blur.
        assert_eq!(terminal.effective_opacity(true), 100);
        assert!(!terminal.wants_blur(true));
        assert_eq!(&layer(&loaded.config.to_toml()).config.terminal, terminal);

        let loaded = layer("[terminal]\nopacity = 80\nblur = false\n");
        assert!(!loaded.config.terminal.wants_blur(false));
        assert_eq!(loaded.config.effective_niri().terminal_blur, None);
    }

    #[test]
    fn hostile_values_are_refused() {
        for bad in [
            "command = [\"\"]",
            "command = [\"sh\", \"a\\u0000\"]",
            "command = \"sh -c x\"",
            "height = 0",
            "height = 101",
            "width = 5",
            "opacity = 0",
            "opacity = 29",
            "opacity = 101",
            "blur = \"yes\"",
            "blur_strength = 0",
            "blur_strength = 11",
            "font = \"a, serif\"",
            "font = \"\"",
            "scrollback = -1",
            "colors = \"\"",
            "colors = \"neon\"",
            "stiffness = 1",
        ] {
            let loaded = layer(&format!("[terminal]\n{bad}\n"));
            assert_eq!(loaded.errors.len(), 1, "{bad}");
            assert_eq!(loaded.config.terminal, Terminal::default());
        }
    }
}
