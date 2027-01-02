//! Window rules, `[[niri.window_rules]]`: what halfling offers of niri's
//! `window-rule`, as data; the regular expressions for "is", "contains" and
//! "starts with"; and which open windows a rule matches.
//!
//! Values that only niri can judge (colors, expressions, ranges) are passed
//! through, and `niri validate` checks each rule before it is written.

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use toml::Value;

use crate::niri::DefaultWidth;

/// How a text is compared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextKind {
    Is,
    Contains,
    StartsWith,
    Regex,
}

impl TextKind {
    pub const ALL: [Self; 4] = [Self::Is, Self::Contains, Self::StartsWith, Self::Regex];

    /// The key in the config file.
    pub fn key(self) -> &'static str {
        match self {
            Self::Is => "is",
            Self::Contains => "contains",
            Self::StartsWith => "starts_with",
            Self::Regex => "regex",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Is => "is",
            Self::Contains => "contains",
            Self::StartsWith => "starts with",
            Self::Regex => "regular expression",
        }
    }
}

/// A condition on an app id or a title: `{ is = "foot" }`. A plain string is a
/// regular expression, as in niri's own files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextMatch {
    pub kind: TextKind,
    pub text: String,
}

impl TextMatch {
    pub fn new(kind: TextKind, text: impl Into<String>) -> Self {
        Self {
            kind,
            text: text.into(),
        }
    }

    /// The regular expression niri is given. niri searches for it anywhere in
    /// the text, so "is" and "starts with" are anchored.
    pub fn pattern(&self) -> String {
        let text = || regex::escape(&self.text);
        match self.kind {
            TextKind::Is => format!("^{}$", text()),
            TextKind::Contains => text(),
            TextKind::StartsWith => format!("^{}", text()),
            TextKind::Regex => self.text.clone(),
        }
    }

    /// The expression compiled as niri compiles it: the `regex` crate with its
    /// default settings.
    pub fn regex(&self) -> Result<regex::Regex, String> {
        regex::Regex::new(&self.pattern()).map_err(|error| {
            // The crate's message draws the expression; the last line says why.
            let text = error.to_string();
            let why = text.lines().last().unwrap_or_default();
            why.trim_start_matches("error: ").to_owned()
        })
    }
}

impl Serialize for TextMatch {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let table = toml::Table::from_iter([(
            self.kind.key().to_owned(),
            Value::String(self.text.clone()),
        )]);
        table.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for TextMatch {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        const HELP: &str = "use one of { is = \"…\" }, { contains = \"…\" }, \
                            { starts_with = \"…\" } or { regex = \"…\" }";
        let (kind, value) = match Value::deserialize(deserializer)? {
            Value::Table(table) if table.len() == 1 => {
                let (key, value) = table
                    .into_iter()
                    .next()
                    .ok_or_else(|| D::Error::custom(HELP))?;
                let kind = TextKind::ALL
                    .into_iter()
                    .find(|kind| kind.key() == key)
                    .ok_or_else(|| D::Error::custom(format!("unknown `{key}`: {HELP}")))?;
                (kind, value)
            }
            value @ Value::String(_) => (TextKind::Regex, value),
            _ => return Err(D::Error::custom(HELP)),
        };
        match value {
            Value::String(text) if !text.contains('\0') => Ok(Self { kind, text }),
            _ => Err(D::Error::custom("the text to match must be a string")),
        }
    }
}

/// The yes-or-no conditions, by config key, with what a person is asked.
pub const CONDITIONS: [(&str, &str); 7] = [
    ("is_floating", "Floating"),
    ("is_active", "Active"),
    ("is_focused", "Focused"),
    ("is_active_in_column", "Active in Its Column"),
    ("is_window_cast_target", "Being Screencast"),
    ("is_urgent", "Urgent"),
    ("at_startup", "During niri's First 60 Seconds"),
];

