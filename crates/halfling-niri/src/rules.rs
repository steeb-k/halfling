//! Window rules as KDL: writing halfling's, asking niri whether it takes them,
//! and reading the user's own so that the list of rules is the whole truth.

use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use halfling_config::niri::{DefaultWidth, PresetWidth};
use halfling_config::rules::{
    BackgroundEffect, BlockOutFrom, ColumnDisplay, CornerRadius, Gradient, LineRule, Match,
    ShadowRule, TabIndicatorRule, TextMatch, WindowRule, shorten,
};
use serde::{Deserialize, Serialize};

use crate::displays::{INCLUDE_DEPTH, included};
use crate::install::Validation;
use crate::render::{HEADER, block, quote};

/// The file the rules are written to, relative to niri's config directory.
pub const FILE: &str = "halfling/window-rules.kdl";

/// `halfling/window-rules.kdl`: the rules that are on, in order.
pub(crate) fn file(rules: &[WindowRule]) -> String {
    let mut text = HEADER.to_owned();
    for rule in rules.iter().filter(|rule| rule.enabled) {
        // Nothing in a name can end the comment.
        let name = shorten(&rule.name, 100);
        if !name.is_empty() {
            let _ = writeln!(text, "// {name}");
        }
        text.push_str(&render(rule));
    }
    text
}

fn matcher(node: &str, of: &Match) -> String {
    let mut line = node.to_owned();
    let mut text = |name: &str, value: &Option<TextMatch>| {
        if let Some(value) = value {
            let _ = write!(line, " {name}={}", quote(&value.pattern()));
        }
    };
    text("app-id", &of.app_id);
    text("title", &of.title);
    for (key, _) in halfling_config::rules::CONDITIONS {
        if let Some(on) = of.condition(key) {
            let _ = write!(line, " {}={on}", key.replace('_', "-"));
        }
    }
    line
}

fn flag(body: &mut Vec<String>, name: &str, value: Option<bool>) {
    if let Some(value) = value {
        body.push(format!("{name} {value}"));
    }
}

fn number<T: std::fmt::Debug>(body: &mut Vec<String>, name: &str, value: Option<T>) {
    if let Some(value) = value {
        // `{:?}` keeps a decimal point.
        body.push(format!("{name} {value:?}"));
    }
}

fn word(body: &mut Vec<String>, name: &str, value: Option<&str>) {
    if let Some(value) = value {
        body.push(format!("{name} {}", quote(value)));
    }
}

fn size(body: &mut Vec<String>, name: &str, value: Option<DefaultWidth>) {
    let inner = match value {
        None => return,
        // The window chooses.
        Some(DefaultWidth::Auto) => Vec::new(),
        Some(DefaultWidth::Width(PresetWidth::Proportion(p))) => vec![format!("proportion {p:?};")],
        Some(DefaultWidth::Width(PresetWidth::Fixed(px))) => vec![format!("fixed {px};")],
    };
    body.push(block(name, &inner));
}

fn radius(body: &mut Vec<String>, value: Option<CornerRadius>) {
    match value {
        None => {}
        Some(CornerRadius::All(r)) => body.push(format!("geometry-corner-radius {r:?}")),
        Some(CornerRadius::Each([a, b, c, d])) => {
            body.push(format!("geometry-corner-radius {a:?} {b:?} {c:?} {d:?}"));
        }
    }
}

fn gradient(body: &mut Vec<String>, name: &str, value: Option<&Gradient>) {
    let Some(value) = value else { return };
    let mut line = format!("{name} from={} to={}", quote(&value.from), quote(&value.to));
    if let Some(angle) = value.angle {
        let _ = write!(line, " angle={angle}");
    }
    if let Some(to) = &value.relative_to {
        let _ = write!(line, " relative-to={}", quote(to));
    }
    if let Some(space) = &value.in_ {
        let _ = write!(line, " in={}", quote(space));
    }
    body.push(line);
}

/// A section, if it says anything.
fn section(body: &mut Vec<String>, name: &str, inner: Vec<String>) {
    if !inner.is_empty() {
        body.push(block(name, &inner));
    }
}

fn on_off(body: &mut Vec<String>, value: Option<bool>) {
    if let Some(on) = value {
        body.push(if on { "on" } else { "off" }.into());
    }
}

