//! The gesture patches of `nix/niri`: `halfling/gestures.kdl`, and the progress
//! of a swipe over IPC, spoken as plain JSON beside `niri_ipc`.

use std::fmt::Write as _;
use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread;
use std::time::Duration;

use halfling_config::gestures::{GestureApp, Gestures, Trigger};
use serde::Deserialize;

use crate::Niri;
use crate::displays::{INCLUDE_DEPTH, included};
use crate::install::{Validation, validate_with_niri};
use crate::render::{HEADER, block, quote};
use crate::rules::plain;

/// The file, relative to niri's config directory.
pub const FILE: &str = "halfling/gestures.kdl";

/// The settings application. Its sideways swipes do nothing, so that its test
/// area is told about them.
pub const TEST_APP_ID: &str = "dev.halfling.Settings";

/// One `app` entry.
fn entry(app: &GestureApp, distance: u32) -> String {
    let mut head = format!("app {}", quote(&app.title()));
    if let Some(app_id) = &app.app_id {
        let _ = write!(head, " app-id={}", quote(&app_id.pattern()));
    }
    let mut body = vec![
        format!("left {}", quote(app.left.text())),
        format!("right {}", quote(app.right.text())),
        format!("distance {}", app.distance.unwrap_or(distance)),
    ];
    if app.trigger == Trigger::Repeat {
        body.push(format!("repeat-distance {}", app.repeat_distance));
    }
    block(&head, &body)
}

fn test_entry(distance: u32) -> String {
    let pattern = format!("^{}$", TEST_APP_ID.replace('.', "\\."));
    block(
        &format!(
            "app {} app-id={}",
            quote("halfling-test-area"),
            quote(&pattern)
        ),
        &[
            "left \"none\"".into(),
            "right \"none\"".into(),
            format!("distance {distance}"),
            format!("repeat-distance {distance}"),
        ],
    )
}

/// The section of a niri that is to ignore every swipe, as the login screen's.
pub const IGNORE_ALL: &str = "gestures {\n    swipes {\n        ignore-all\n    }\n}\n";

/// Three fingers up or down on the lock screen, as the volume keys do it.
fn locked(gestures: &Gestures) -> String {
    block(
        "locked",
        &[
            "up \"halflingctl\" \"volume\" \"up\"".into(),
            "down \"halflingctl\" \"volume\" \"down\"".into(),
            format!("distance {}", gestures.distance),
            format!("repeat-distance {}", gestures.lock_repeat_distance),
        ],
    )
}

fn section(gestures: &Gestures, apps: Vec<String>) -> String {
    let mut body = vec![format!(
        "window-fingers {}",
        gestures.layout.window_fingers()
    )];
    if gestures.swap_directions {
        body.push("swap-directions".into());
    }
    body.extend(apps);
    block("gestures", &[block("swipes", &body)])
}

/// The section that holds the lock screen's swipes back and leaves unlocked
/// ones as niri has them.
const LOCKED_ONLY: &str = "gestures {\n    swipes {\n        locked-only\n    }\n}\n";

/// `halfling/gestures.kdl` for a niri that has the patches, `lock` saying
/// whether it has the one for locked swipes too, and `lock_only` whether it has
/// the one that lets gesture settings be off without losing that. An entry that
/// is off, or whose expression cannot be one, is left out.
pub(crate) fn file(gestures: &Gestures, lock: bool, lock_only: bool) -> String {
    let mut text = HEADER.to_owned();
    if !gestures.enabled {
        if lock && lock_only {
            let mut body = vec!["locked-only".to_owned()];
            if gestures.lock_volume {
                body.push(locked(gestures));
            }
            text.push_str(&block("gestures", &[block("swipes", &body)]));
        }
        return text;
    }
    let mut apps = vec![test_entry(gestures.distance)];
    apps.extend(
        gestures
            .apps
            .iter()
            .filter(|app| app.enabled && app.expression_error().is_none())
            .map(|app| entry(app, gestures.distance)),
    );
    if lock && gestures.lock_volume {
        apps.push(locked(gestures));
    }
    text.push_str(&section(gestures, apps));
    text
}