/// One `match` or `exclude`: every condition given has to hold.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Match {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_id: Option<TextMatch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<TextMatch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_floating: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_active: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_focused: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_active_in_column: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_window_cast_target: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_urgent: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at_startup: Option<bool>,
}

impl Match {
    pub fn condition(&self, key: &str) -> Option<bool> {
        match key {
            "is_floating" => self.is_floating,
            "is_active" => self.is_active,
            "is_focused" => self.is_focused,
            "is_active_in_column" => self.is_active_in_column,
            "is_window_cast_target" => self.is_window_cast_target,
            "is_urgent" => self.is_urgent,
            "at_startup" => self.at_startup,
            _ => None,
        }
    }

    pub fn set_condition(&mut self, key: &str, value: Option<bool>) {
        let field = match key {
            "is_floating" => &mut self.is_floating,
            "is_active" => &mut self.is_active,
            "is_focused" => &mut self.is_focused,
            "is_active_in_column" => &mut self.is_active_in_column,
            "is_window_cast_target" => &mut self.is_window_cast_target,
            "is_urgent" => &mut self.is_urgent,
            "at_startup" => &mut self.at_startup,
            _ => return,
        };
        *field = value;
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// In words: `app id is "foot", floating`.
    pub fn describe(&self) -> String {
        let mut parts = Vec::new();
        for (name, text) in [("app id", &self.app_id), ("title", &self.title)] {
            if let Some(text) = text {
                parts.push(format!(
                    "{name} {} \"{}\"",
                    text.kind.label(),
                    shorten(&text.text, 60)
                ));
            }
        }
        for (key, label) in CONDITIONS {
            if let Some(on) = self.condition(key) {
                let not = if on { "" } else { "not " };
                parts.push(format!("{not}{}", label.to_lowercase()));
            }
        }
        if parts.is_empty() {
            "any window".into()
        } else {
            parts.join(", ")
        }
    }
}

/// `text` on one line, cut after `most` characters.
pub fn shorten(text: &str, most: usize) -> String {
    let mut out = String::new();
    for (at, c) in text.chars().enumerate() {
        if at == most {
            out.push('…');
            break;
        }
        out.push(if c.is_control() || c == '\u{2028}' || c == '\u{2029}' {
            ' '
        } else {
            c
        });
    }
    out
}

/// One radius for every corner, or top left, top right, bottom right, bottom
/// left, as in CSS.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum CornerRadius {
    All(f64),
    Each([f64; 4]),
}