macro_rules! paint {
    ($body:ident, $rule:ident) => {
        word(&mut $body, "active-color", $rule.active_color.as_deref());
        word(
            &mut $body,
            "inactive-color",
            $rule.inactive_color.as_deref(),
        );
        word(&mut $body, "urgent-color", $rule.urgent_color.as_deref());
        gradient(
            &mut $body,
            "active-gradient",
            $rule.active_gradient.as_ref(),
        );
        gradient(
            &mut $body,
            "inactive-gradient",
            $rule.inactive_gradient.as_ref(),
        );
        gradient(
            &mut $body,
            "urgent-gradient",
            $rule.urgent_gradient.as_ref(),
        );
    };
}

fn line_rule(body: &mut Vec<String>, name: &str, rule: Option<&LineRule>) {
    let Some(rule) = rule else { return };
    let mut inner = Vec::new();
    on_off(&mut inner, rule.enabled);
    number(&mut inner, "width", rule.width);
    paint!(inner, rule);
    section(body, name, inner);
}

fn shadow(body: &mut Vec<String>, rule: Option<&ShadowRule>) {
    let Some(rule) = rule else { return };
    let mut inner = Vec::new();
    on_off(&mut inner, rule.enabled);
    if let Some(at) = &rule.offset {
        inner.push(format!("offset x={:?} y={:?}", at.x, at.y));
    }
    number(&mut inner, "softness", rule.softness);
    number(&mut inner, "spread", rule.spread);
    flag(&mut inner, "draw-behind-window", rule.draw_behind_window);
    word(&mut inner, "color", rule.color.as_deref());
    word(&mut inner, "inactive-color", rule.inactive_color.as_deref());
    section(body, "shadow", inner);
}

fn tab_indicator(body: &mut Vec<String>, rule: Option<&TabIndicatorRule>) {
    let Some(rule) = rule else { return };
    let mut inner = Vec::new();
    paint!(inner, rule);
    section(body, "tab-indicator", inner);
}

fn background_effect(body: &mut Vec<String>, rule: Option<&BackgroundEffect>) {
    let Some(rule) = rule else { return };
    let mut inner = Vec::new();
    flag(&mut inner, "xray", rule.xray);
    flag(&mut inner, "blur", rule.blur);
    number(&mut inner, "noise", rule.noise);
    number(&mut inner, "saturation", rule.saturation);
    section(body, "background-effect", inner);
}

/// One `window-rule` node, switched on or not.
pub fn render(rule: &WindowRule) -> String {
    let mut body: Vec<String> = Vec::new();
    body.extend(rule.matches.iter().map(|m| matcher("match", m)));
    body.extend(rule.excludes.iter().map(|m| matcher("exclude", m)));

    size(&mut body, "default-column-width", rule.default_column_width);
    size(
        &mut body,
        "default-window-height",
        rule.default_window_height,
    );
    word(&mut body, "open-on-output", rule.open_on_output.as_deref());
    word(
        &mut body,
        "open-on-workspace",
        rule.open_on_workspace.as_deref(),
    );
    flag(&mut body, "open-maximized", rule.open_maximized);
    flag(
        &mut body,
        "open-maximized-to-edges",
        rule.open_maximized_to_edges,
    );
    flag(&mut body, "open-fullscreen", rule.open_fullscreen);
    flag(&mut body, "open-floating", rule.open_floating);
    flag(&mut body, "open-focused", rule.open_focused);

    number(&mut body, "min-width", rule.min_width);
    number(&mut body, "min-height", rule.min_height);
    number(&mut body, "max-width", rule.max_width);
    number(&mut body, "max-height", rule.max_height);

    line_rule(&mut body, "focus-ring", rule.focus_ring.as_ref());
    line_rule(&mut body, "border", rule.border.as_ref());
    shadow(&mut body, rule.shadow.as_ref());
    tab_indicator(&mut body, rule.tab_indicator.as_ref());
    flag(
        &mut body,
        "draw-border-with-background",
        rule.draw_border_with_background,
    );
    number(&mut body, "opacity", rule.opacity);
    radius(&mut body, rule.corner_radius);
    flag(&mut body, "clip-to-geometry", rule.clip_to_geometry);
    flag(&mut body, "baba-is-float", rule.baba_is_float);
    if let Some(from) = rule.block_out_from {
        let from = match from {
            BlockOutFrom::Screencast => "screencast",
            BlockOutFrom::ScreenCapture => "screen-capture",
        };
        body.push(format!("block-out-from \"{from}\""));
    }
    flag(
        &mut body,
        "variable-refresh-rate",
        rule.variable_refresh_rate,
    );
    if let Some(display) = rule.default_column_display {
        let display = match display {
            ColumnDisplay::Normal => "normal",
            ColumnDisplay::Tabbed => "tabbed",
        };
        body.push(format!("default-column-display \"{display}\""));
    }
    if let Some(at) = &rule.default_floating_position {
        let mut line = format!("default-floating-position x={:?} y={:?}", at.x, at.y);
        if !at.relative_to.is_empty() {
            let _ = write!(line, " relative-to={}", quote(&at.relative_to));
        }
        body.push(line);
    }
    number(&mut body, "scroll-factor", rule.scroll_factor);
    flag(&mut body, "tiled-state", rule.tiled_state);
    background_effect(&mut body, rule.background_effect.as_ref());
    if let Some(popups) = &rule.popups {
        let mut inner = Vec::new();
        number(&mut inner, "opacity", popups.opacity);
        radius(&mut inner, popups.corner_radius);
        background_effect(&mut inner, popups.background_effect.as_ref());
        section(&mut body, "popups", inner);
    }
    block("window-rule", &body)
}