/// A directory of its own for `niri validate`, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> io::Result<Self> {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("halfling-swipe-check-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir(&path)?;
        Ok(Self(path))
    }

    fn ask(&self, text: &str, validate: &dyn Fn(&Path) -> Validation) -> Option<Validation> {
        let file = self.0.join("config.kdl");
        fs::write(&file, text).ok()?;
        Some(validate(&file))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// What `niri validate` says of a file holding `text`.
pub(crate) fn ask(text: &str, validate: &dyn Fn(&Path) -> Validation) -> Option<Validation> {
    Scratch::new().ok()?.ask(text, validate)
}

/// Whether this niri takes the section at all, asked of `niri validate`.
pub fn understood(validate: &dyn Fn(&Path) -> Validation) -> bool {
    let answer = Scratch::new().map(|scratch| scratch.ask("gestures { swipes; }\n", validate));
    matches!(answer, Ok(Some(Validation::Valid)))
}

/// Whether this niri takes what concerns locked swipes, asked of `niri
/// validate`.
pub fn lock_understood(validate: &dyn Fn(&Path) -> Validation) -> bool {
    let answer = Scratch::new().map(|scratch| scratch.ask(IGNORE_ALL, validate));
    matches!(answer, Ok(Some(Validation::Valid)))
}

/// Whether this niri takes `locked-only`, asked of `niri validate`.
pub fn lock_only_understood(validate: &dyn Fn(&Path) -> Validation) -> bool {
    let answer = Scratch::new().map(|scratch| scratch.ask(LOCKED_ONLY, validate));
    matches!(answer, Ok(Some(Validation::Valid)))
}

/// Why niri would not take this entry, asked before it is saved. Where niri has
/// no patches to ask, only the expression is looked at.
pub fn check(app: &GestureApp, validate: &dyn Fn(&Path) -> Validation) -> Result<(), String> {
    if let Some(error) = app.expression_error() {
        return Err(error);
    }
    if !understood(validate) {
        return Ok(());
    }
    let gestures = Gestures::default();
    let text = section(&gestures, vec![entry(app, gestures.distance)]);
    match Scratch::new().ok().and_then(|s| s.ask(&text, validate)) {
        Some(Validation::Invalid(error)) => Err(plain(&error)),
        _ => Ok(()),
    }
}

/// [`check`] with the niri on `PATH`.
pub fn check_with_niri(app: &GestureApp) -> Result<(), String> {
    check(app, &validate_with_niri)
}

/// The entries that are on and that are left out, by index, with why.
pub fn rejected(
    gestures: &Gestures,
    validate: &dyn Fn(&Path) -> Validation,
) -> Vec<(usize, String)> {
    gestures
        .apps
        .iter()
        .enumerate()
        .filter(|(_, app)| app.enabled)
        .filter_map(|(at, app)| check(app, validate).err().map(|error| (at, error)))
        .collect()
}

/// Whether the niri that will read the files has the gesture patches: what the
/// running one says, and if none can be asked, what `niri validate` takes.
pub fn supported() -> bool {
    match Niri::from_env().features() {
        Ok(features) => features.swipes,
        Err(_) => understood(&validate_with_niri),
    }
}

/// [`supported`], for the patch that ignores swipes on a locked session.
pub fn lock_supported() -> bool {
    match Niri::from_env().features() {
        Ok(features) => features.swipe_lock,
        Err(_) => lock_understood(&validate_with_niri),
    }
}

/// [`supported`], for the patch behind `locked-only`.
pub fn lock_only_supported() -> bool {
    match Niri::from_env().features() {
        Ok(features) => features.swipe_lock_only,
        Err(_) => lock_only_understood(&validate_with_niri),
    }
}

/// What the `user.kdl` in niri's directory `dir` says about the touchpad, one
/// line for each setting. Its section replaces the whole of halfling's.
pub fn user_touchpad(dir: &Path) -> Option<Vec<String>> {
    touchpad_in(&dir.join(crate::USER), INCLUDE_DEPTH)
}

/// Whether the touchpad scrolls the natural way, as `user.kdl` in niri's
/// directory or else the config has it. niri's swipes go by it.
pub fn natural_scroll(config: &halfling_config::Config, dir: Option<&Path>) -> bool {
    match dir.and_then(user_touchpad) {
        Some(lines) => lines
            .iter()
            .any(|line| line == "natural-scroll" || line == "natural-scroll true"),
        // niri's own default is not to.
        None => config.niri.input.touchpad.natural_scroll == halfling_config::niri::Toggle::On,
    }
}

fn touchpad_in(file: &Path, depth: u32) -> Option<Vec<String>> {
    let text = fs::read_to_string(file).ok()?;
    let document = knuffel::parse_ast::<knuffel::span::Span>("user.kdl", &text).ok()?;
    let value = |value: &knuffel::ast::Value<knuffel::span::Span>| match &*value.literal {
        knuffel::ast::Literal::String(text) => text.to_string(),
        knuffel::ast::Literal::Bool(on) => on.to_string(),
        // Numbers as they are written.
        _ => {
            let span = value.literal.span();
            text.get(span.0..span.1).unwrap_or("?").to_owned()
        }
    };
    let mut found = None;
    for node in &document.nodes {
        match &**node.node_name {
            "input" => {
                for child in node.children().filter(|c| &**c.node_name == "touchpad") {
                    let lines = child.children().map(|setting| {
                        std::iter::once(setting.node_name.to_string())
                            .chain(setting.arguments.iter().map(value))
                            .collect::<Vec<_>>()
                            .join(" ")
                    });
                    found = Some(lines.collect());
                }
            }
            "include" if depth > 0 => {
                if let Some(path) = node.arguments.first().map(value)
                    && let Some(inner) = touchpad_in(&included(file, &path), depth - 1)
                {
                    found = Some(inner);
                }
            }
            _ => {}
        }
    }
    found
}

/// One line of niri's gesture stream (patch `0007`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub enum SwipeEvent {
    AppSwipeBegan {
        fingers: u32,
        app_id: Option<String>,
        entry: Option<String>,
    },
    AppSwipeProgressed {
        travel: f64,
        next: Option<f64>,
        triggers: u32,
    },
    AppSwipeEnded {
        completed: bool,
        triggers: u32,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

/// How far the swipe at hand has come, made of the events.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Swipe {
    /// Fingers, until the swipe ends.
    pub fingers: Option<u32>,
    pub app_id: Option<String>,
    pub entry: Option<String>,
    /// Negative to the left.
    pub travel: f64,
    pub triggers: u32,
    /// The side of the latest trigger.
    pub side: Option<Side>,
    /// How the last swipe ended.
    pub completed: Option<bool>,
    /// The travel of the latest trigger.
    from: f64,
    next: Option<f64>,
}

impl Swipe {
    pub fn apply(&mut self, event: &SwipeEvent) {
        match event {
            SwipeEvent::AppSwipeBegan {
                fingers,
                app_id,
                entry,
            } => {
                *self = Self {
                    fingers: Some(*fingers),
                    app_id: app_id.clone(),
                    entry: entry.clone(),
                    ..Self::default()
                };
            }
            SwipeEvent::AppSwipeProgressed {
                travel,
                next,
                triggers,
            } => {
                if *triggers > self.triggers {
                    self.side = Some(if *travel < self.from {
                        Side::Left
                    } else {
                        Side::Right
                    });
                    self.from = self.next.unwrap_or(*travel);
                    // One event may pass several.
                    if next.is_some_and(|next| (next - self.from).abs() < f64::EPSILON) {
                        self.from = *travel;
                    }
                }
                self.travel = *travel;
                self.next = *next;
                self.triggers = *triggers;
            }
            SwipeEvent::AppSwipeEnded {
                completed,
                triggers,
            } => {
                self.fingers = None;
                self.triggers = *triggers;
                self.completed = Some(*completed);
            }
        }
    }

    /// From the latest trigger to the next, 0 to 1. Full when there is no next
    /// one.
    pub fn toward_next(&self) -> f64 {
        match self.next {
            Some(next) if next != self.from => {
                ((self.travel - self.from) / (next - self.from)).clamp(0.0, 1.0)
            }
            _ if self.triggers > 0 => 1.0,
            _ => 0.0,
        }
    }
}

/// Reads the stream until it closes or `on_event` says to stop. `Ok(false)` if
/// this niri has no such stream.
fn follow(socket: &Path, on_event: &mut impl FnMut(SwipeEvent) -> bool) -> io::Result<bool> {
    let mut stream = UnixStream::connect(socket)?;
    stream.write_all(b"\"GestureEventStream\"\n")?;
    let mut lines = BufReader::new(stream).lines();
    let Some(reply) = lines.next() else {
        return Ok(true);
    };
    if serde_json::from_str::<serde_json::Value>(&reply?)?
        .get("Ok")
        .is_none()
    {
        return Ok(false);
    }
    for line in lines {
        // A kind of event from a newer patch is passed over.
        if let Ok(event) = serde_json::from_str(&line?)
            && !on_event(event)
        {
            return Ok(false);
        }
    }
    Ok(true)
}

impl Niri {
    /// Follows niri's swipe progress on a new thread until `on_event` returns
    /// false or niri turns out not to offer it.
    pub fn watch_swipes(&self, mut on_event: impl FnMut(SwipeEvent) -> bool + Send + 'static) {
        let Ok(socket) = self.path().map(Path::to_path_buf) else {
            return;
        };
        let spawned = thread::Builder::new()
            .name("niri-swipes".into())
            .spawn(move || {
                loop {
                    match follow(&socket, &mut on_event) {
                        Ok(false) => break,
                        Ok(true) => {}
                        Err(error) => log::debug!("cannot follow niri's swipes: {error}"),
                    }
                    thread::sleep(Duration::from_secs(2));
                }
            });
        if let Err(error) = spawned {
            log::warn!("cannot follow niri's swipes: {error}");
        }
    }
}

#[cfg(test)]
mod tests;