/// Reads what an old file says about a rule's corner radius, and forgets it.
fn retired_radius<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<CornerRadius>, D::Error> {
    Value::deserialize(deserializer)?;
    Ok(None)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BlockOutFrom {
    Screencast,
    ScreenCapture,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ColumnDisplay {
    Normal,
    Tabbed,
}

/// Which point of the working area a floating position counts from.
pub const RELATIVE_TO: [&str; 8] = [
    "top-left",
    "top-right",
    "bottom-left",
    "bottom-right",
    "top",
    "bottom",
    "left",
    "right",
];

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FloatingPosition {
    pub x: f64,
    pub y: f64,
    /// One of [`RELATIVE_TO`]; empty is the top left.
    #[serde(skip_serializing_if = "String::is_empty", deserialize_with = "text")]
    pub relative_to: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Gradient {
    #[serde(deserialize_with = "text")]
    pub from: String,
    #[serde(deserialize_with = "text")]
    pub to: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub angle: Option<i16>,
    /// `window` or `workspace-view`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relative_to: Option<String>,
    /// The color space, such as `oklab`.
    #[serde(rename = "in", skip_serializing_if = "Option::is_none")]
    pub in_: Option<String>,
}

macro_rules! colored {
    ($(#[$doc:meta])* $name:ident { $($extra:tt)* }) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
        #[serde(default)]
        pub struct $name {
            $($extra)*
            #[serde(skip_serializing_if = "Option::is_none")]
            pub active_color: Option<String>,
            #[serde(skip_serializing_if = "Option::is_none")]
            pub inactive_color: Option<String>,
            #[serde(skip_serializing_if = "Option::is_none")]
            pub urgent_color: Option<String>,
            #[serde(skip_serializing_if = "Option::is_none")]
            pub active_gradient: Option<Gradient>,
            #[serde(skip_serializing_if = "Option::is_none")]
            pub inactive_gradient: Option<Gradient>,
            #[serde(skip_serializing_if = "Option::is_none")]
            pub urgent_gradient: Option<Gradient>,
        }
    };
}

colored!(
    /// `focus-ring` or `border`.
    LineRule {
        /// `on` or `off`.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub enabled: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub width: Option<f64>,
    }
);

colored!(TabIndicatorRule {});

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShadowOffset {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShadowRule {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offset: Option<ShadowOffset>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub softness: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spread: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub draw_behind_window: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inactive_color: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BackgroundEffect {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub xray: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blur: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub noise: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saturation: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Popups {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opacity: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub corner_radius: Option<CornerRadius>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background_effect: Option<BackgroundEffect>,
}

/// One rule. A property that is `None` is not written at all.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowRule {
    #[serde(deserialize_with = "text", skip_serializing_if = "String::is_empty")]
    pub name: String,
    pub enabled: bool,
    /// A window has to satisfy one of these; with none, every window does.
    #[serde(rename = "match", skip_serializing_if = "Vec::is_empty")]
    pub matches: Vec<Match>,
    /// And none of these.
    #[serde(rename = "exclude", skip_serializing_if = "Vec::is_empty")]
    pub excludes: Vec<Match>,

    // When a window opens.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub open_floating: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub open_maximized: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub open_maximized_to_edges: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub open_fullscreen: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub open_focused: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub open_on_output: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub open_on_workspace: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_column_width: Option<DefaultWidth>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_window_height: Option<DefaultWidth>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_floating_position: Option<FloatingPosition>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_column_display: Option<ColumnDisplay>,

    // Sizes, in logical pixels.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_width: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_width: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_height: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_height: Option<u16>,

    // Looks.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opacity: Option<f64>,
    /// Retired: every window has the one corner radius from `niri.window`. An
    /// old file may still say it; it is read, dropped, and not written back.
    #[serde(skip_serializing, deserialize_with = "retired_radius")]
    pub corner_radius: Option<CornerRadius>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clip_to_geometry: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub draw_border_with_background: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tiled_state: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub focus_ring: Option<LineRule>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub border: Option<LineRule>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shadow: Option<ShadowRule>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tab_indicator: Option<TabIndicatorRule>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background_effect: Option<BackgroundEffect>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub popups: Option<Popups>,

    // Behavior.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub block_out_from: Option<BlockOutFrom>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variable_refresh_rate: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scroll_factor: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub baba_is_float: Option<bool>,
}

impl Default for WindowRule {
    fn default() -> Self {
        Self {
            name: String::new(),
            enabled: true,
            matches: Vec::new(),
            excludes: Vec::new(),
            open_floating: None,
            open_maximized: None,
            open_maximized_to_edges: None,
            open_fullscreen: None,
            open_focused: None,
            open_on_output: None,
            open_on_workspace: None,
            default_column_width: None,
            default_window_height: None,
            default_floating_position: None,
            default_column_display: None,
            min_width: None,
            max_width: None,
            min_height: None,
            max_height: None,
            opacity: None,
            corner_radius: None,
            clip_to_geometry: None,
            draw_border_with_background: None,
            tiled_state: None,
            focus_ring: None,
            border: None,
            shadow: None,
            tab_indicator: None,
            background_effect: None,
            popups: None,
            block_out_from: None,
            variable_refresh_rate: None,
            scroll_factor: None,
            baba_is_float: None,
        }
    }
}

/// When niri acts on a property.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Timing {
    /// On open windows as soon as the config is reloaded.
    Live,
    /// Once, when a window opens.
    Opening,
    /// When a window goes into a column of its own, or becomes floating.
    Later,
}

impl Timing {
    /// What the property with this config key (`focus_ring.width`) does.
    pub fn of(key: &str) -> Self {
        let first = key.split('.').next().unwrap_or(key);
        match first {
            "default_floating_position" | "default_column_display" => Self::Later,
            "default_column_width" | "default_window_height" => Self::Opening,
            _ if first.starts_with("open_") => Self::Opening,
            _ => Self::Live,
        }
    }

    /// Said beside the control; nothing for what is seen at once.
    pub fn note(self) -> &'static str {
        match self {
            Self::Live => "",
            Self::Opening => "Applies to new windows",
            Self::Later => "Applies when a window next opens or moves",
        }
    }
}

impl WindowRule {
    /// Its name, or what it matches.
    pub fn title(&self) -> String {
        if self.name.trim().is_empty() {
            self.describe_matches()
        } else {
            shorten(&self.name, 80)
        }
    }

    /// `app id is "foot" or title contains "x", except floating`.
    pub fn describe_matches(&self) -> String {
        let join = |list: &[Match]| {
            list.iter()
                .map(Match::describe)
                .collect::<Vec<_>>()
                .join(" or ")
        };
        let mut text = if self.matches.is_empty() {
            "any window".into()
        } else {
            join(&self.matches)
        };
        if !self.excludes.is_empty() {
            text = format!("{text}, except {}", join(&self.excludes));
        }
        text
    }

    /// The config keys of the properties that are set, dotted.
    pub fn properties(&self) -> Vec<(String, Value)> {
        fn walk(prefix: &str, table: &toml::Table, out: &mut Vec<(String, Value)>) {
            for (key, value) in table {
                let key = if prefix.is_empty() {
                    key.clone()
                } else {
                    format!("{prefix}.{key}")
                };
                match value {
                    Value::Table(inner) => walk(&key, inner, out),
                    value => out.push((key, value.clone())),
                }
            }
        }
        let mut table = self.to_table();
        for key in ["name", "enabled", "match", "exclude"] {
            table.remove(key);
        }
        let mut out = Vec::new();
        walk("", &table, &mut out);
        out
    }

    pub fn to_table(&self) -> toml::Table {
        toml::Table::try_from(self).expect("a rule can be written as TOML")
    }

    /// A rule from a table, refusing keys halfling does not know.
    pub fn from_table(table: toml::Table) -> Result<Self, String> {
        let mut unknown = None;
        let mut record = |path: serde_ignored::Path<'_>| {
            unknown.get_or_insert(path.to_string());
        };
        let ignoring = serde_ignored::Deserializer::new(Value::Table(table), &mut record);
        let rule: Self = serde_path_to_error::deserialize(ignoring).map_err(
            |error: serde_path_to_error::Error<toml::de::Error>| {
                format!("{}: {}", error.path(), error.inner().message())
            },
        )?;
        match unknown {
            Some(key) => Err(format!("unknown key `{key}`")),
            None => Ok(rule),
        }
    }

    /// The value at a dotted key, such as `shadow.offset.x`.
    pub fn get(&self, key: &str) -> Option<Value> {
        let table = self.to_table();
        let mut parts = key.split('.');
        let mut value = table.get(parts.next()?)?;
        for part in parts {
            value = value.as_table()?.get(part)?;
        }
        Some(value.clone())
    }

    /// This rule with the key set, or with `None` unset. Tables left empty
    /// go too.
    pub fn with(&self, key: &str, value: Option<Value>) -> Result<Self, String> {
        fn set(table: &mut toml::Table, path: &[&str], value: Option<Value>) -> Result<(), String> {
            let Some((first, rest)) = path.split_first() else {
                return Err("the key is empty".into());
            };
            if rest.is_empty() {
                match value {
                    Some(value) => {
                        table.insert((*first).to_owned(), value);
                    }
                    None => {
                        table.remove(*first);
                    }
                }
                return Ok(());
            }
            if value.is_none() && !table.contains_key(*first) {
                return Ok(());
            }
            let child = table
                .entry((*first).to_owned())
                .or_insert_with(|| Value::Table(toml::Table::new()));
            let Value::Table(child) = child else {
                return Err(format!("`{first}` has no keys of its own"));
            };
            set(child, rest, value)?;
            if child.is_empty() {
                table.remove(*first);
            }
            Ok(())
        }
        let mut table = self.to_table();
        set(&mut table, &key.split('.').collect::<Vec<_>>(), value)?;
        Self::from_table(table)
    }

    /// Whether any condition has an expression niri would not accept, and why.
    pub fn expression_error(&self) -> Option<String> {
        self.matches
            .iter()
            .chain(&self.excludes)
            .flat_map(|m| [("app id", &m.app_id), ("title", &m.title)])
            .find_map(|(name, text)| {
                let text = text.as_ref()?;
                let error = text.regex().err()?;
                Some(format!(
                    "The expression for the {name} is not valid: {error}"
                ))
            })
    }
}

/// A window as rules see it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Candidate {
    pub app_id: Option<String>,
    pub title: Option<String>,
    pub is_floating: bool,
    pub is_focused: bool,
    /// The front window of a workspace on the focused output.
    pub is_active: bool,
    pub is_urgent: bool,
}

/// Which of the windows a rule matches, and why niri may disagree.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Matched {
    /// Indexes into the list of windows.
    pub windows: Vec<usize>,
    pub notes: Vec<String>,
}

/// Compiled, so that a list of windows costs one compilation.
struct Compiled<'a> {
    of: &'a Match,
    app_id: Option<regex::Regex>,
    title: Option<regex::Regex>,
}