/// A rule niri will not take, and why, in plain words.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RejectedRule {
    pub name: String,
    pub error: String,
}

/// One of the errors in niri's complaint.
#[derive(Debug, Default)]
struct Complaint<'a> {
    reason: String,
    /// The line of the file it is about, if it is about one.
    source: Option<&'a str>,
}

impl<'a> Complaint<'a> {
    fn read(lines: &[&'a str]) -> Self {
        let drawing = lines
            .iter()
            .position(|line| line.contains("╭─["))
            .unwrap_or(lines.len());
        // Each cause after a mark of its own, over several lines if it is long.
        // The last one says the most.
        let mut reason = String::new();
        for line in &lines[..drawing] {
            let marked = ["×", "├─▶", "╰─▶"]
                .iter()
                .find_map(|mark| line.split_once(mark));
            let text = match marked {
                Some((_, text)) => {
                    reason.clear();
                    text
                }
                None => line.trim_start().trim_start_matches('│'),
            };
            let text = text.trim();
            if !reason.is_empty() && !text.is_empty() {
                reason.push(' ');
            }
            reason.push_str(text);
        }
        // The line above the underline.
        let source = lines
            .iter()
            .position(|line| line.trim_start().starts_with('·'))
            .and_then(|at| lines[..at].last())
            .and_then(|line| line.split_once('│'))
            .map(|(_, source)| source.trim());
        Self { reason, source }
    }

    fn is_include(&self) -> bool {
        self.source.is_some_and(|line| line.starts_with("include "))
    }
}

/// niri's complaint, without its drawing of the file: what is wrong, and the
/// line it is about. The first error, if there are several.
pub fn plain(error: &str) -> String {
    let lines: Vec<&str> = error.lines().collect();
    let complaints: Vec<Complaint> = lines
        .chunk_by(|_, next| !next.starts_with("Error:"))
        .map(Complaint::read)
        // A key bound twice is complained of in two, the first only a note.
        .filter(|c| !c.reason.is_empty() && !c.reason.ends_with("first defined here"))
        .collect();
    // An error in an included file comes after one about the `include`.
    let complaint = complaints
        .iter()
        .find(|complaint| complaint.source.is_some() && !complaint.is_include())
        .or_else(|| complaints.iter().rfind(|c| c.source.is_some()))
        .or(complaints.last());
    let Some(Complaint { reason, source }) = complaint else {
        return format!("niri does not accept it: {}", shorten(error.trim(), 300));
    };
    let reason = match reason.trim_start_matches("error: ") {
        "invalid unknown format" => "not a color it knows",
        reason => reason,
    };
    match source {
        Some(source) => format!("niri does not accept `{}`: {reason}", shorten(source, 80)),
        None => format!("niri does not accept it: {reason}"),
    }
}

/// A directory of its own for `niri validate`, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> io::Result<Self> {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("halfling-rule-check-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The rules among `rules` that are on and that niri rejects, by index. One
/// run of niri when all are good; a few more to find those that are not. Where
/// niri cannot be asked, none are rejected.
pub fn rejected(
    rules: &[WindowRule],
    validate: &dyn Fn(&Path) -> Validation,
) -> Vec<(usize, String)> {
    let mut found = Vec::new();
    let mut ask = Vec::new();
    for (at, rule) in rules.iter().enumerate().filter(|(_, rule)| rule.enabled) {
        // Said better here than by niri.
        match rule.expression_error() {
            Some(error) => found.push((at, error)),
            None => ask.push(at),
        }
    }
    let Ok(scratch) = Scratch::new() else {
        log::warn!("cannot check window rules: no temporary directory");
        return found;
    };
    narrow(rules, &ask, &scratch.0, validate, &mut found);
    found.sort_by_key(|(at, _)| *at);
    found
}

fn narrow(
    rules: &[WindowRule],
    which: &[usize],
    dir: &Path,
    validate: &dyn Fn(&Path) -> Validation,
    found: &mut Vec<(usize, String)>,
) {
    if which.is_empty() {
        return;
    }
    let text: String = which.iter().map(|&at| render(&rules[at])).collect();
    let file = dir.join("config.kdl");
    if let Err(error) = fs::write(&file, text) {
        log::warn!("cannot check window rules: {error}");
        return;
    }
    let Validation::Invalid(error) = validate(&file) else {
        return;
    };
    if let [only] = which {
        found.push((*only, plain(&error)));
        return;
    }
    let (first, second) = which.split_at(which.len() / 2);
    narrow(rules, first, dir, validate, found);
    narrow(rules, second, dir, validate, found);
}

/// Why niri would not take this rule, asked before it is saved. A rule that is
/// switched off is checked as if it were on.
pub fn check(rule: &WindowRule, validate: &dyn Fn(&Path) -> Validation) -> Result<(), String> {
    let mut rule = rule.clone();
    rule.enabled = true;
    match rejected(std::slice::from_ref(&rule), validate).pop() {
        Some((_, error)) => Err(error),
        None => Ok(()),
    }
}

/// A rule of the user's own, as written there.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UserRule {
    pub file: PathBuf,
    pub matches: Vec<String>,
    pub excludes: Vec<String>,
    pub properties: Vec<String>,
}

