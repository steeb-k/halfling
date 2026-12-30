//! `[terminal]`: the dropdown terminal.

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Terminal {
    pub enabled: bool,
    /// The program and its arguments, run as written, with no shell in
    /// between. Empty runs the user's login shell.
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
    /// `focused`, or a connector such as `eDP-1`.
    #[serde(deserialize_with = "output")]
    pub output: String,
}

impl Default for Terminal {
    fn default() -> Self {
        Self {
            enabled: true,
            command: Vec::new(),
            height: 50,
            width: 100,
            over_bar: false,
            hide_on_focus_loss: false,
            animation: TerminalAnimation::Slide,
            stiffness: 800,
            font: "IBM Plex Mono".into(),
            font_size: 11,
            opacity: 100,
            padding: 8,
            cursor_shape: CursorShape::Block,
            cursor_blink: true,
            bold_is_bright: false,
            scrollback: 10_000,
            scrollback_unlimited: false,
            confirm_multiline_paste: true,
            bell_notification: false,
            output: "focused".into(),
        }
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

fn padding<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    within(deserializer, "padding", 0..=64)
}

fn scrollback<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    within(deserializer, "number of lines", 0..=1_000_000)
}

/// The name goes into a font description, where a comma would end it.
fn font<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let font = String::deserialize(deserializer)?;
    if font.trim().is_empty() || font.chars().any(|c| c.is_control() || c == ',') {
        return Err(D::Error::custom(format!("invalid font family {font:?}")));
    }
    Ok(font)
}

fn output<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let output = String::deserialize(deserializer)?;
    if output.is_empty() || output.chars().any(char::is_control) {
        return Err(D::Error::custom("say `focused` or a connector's name"));
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Config, load_layers};

    fn layer(text: &str) -> crate::Loaded {
        load_layers([("t.toml".into(), Ok(text.to_owned()))])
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
             scrollback = 0\nscrollback_unlimited = true\noutput = \"eDP-1\"\n",
        );
        assert!(loaded.errors.is_empty(), "{:?}", loaded.errors);
        let terminal = &loaded.config.terminal;
        assert_eq!(terminal.command, ["zsh", "-l", "a b"]);
        assert_eq!((terminal.height, terminal.width), (70, 60));
        assert_eq!(terminal.animation, TerminalAnimation::Fade);
        assert_eq!(terminal.cursor_shape, CursorShape::Ibeam);
        let again = layer(&loaded.config.to_toml());
        assert_eq!(&again.config.terminal, terminal);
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
            "font = \"a, serif\"",
            "font = \"\"",
            "scrollback = -1",
            "output = \"\"",
            "stiffness = 1",
        ] {
            let loaded = layer(&format!("[terminal]\n{bad}\n"));
            assert_eq!(loaded.errors.len(), 1, "{bad}");
            assert_eq!(loaded.config.terminal, Terminal::default());
        }
    }
}