impl Compiled<'_> {
    /// As niri's `window_matches`. What cannot be known here is taken to be as
    /// it nearly always is: niri's start is over and nothing is being
    /// screencast. `is_active_in_column` is taken to hold.
    fn holds(&self, window: &Candidate) -> bool {
        let text = |regex: &Option<regex::Regex>, value: &Option<String>| {
            regex
                .as_ref()
                .is_none_or(|regex| value.as_ref().is_some_and(|value| regex.is_match(value)))
        };
        let flag = |wanted: Option<bool>, is: bool| wanted.is_none_or(|wanted| wanted == is);
        text(&self.app_id, &window.app_id)
            && text(&self.title, &window.title)
            && flag(self.of.is_floating, window.is_floating)
            && flag(self.of.is_focused, window.is_focused)
            && flag(self.of.is_active, window.is_active)
            && flag(self.of.is_urgent, window.is_urgent)
            && flag(self.of.at_startup, false)
            && flag(self.of.is_window_cast_target, false)
    }
}

fn compile(list: &[Match]) -> Result<Vec<Compiled<'_>>, String> {
    let regex = |text: &Option<TextMatch>| text.as_ref().map(TextMatch::regex).transpose();
    list.iter()
        .map(|of| {
            Ok(Compiled {
                of,
                app_id: regex(&of.app_id)?,
                title: regex(&of.title)?,
            })
        })
        .collect()
}