/// What `user.kdl` and the files it includes have to say about windows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UserRules {
    pub rules: Vec<UserRule>,
    /// Files that could not be read or understood, and why.
    pub problems: Vec<String>,
}

/// Most files followed, so that a file including itself twice ends.
const MOST_FILES: u32 = 64;

/// The `window-rule`s of `file`, in the order niri sees them. Never fails: a
/// file that is missing has none, and one that cannot be understood is named.
pub fn user_rules(file: &Path) -> UserRules {
    let mut out = UserRules::default();
    let mut left = MOST_FILES;
    collect(file, INCLUDE_DEPTH, &mut left, &mut out);
    out
}

/// A node's own text on one line.
fn source(text: &str, span: &knuffel::span::Span) -> String {
    let slice = text.get(span.0..span.1).unwrap_or_default();
    let line = slice
        .lines()
        .map(str::trim)
        .filter(|line| !line.starts_with("//"))
        .collect::<Vec<_>>()
        .join(" ");
    shorten(line.trim().trim_end_matches(';'), 200)
}

fn collect(file: &Path, depth: u32, left: &mut u32, out: &mut UserRules) {
    if *left == 0 {
        return;
    }
    *left -= 1;
    let text = match fs::read(file) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return,
        Err(error) => {
            out.problems
                .push(format!("{}: cannot be read: {error}", file.display()));
            return;
        }
    };
    let Ok(document) = knuffel::parse_ast::<knuffel::span::Span>("user.kdl", &text) else {
        out.problems
            .push(format!("{}: has a syntax error", file.display()));
        return;
    };
    for node in &document.nodes {
        match &**node.node_name {
            "window-rule" => {
                let mut rule = UserRule {
                    file: file.to_owned(),
                    ..UserRule::default()
                };
                for child in node.children() {
                    let said = source(&text, child.span());
                    let rest = |name: &str| said.strip_prefix(name).unwrap_or(&said).trim().into();
                    match &**child.node_name {
                        "match" => rule.matches.push(rest("match")),
                        "exclude" => rule.excludes.push(rest("exclude")),
                        _ => rule.properties.push(said),
                    }
                }
                out.rules.push(rule);
            }
            "include" if depth > 0 => {
                let path = node
                    .arguments
                    .first()
                    .and_then(|value| match &*value.literal {
                        knuffel::ast::Literal::String(path) => Some(path.to_string()),
                        _ => None,
                    });
                if let Some(path) = path {
                    collect(&included(file, &path), depth - 1, left, out);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;