impl WindowRule {
    /// The windows this rule matches now, by niri's rules: one of the matches
    /// (or none given) and none of the excludes. Fails on an expression niri
    /// would refuse.
    pub fn matching(&self, windows: &[Candidate]) -> Result<Matched, String> {
        let matches = compile(&self.matches)?;
        let excludes = compile(&self.excludes)?;
        let found = windows
            .iter()
            .enumerate()
            .filter(|(_, window)| {
                (matches.is_empty() || matches.iter().any(|m| m.holds(window)))
                    && !excludes.iter().any(|m| m.holds(window))
            })
            .map(|(index, _)| index)
            .collect();
        let used = |test: fn(&Match) -> bool| self.matches.iter().chain(&self.excludes).any(test);
        let mut notes = Vec::new();
        if used(|m| m.is_active_in_column.is_some()) {
            notes.push(
                "niri does not report which window is active in its column, so that is not counted"
                    .into(),
            );
        }
        if used(|m| m.is_window_cast_target.is_some()) {
            notes.push("counted as with no window being screencast".into());
        }
        if used(|m| m.at_startup.is_some()) {
            notes.push("counted as after niri's first 60 seconds".into());
        }
        if used(|m| m.is_active.is_some()) {
            notes.push("which windows are active is worked out, and may differ".into());
        }
        if used(|m| m.is_focused.is_some()) {
            notes.push("this window has the focus while you look".into());
        }
        Ok(Matched {
            windows: found,
            notes,
        })
    }
}

/// `base`, or `base 2` and so on: a name no rule in `rules` has.
pub fn unique_name(rules: &[WindowRule], base: &str) -> String {
    let base = match base.trim() {
        "" => "Rule",
        base => base,
    };
    let taken = |name: &str| rules.iter().any(|rule| rule.name == name);
    if !taken(base) {
        return base.to_owned();
    }
    (2..)
        .map(|n| format!("{base} {n}"))
        .find(|name| !taken(name))
        .unwrap_or_else(|| base.to_owned())
}

fn text<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let value = String::deserialize(deserializer)?;
    if value.contains('\0') {
        return Err(D::Error::custom("text must not contain a NUL character"));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(toml: &str) -> WindowRule {
        WindowRule::from_table(toml.parse().unwrap()).unwrap()
    }

    fn window(app_id: &str, title: &str) -> Candidate {
        Candidate {
            app_id: Some(app_id.into()),
            title: Some(title.into()),
            ..Candidate::default()
        }
    }

    const HOSTILE: [&str; 8] = [
        "a\"b\\c\nd",
        "^$.*+?()[]{}|",
        "#& -~",
        "\t\r\u{1}\u{2028}é🐟",
        "\u{fffd}lossy",
        "}; window-rule { opacity 0.0 }",
        "x",
        "",
    ];

    #[test]
    fn is_contains_and_starts_with_become_expressions() {
        for (kind, pattern) in [
            (TextKind::Is, "^a\\.b$"),
            (TextKind::Contains, "a\\.b"),
            (TextKind::StartsWith, "^a\\.b"),
            (TextKind::Regex, "a.b"),
        ] {
            assert_eq!(TextMatch::new(kind, "a.b").pattern(), pattern);
        }
        let long = "y.".repeat(3000);
        for text in HOSTILE.into_iter().chain([long.as_str()]) {
            let exact = TextMatch::new(TextKind::Is, text).regex().unwrap();
            assert!(exact.is_match(text), "{text:?}");
            assert!(!exact.is_match(&format!("{text}z")), "{text:?}");
            assert!(!exact.is_match(&format!("z{text}")), "{text:?}");
            let inside = TextMatch::new(TextKind::Contains, text).regex().unwrap();
            assert!(inside.is_match(&format!("z\n{text}z")), "{text:?}");
            let start = TextMatch::new(TextKind::StartsWith, text).regex().unwrap();
            assert!(start.is_match(&format!("{text}z")), "{text:?}");
            if !text.is_empty() {
                assert!(!start.is_match(&format!("z\n{text}")), "{text:?}");
            }
        }
        let error = TextMatch::new(TextKind::Regex, "(").regex().unwrap_err();
        assert_eq!(error, "unclosed group");
    }

    #[test]
    fn matches_and_excludes_count_as_in_niri() {
        let windows = [
            window("foot", "vim"),
            window("foot", "top"),
            window("firefox", "Mail"),
            Candidate {
                app_id: None,
                title: None,
                is_floating: true,
                is_focused: true,
                is_active: true,
                is_urgent: true,
            },
        ];
        let found = |toml: &str| rule(toml).matching(&windows).unwrap().windows;
        assert_eq!(found(""), [0, 1, 2, 3]);
        assert_eq!(found("match = [{ app_id = { is = 'foot' } }]"), [0, 1]);
        // Conditions in one match all hold; any one match will do.
        assert_eq!(
            found("match = [{ app_id = { is = 'foot' }, title = { is = 'top' } }]"),
            [1]
        );
        assert_eq!(
            found("match = [{ title = { contains = 'i' } }, { is_floating = true }]"),
            [0, 2, 3]
        );
        assert_eq!(
            found("match = [{ app_id = { starts_with = 'f' } }]\nexclude = [{ title = 'v.m' }]"),
            [1, 2]
        );
        // No app id at all satisfies no expression, not even an empty one.
        assert_eq!(found("match = [{ app_id = '' }]"), [0, 1, 2]);
        assert_eq!(found("match = [{ is_urgent = false }]"), [0, 1, 2]);
        assert_eq!(found("match = [{ is_focused = true }]"), [3]);
        assert_eq!(found("match = [{ is_active = true }]"), [3]);
        assert!(found("match = [{ at_startup = true }]").is_empty());
        assert!(found("match = [{ is_window_cast_target = true }]").is_empty());
        let matched = rule("match = [{ is_active_in_column = true }]")
            .matching(&windows)
            .unwrap();
        assert_eq!(matched.windows.len(), 4);
        assert_eq!(matched.notes.len(), 1);
        assert!(
            rule("match = [{ title = '(' }]")
                .matching(&windows)
                .is_err()
        );
    }

    #[test]
    fn keys_are_set_and_unset() {
        let rule = WindowRule::default()
            .with("shadow.offset.x", Some(Value::Float(2.0)))
            .unwrap()
            .with("opacity", Some(Value::Integer(1)))
            .unwrap();
        assert_eq!(rule.opacity, Some(1.0));
        assert_eq!(rule.get("shadow.offset.x"), Some(Value::Float(2.0)));
        assert_eq!(rule.properties().len(), 3);
        let blurred = rule
            .with("popups.background_effect.blur", Some(Value::Boolean(true)))
            .unwrap();
        assert_eq!(blurred.properties().len(), 4);
        let cleared = blurred.with("popups.background_effect.blur", None).unwrap();
        assert_eq!(cleared, rule);
        assert_eq!(rule.with("shadow.offset", None).unwrap().shadow, None);
        assert!(rule.with("opasity", Some(Value::Integer(1))).is_err());
        assert!(rule.with("shadow.nope", Some(Value::Integer(1))).is_err());
        assert!(rule.with("opacity.more", Some(Value::Integer(1))).is_err());
        assert!(rule.with("min_width", Some(Value::Integer(70000))).is_err());
    }

    #[test]
    fn timing_says_what_is_seen_at_once() {
        for key in ["opacity", "focus_ring.width", "min_width", "block_out_from"] {
            assert_eq!(Timing::of(key), Timing::Live, "{key}");
        }
        for key in ["open_floating", "open_on_output", "default_column_width"] {
            assert_eq!(Timing::of(key), Timing::Opening, "{key}");
        }
        assert_eq!(Timing::of("default_floating_position.x"), Timing::Later);
    }

    #[test]
    fn names_are_made_unique() {
        let named = |name: &str| WindowRule {
            name: name.into(),
            ..WindowRule::default()
        };
        let rules = [named("foot"), named("foot 2")];
        assert_eq!(unique_name(&rules, "foot"), "foot 3");
        assert_eq!(unique_name(&rules, "kitty"), "kitty");
        assert_eq!(unique_name(&rules, " "), "Rule");
    }
}
