//! The shortcuts as a person thinks of them: what can be done, and which keys
//! do it. `[niri.binds]` is the other way round, key by key. Nothing here
//! touches a file; [`crate::edit::change_binds`] writes what comes out.

use std::collections::BTreeMap;

use crate::niri::{Arg, Bind};

/// `[niri.binds]` as merged.
pub type Binds = BTreeMap<String, Bind>;

const MOD: u8 = 1;
const CTRL: u8 = 2;
const SHIFT: u8 = 4;
const ALT: u8 = 8;
const LEVEL3: u8 = 16;
const LEVEL5: u8 = 32;

/// A key combination, spelled out of it: `super+shift+x` and `Mod+Shift+X` are
/// the same one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chord {
    mods: u8,
    key: String,
}

impl Chord {
    /// `None` if there is no key, or a modifier niri does not have.
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts: Vec<&str> = text.split('+').map(str::trim).collect();
        let key = parts.pop().filter(|key| !key.is_empty())?;
        if key.chars().any(|c| c.is_whitespace() || c.is_control()) || modifier(key).is_some() {
            return None;
        }
        let mut mods = 0;
        for part in parts {
            mods |= modifier(part)?;
        }
        Some(Self {
            mods,
            key: key.to_owned(),
        })
    }

    fn is(&self, other: &Self) -> bool {
        self.mods == other.mods && self.key.eq_ignore_ascii_case(&other.key)
    }

    /// The one spelling halfling writes.
    pub fn spelled(&self) -> String {
        let mut text = String::new();
        for (mask, name) in [
            (MOD, "Mod+"),
            (CTRL, "Ctrl+"),
            (SHIFT, "Shift+"),
            (ALT, "Alt+"),
            (LEVEL3, "ISO_Level3_Shift+"),
            (LEVEL5, "ISO_Level5_Shift+"),
        ] {
            if self.mods & mask != 0 {
                text.push_str(name);
            }
        }
        text.push_str(&key_name(&self.key));
        text
    }
}

fn modifier(part: &str) -> Option<u8> {
    Some(match part.to_ascii_lowercase().as_str() {
        "mod" | "super" | "win" => MOD,
        "ctrl" | "control" => CTRL,
        "shift" => SHIFT,
        "alt" => ALT,
        "iso_level3_shift" | "mod5" => LEVEL3,
        "iso_level5_shift" | "mod3" => LEVEL5,
        _ => return None,
    })
}

/// xkb's names as the built-in binds write them. niri does not care about case.
fn key_name(key: &str) -> String {
    match key.to_ascii_lowercase().as_str() {
        "bracketleft" => "BracketLeft".into(),
        "bracketright" => "BracketRight".into(),
        _ => {
            let mut chars = key.chars();
            chars
                .next()
                .map(|first| first.to_uppercase().chain(chars).collect())
                .unwrap_or_default()
        }
    }
}

/// Whether two combinations are the same keys, however they are written.
pub fn same_keys(a: &str, b: &str) -> bool {
    match (Chord::parse(a), Chord::parse(b)) {
        (Some(a), Some(b)) => a.is(&b),
        _ => a.eq_ignore_ascii_case(b),
    }
}

/// Why halfling will not make this a shortcut, if it will not. Keys without
/// Mod belong to the programs, except the ones made for the purpose.
pub fn refusal(text: &str) -> Option<String> {
    let Some(chord) = Chord::parse(text) else {
        return Some("That is not a key combination.".into());
    };
    let key = chord.key.to_ascii_lowercase();
    // xkb has more names than one for it.
    let grave = matches!(
        key.as_str(),
        "grave" | "quoteleft" | "u0060" | "u60" | "0x60"
    );
    if (chord.mods == MOD || chord.mods == MOD | SHIFT) && grave {
        return Some(
            "Mod+Grave and Mod+Shift+Grave are reserved for the drop-down terminal.".into(),
        );
    }
    if chord.mods == CTRL | SHIFT && key == "r" {
        return Some("Ctrl+Shift+R reloads pages in browsers, and stays with them.".into());
    }
    let special = key == "print" || key.starts_with("xf86");
    if chord.mods & MOD == 0 && !special {
        return Some("A shortcut needs Mod, except for Print and the media keys.".into());
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    Shell,
    Windows,
    Workspaces,
    Displays,
    Capture,
    System,
    Custom,
}

impl Group {
    pub const ALL: [Self; 7] = [
        Self::Shell,
        Self::Windows,
        Self::Workspaces,
        Self::Displays,
        Self::Capture,
        Self::System,
        Self::Custom,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Shell => "Shell and apps",
            Self::Windows => "Windows and columns",
            Self::Workspaces => "Workspaces",
            Self::Displays => "Displays",
            Self::Capture => "Screenshots and recording",
            Self::System => "System and media keys",
            Self::Custom => "Your commands",
        }
    }
}

/// What a bind does, apart from the key: its action and arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Action {
    pub name: String,
    pub args: Vec<Arg>,
}

impl Action {
    pub fn of(bind: &Bind) -> Self {
        Self {
            name: bind.action.clone(),
            args: bind.args.clone(),
        }
    }

    /// Whether a shell reads the command.
    pub fn in_shell(&self) -> bool {
        self.name == "spawn-sh"
    }

    /// The command of a `spawn` or `spawn-sh`, as one line: what
    /// [`command_bind`] makes the same action of.
    pub fn command(&self) -> Option<String> {
        let words = self.args.iter().map(arg_text);
        match self.name.as_str() {
            "spawn" => Some(
                words
                    .map(|word| quoted(&word))
                    .collect::<Vec<_>>()
                    .join(" "),
            ),
            "spawn-sh" => Some(words.collect::<Vec<_>>().join(" ")),
            _ => None,
        }
    }
}

/// `word` such that [`words`] reads it back as one.
fn quoted(word: &str) -> String {
    let plain = |c: char| c.is_alphanumeric() || "_-+=./:,@%~{}[]#!?*$&;|<>()^`".contains(c);
    if !word.is_empty() && word.chars().all(plain) {
        return word.to_owned();
    }
    if !word.contains('\'') {
        return format!("'{word}'");
    }
    let mut out = String::from('"');
    for c in word.chars() {
        if matches!(c, '"' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

/// A command line as separate words. Quotes and backslashes group and escape as
/// in a shell; nothing else means anything, so what is between the quotes
/// reaches the program as it stands.
pub fn words(line: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\'' | '"' => {
                let word = word.get_or_insert_default();
                loop {
                    match chars.next() {
                        None => return Err(format!("A quotation mark ({c}) is not closed.")),
                        Some(end) if end == c => break,
                        Some('\\') if c == '"' && matches!(chars.peek(), Some('"' | '\\')) => {
                            word.extend(chars.next());
                        }
                        Some(other) => word.push(other),
                    }
                }
            }
            '\\' => word.get_or_insert_default().push(
                chars
                    .next()
                    .ok_or("There is nothing after the last backslash.")?,
            ),
            c if c.is_whitespace() => words.extend(word.take()),
            c => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    Ok(words)
}

fn arg_text(arg: &Arg) -> String {
    match arg {
        Arg::Bool(on) => on.to_string(),
        Arg::Int(number) => number.to_string(),
        Arg::Text(text) => text.clone(),
    }
}

/// The programs halfling binds, by their command line.
const COMMANDS: &[(&str, Group, &str)] = &[
    (
        "halflingctl launcher toggle",
        Group::Shell,
        "Application launcher",
    ),
    (
        "halflingctl quick-settings toggle",
        Group::Shell,
        "Quick settings",
    ),
    (
        "halflingctl notifications toggle",
        Group::Shell,
        "Notifications",
    ),
    (
        "halflingctl clipboard toggle",
        Group::Shell,
        "Clipboard history",
    ),
    (
        "halflingctl bar toggle",
        Group::Shell,
        "Show or hide the bar",
    ),
    ("halflingctl settings", Group::Shell, "Settings"),
    ("halflingctl wallpaper browse", Group::Shell, "Wallpapers"),
    ("halflingctl rules new", Group::Shell, "New window rule"),
    ("kitty", Group::Shell, "Terminal"),
    ("nautilus", Group::Shell, "Files"),
    (
        "halflingctl capture",
        Group::Capture,
        "Screen capture toolbar",
    ),
    (
        "halflingctl capture screen",
        Group::Capture,
        "Capture the screen",
    ),
    (
        "halflingctl capture window",
        Group::Capture,
        "Capture the window",
    ),
    (
        "halflingctl capture region",
        Group::Capture,
        "Capture a region",
    ),
    (
        "halflingctl capture record toggle",
        Group::Capture,
        "Start or stop screen recording",
    ),
    ("halflingctl lock", Group::System, "Lock the screen"),
    (
        "halflingctl quick-settings show --page power",
        Group::System,
        "Power menu",
    ),
    ("halflingctl volume up", Group::System, "Volume up"),
    ("halflingctl volume down", Group::System, "Volume down"),
    ("halflingctl volume mute", Group::System, "Mute"),
    ("halflingctl mic mute", Group::System, "Mute the microphone"),
    ("halflingctl brightness up", Group::System, "Brightness up"),
    (
        "halflingctl brightness down",
        Group::System,
        "Brightness down",
    ),
];

/// niri's own actions that halfling binds.
const ACTIONS: &[(&str, Group, &str)] = &[
    ("close-window", Group::Windows, "Close the window"),
    ("maximize-column", Group::Windows, "Maximize the column"),
    ("fullscreen-window", Group::Windows, "Fullscreen"),
    (
        "toggle-window-floating",
        Group::Windows,
        "Float or tile the window",
    ),
    (
        "switch-focus-between-floating-and-tiling",
        Group::Windows,
        "Switch focus between floating and tiled",
    ),
    (
        "toggle-column-tabbed-display",
        Group::Windows,
        "Tabbed column",
    ),
    ("center-column", Group::Windows, "Center the column"),
    (
        "center-visible-columns",
        Group::Windows,
        "Center the visible columns",
    ),
    (
        "expand-column-to-available-width",
        Group::Windows,
        "Fill the free width",
    ),
    (
        "switch-preset-column-width",
        Group::Windows,
        "Next column width",
    ),
    (
        "switch-preset-window-height",
        Group::Windows,
        "Next window height",
    ),
    (
        "reset-window-height",
        Group::Windows,
        "Reset the window height",
    ),
    (
        "consume-or-expel-window-left",
        Group::Windows,
        "Move the window into or out of the column, left",
    ),
    (
        "consume-or-expel-window-right",
        Group::Windows,
        "Move the window into or out of the column, right",
    ),
    (
        "expel-window-from-column",
        Group::Windows,
        "Take the window out of the column",
    ),
    (
        "focus-column-left",
        Group::Windows,
        "Focus the column to the left",
    ),
    (
        "focus-column-right",
        Group::Windows,
        "Focus the column to the right",
    ),
    (
        "focus-column-first",
        Group::Windows,
        "Focus the first column",
    ),
    ("focus-column-last", Group::Windows, "Focus the last column"),
    ("focus-window-up", Group::Windows, "Focus the window above"),
    (
        "focus-window-down",
        Group::Windows,
        "Focus the window below",
    ),
    ("move-column-left", Group::Windows, "Move the column left"),
    ("move-column-right", Group::Windows, "Move the column right"),
    (
        "move-column-to-first",
        Group::Windows,
        "Move the column to the start",
    ),
    (
        "move-column-to-last",
        Group::Windows,
        "Move the column to the end",
    ),
    ("move-window-up", Group::Windows, "Move the window up"),
    ("move-window-down", Group::Windows, "Move the window down"),
    ("focus-workspace-up", Group::Workspaces, "Workspace above"),
    ("focus-workspace-down", Group::Workspaces, "Workspace below"),
    (
        "move-column-to-workspace-up",
        Group::Workspaces,
        "Move the column to the workspace above",
    ),
    (
        "move-column-to-workspace-down",
        Group::Workspaces,
        "Move the column to the workspace below",
    ),
    (
        "move-workspace-up",
        Group::Workspaces,
        "Move the workspace up",
    ),
    (
        "move-workspace-down",
        Group::Workspaces,
        "Move the workspace down",
    ),
    ("toggle-overview", Group::Workspaces, "Overview"),
    (
        "focus-monitor-left",
        Group::Displays,
        "Focus the display to the left",
    ),
    (
        "focus-monitor-right",
        Group::Displays,
        "Focus the display to the right",
    ),
    (
        "focus-monitor-up",
        Group::Displays,
        "Focus the display above",
    ),
    (
        "focus-monitor-down",
        Group::Displays,
        "Focus the display below",
    ),
    (
        "move-column-to-monitor-left",
        Group::Displays,
        "Move the column to the display on the left",
    ),
    (
        "move-column-to-monitor-right",
        Group::Displays,
        "Move the column to the display on the right",
    ),
    (
        "move-column-to-monitor-up",
        Group::Displays,
        "Move the column to the display above",
    ),
    (
        "move-column-to-monitor-down",
        Group::Displays,
        "Move the column to the display below",
    ),
    (
        "power-off-monitors",
        Group::Displays,
        "Turn off the displays",
    ),
    ("quit", Group::System, "Log out"),
    (
        "show-hotkey-overlay",
        Group::System,
        "Show niri's list of shortcuts",
    ),
    (
        "toggle-keyboard-shortcuts-inhibit",
        Group::System,
        "Let an app have every key, or take them back",
    ),
];

/// Which group an action belongs in and what it is called.
pub fn describe(action: &Action, title: Option<&str>) -> (Group, String) {
    if let Some(command) = action.command() {
        // Run by a shell it is a person's own, whatever it says.
        if !action.in_shell()
            && let Some((_, group, name)) = COMMANDS.iter().find(|(known, ..)| *known == command)
        {
            return (*group, (*name).to_owned());
        }
        let name = title.map_or(command, str::to_owned);
        return (Group::Custom, name);
    }
    let first = action.args.first().map(arg_text);
    match (action.name.as_str(), first.as_deref()) {
        ("focus-workspace", Some(n)) => (Group::Workspaces, format!("Go to workspace {n}")),
        ("move-column-to-workspace", Some(n)) => (
            Group::Workspaces,
            format!("Move the column to workspace {n}"),
        ),
        ("set-column-width", Some(by)) => (Group::Windows, format!("Column width {by}")),
        ("set-window-height", Some(by)) => (Group::Windows, format!("Window height {by}")),
        (name, _) => match ACTIONS.iter().find(|(known, ..)| *known == name) {
            Some((_, group, label)) => (*group, (*label).to_owned()),
            None => {
                let mut label = title.map_or_else(|| name.replace('-', " "), str::to_owned);
                if let Some(first) = first {
                    label = format!("{label} {first}");
                }
                (Group::System, key_name(&label))
            }
        },
    }
}

/// One thing that can be done, and its keys.
#[derive(Debug, Clone, PartialEq)]
pub struct Shortcut {
    pub action: Action,
    pub name: String,
    pub group: Group,
    /// Those that work, as the config spells them.
    pub keys: Vec<String>,
    /// The person's own commands keep their keys while off.
    pub off_keys: Vec<String>,
    /// Those it has without the user's file.
    pub defaults: Vec<String>,
    /// A command that halfling does not bind by itself.
    pub custom: bool,
    /// A bind to copy for another key.
    pub template: Bind,
}

impl Shortcut {
    pub fn is_default(&self) -> bool {
        let same = |a: &[String], b: &[String]| {
            a.len() == b.len() && a.iter().all(|x| b.iter().any(|y| same_keys(x, y)))
        };
        same(&self.keys, &self.defaults)
    }
}

fn is_wheel(key: &str) -> bool {
    key.to_ascii_lowercase().contains("wheel") || key.to_ascii_lowercase().contains("touchpad")
}

/// Every action that is bound, or would be without the user's file, in the
/// order of their groups.
pub fn list(current: &Binds, base: &Binds) -> Vec<Shortcut> {
    let mut found: Vec<Shortcut> = Vec::new();
    let mut at = |bind: &Bind, custom: bool| -> usize {
        let action = Action::of(bind);
        if let Some(at) = found.iter().position(|s| s.action == action) {
            return at;
        }
        let (group, name) = describe(&action, bind.title.as_deref());
        found.push(Shortcut {
            action,
            name,
            group,
            keys: Vec::new(),
            off_keys: Vec::new(),
            defaults: Vec::new(),
            custom,
            template: Bind {
                disabled: false,
                ..bind.clone()
            },
        });
        found.len() - 1
    };
    let mut defaults = Vec::new();
    for (key, bind) in base {
        if !bind.action.is_empty() {
            let index = at(bind, false);
            if !bind.disabled {
                defaults.push((index, key.clone()));
            }
        }
    }
    let mut keys = Vec::new();
    for (key, bind) in current {
        if bind.action.is_empty() {
            continue;
        }
        let action = Action::of(bind);
        let custom = describe(&action, None).0 == Group::Custom
            && !base.values().any(|known| Action::of(known) == action);
        if bind.disabled && !custom {
            continue;
        }
        let index = at(bind, custom);
        keys.push((index, key.clone(), bind.clone()));
    }
    for (index, key) in defaults {
        found[index].defaults.push(key);
    }
    // A keyboard key is the better pattern: wheel binds carry a cooldown.
    keys.sort_by_key(|(_, key, _)| is_wheel(key));
    for (index, key, bind) in keys {
        let shortcut = &mut found[index];
        if bind.disabled {
            shortcut.off_keys.push(key);
        } else {
            if shortcut.keys.is_empty() {
                shortcut.template = bind;
            }
            shortcut.keys.push(key);
        }
    }
    found.sort_by_key(|s| (s.group, natural(&s.name)));
    found
}

/// Sorts "workspace 2" before "workspace 10".
fn natural(name: &str) -> String {
    let mut out = String::new();
    let mut digits = String::new();
    for c in name.chars().chain(std::iter::once('\0')) {
        if c.is_ascii_digit() {
            digits.push(c);
            continue;
        }
        if !digits.is_empty() {
            out.push_str(&format!("{digits:0>6}"));
            digits.clear();
        }
        out.extend(c.to_lowercase());
    }
    out
}

/// Another action that has these keys now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    pub key: String,
    pub name: String,
}

/// Who else would lose `key` if `own` took it.
pub fn conflicts(current: &Binds, key: &str, own: Option<&Action>) -> Vec<Conflict> {
    current
        .iter()
        .filter(|(known, bind)| !bind.disabled && !bind.action.is_empty() && same_keys(known, key))
        .filter(|(_, bind)| own.is_none_or(|own| Action::of(bind) != *own))
        .map(|(known, bind)| Conflict {
            key: known.clone(),
            name: describe(&Action::of(bind), bind.title.as_deref()).1,
        })
        .collect()
}

fn free(binds: &mut Binds, key: &str) {
    binds.retain(|known, _| !same_keys(known, key));
}

/// `shortcut` has `new` in place of `old`, or in addition with no `old`.
/// Whoever had `new` has lost it.
pub fn with_key(current: &Binds, shortcut: &Shortcut, old: Option<&str>, new: &str) -> Binds {
    let mut binds = current.clone();
    let mut bind = old
        .and_then(|old| current.get(old))
        .unwrap_or(&shortcut.template)
        .clone();
    bind.disabled = false;
    // A cooldown paces the wheel; on a key it only makes it deaf.
    if !is_wheel(new) && old.is_none_or(is_wheel) {
        bind.cooldown_ms = None;
    }
    if let Some(old) = old {
        binds.remove(old);
    }
    free(&mut binds, new);
    let spelled = Chord::parse(new).map_or_else(|| new.to_owned(), |chord| chord.spelled());
    binds.insert(spelled, bind);
    binds
}

/// `shortcut` without `key`.
pub fn without_key(current: &Binds, key: &str) -> Binds {
    let mut binds = current.clone();
    binds.remove(key);
    binds
}

/// Without any of its keys. A person's own command keeps them, switched off,
/// so that it is not lost.
pub fn disabled(current: &Binds, shortcut: &Shortcut) -> Binds {
    let mut binds = current.clone();
    for key in &shortcut.keys {
        if shortcut.custom {
            if let Some(bind) = binds.get_mut(key) {
                bind.disabled = true;
            }
        } else {
            binds.remove(key);
        }
    }
    binds
}

/// A person's command switched back on, on the keys it kept.
pub fn enabled(current: &Binds, shortcut: &Shortcut) -> Binds {
    let mut binds = current.clone();
    for key in &shortcut.off_keys {
        if let Some(bind) = binds.get_mut(key) {
            bind.disabled = false;
        }
    }
    binds
}

/// Gone: for a person's own command.
pub fn removed(current: &Binds, shortcut: &Shortcut) -> Binds {
    let mut binds = current.clone();
    for key in shortcut.keys.iter().chain(&shortcut.off_keys) {
        binds.remove(key);
    }
    binds
}

/// As it is without the user's file. Who holds one of its keys loses it.
pub fn reset(current: &Binds, base: &Binds, shortcut: &Shortcut) -> Binds {
    let mut binds = current.clone();
    for key in shortcut.keys.iter().chain(&shortcut.off_keys) {
        binds.remove(key);
    }
    for (key, bind) in base {
        if Action::of(bind) == shortcut.action {
            if !bind.disabled {
                free(&mut binds, key);
            }
            binds.insert(key.clone(), bind.clone());
        }
    }
    binds
}

/// What a command of the person's own is bound as. A shell reads it only if
/// asked for.
pub fn command_bind(name: &str, command: &str, shell: bool) -> Result<Bind, String> {
    let args = if shell {
        vec![command.to_owned()]
    } else {
        words(command)?
    };
    if args.first().is_none_or(|program| program.trim().is_empty()) {
        return Err("There is no program to run.".into());
    }
    Ok(Bind {
        action: if shell { "spawn-sh" } else { "spawn" }.into(),
        args: args.into_iter().map(Arg::Text).collect(),
        title: Some(name.to_owned()),
        repeat: false,
        ..Bind::default()
    })
}

/// Every key of `shortcut` runs what `bind` does instead: a renamed or changed
/// command. How each key behaves otherwise stays.
pub fn replaced(current: &Binds, shortcut: &Shortcut, bind: &Bind) -> Binds {
    let mut binds = current.clone();
    for (key, off) in shortcut
        .keys
        .iter()
        .map(|key| (key, false))
        .chain(shortcut.off_keys.iter().map(|key| (key, true)))
    {
        binds.insert(
            key.clone(),
            Bind {
                action: bind.action.clone(),
                args: bind.args.clone(),
                title: bind.title.clone(),
                disabled: off,
                ..current.get(key).unwrap_or(bind).clone()
            },
        );
    }
    binds
}

/// A new command on `key`.
pub fn added(current: &Binds, key: &str, bind: Bind) -> Binds {
    let mut binds = current.clone();
    free(&mut binds, key);
    let spelled = Chord::parse(key).map_or_else(|| key.to_owned(), |chord| chord.spelled());
    binds.insert(spelled, bind);
    binds
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::niri::Niri;

    fn defaults() -> Binds {
        Niri::default().binds
    }

    fn find<'a>(list: &'a [Shortcut], name: &str) -> &'a Shortcut {
        list.iter()
            .find(|s| s.name == name)
            .unwrap_or_else(|| panic!("no {name}"))
    }

    #[test]
    fn keys_without_mod_are_refused_except_the_made_ones() {
        for bad in [
            "T",
            "Ctrl+T",
            "Alt+F4",
            "Shift+Ctrl+R",
            "Ctrl+Shift+R",
            "control+shift+r",
            "Mod+grave",
            "Super+Grave",
            "Mod+quoteleft",
            "Mod+U0060",
            "Mod+Shift+grave",
            "Super+Shift+quoteleft",
            "Mod+",
            "Mod",
            "Mod+Shift",
            "",
            "Hyper+a",
            "Mod+a b",
        ] {
            assert!(refusal(bad).is_some(), "{bad:?}");
        }
        for good in [
            "Mod+T",
            "Super+t",
            "Print",
            "Ctrl+Print",
            "Alt+Shift+Print",
            "XF86AudioPlay",
            "Ctrl+XF86AudioRaiseVolume",
            "Mod+Shift+R",
            "Mod+Ctrl+grave",
        ] {
            assert_eq!(refusal(good), None, "{good}");
        }
        assert!(refusal("Ctrl+Shift+R").unwrap().contains("browser"));
        assert!(refusal("Mod+grave").unwrap().contains("reserved"));
    }

    #[test]
    fn spellings_of_one_combination_are_one() {
        assert!(same_keys("super+shift+x", "Mod+Shift+X"));
        assert!(same_keys("Shift+Ctrl+Mod+a", "Mod+Control+Shift+A"));
        assert!(!same_keys("Mod+x", "Mod+Shift+x"));
        assert_eq!(
            Chord::parse("shift+super+x").unwrap().spelled(),
            "Mod+Shift+X"
        );
        assert_eq!(
            Chord::parse("Mod+bracketleft").unwrap().spelled(),
            "Mod+BracketLeft"
        );
        assert_eq!(
            Chord::parse("Mod+page_down").unwrap().spelled(),
            "Mod+Page_down"
        );
    }

    #[test]
    fn every_default_bind_has_a_name_and_a_group() {
        let binds = defaults();
        let list = list(&binds, &binds);
        for shortcut in &list {
            assert_ne!(shortcut.group, Group::Custom, "{}", shortcut.name);
            assert!(
                !shortcut.custom && shortcut.is_default(),
                "{}",
                shortcut.name
            );
            // None fell back to the action's own words.
            assert!(
                !shortcut.name.contains('-') || shortcut.name.contains(" -"),
                "{}",
                shortcut.name
            );
        }
        let keys: usize = list.iter().map(|s| s.keys.len()).sum();
        assert_eq!(keys, binds.len());
        let names: std::collections::BTreeSet<_> = list.iter().map(|s| &s.name).collect();
        assert_eq!(names.len(), list.len(), "two actions share a name");
        assert_eq!(find(&list, "Terminal").keys, ["Mod+T"]);
        assert_eq!(find(&list, "Screen capture toolbar").keys.len(), 3);
    }

    #[test]
    fn a_key_changes_and_the_default_comes_back() {
        let base = defaults();
        let terminal = find(&list(&base, &base), "Terminal").clone();
        let changed = with_key(&base, &terminal, Some("Mod+T"), "super+alt+t");
        assert!(!changed.contains_key("Mod+T"));
        assert_eq!(changed["Mod+Alt+T"].args, base["Mod+T"].args);
        let now = list(&changed, &base);
        let terminal = find(&now, "Terminal");
        assert_eq!(terminal.keys, ["Mod+Alt+T"]);
        assert_eq!(terminal.defaults, ["Mod+T"]);
        assert!(!terminal.is_default());
        assert_eq!(reset(&changed, &base, terminal), base);

        // A second key, then neither.
        let two = with_key(&changed, terminal, None, "Mod+Ctrl+T");
        let now = list(&two, &base);
        let terminal = find(&now, "Terminal");
        assert_eq!(terminal.keys.len(), 2);
        let off = disabled(&two, terminal);
        let now = list(&off, &base);
        assert!(find(&now, "Terminal").keys.is_empty());
    }

    #[test]
    fn a_taken_key_is_named_and_replaced() {
        let base = defaults();
        let all = list(&base, &base);
        let terminal = find(&all, "Terminal");
        let taken = conflicts(&base, "Super+Space", Some(&terminal.action));
        assert_eq!(taken.len(), 1);
        assert_eq!(taken[0].name, "Application launcher");
        assert_eq!(taken[0].key, "Mod+Space");
        // Its own key is no conflict.
        assert!(conflicts(&base, "Mod+T", Some(&terminal.action)).is_empty());
        let changed = with_key(&base, terminal, Some("Mod+T"), "Mod+Space");
        let now = list(&changed, &base);
        assert!(find(&now, "Application launcher").keys.is_empty());
        assert_eq!(find(&now, "Terminal").keys, ["Mod+Space"]);
        // Giving the launcher its key back takes it from the terminal.
        let launcher = find(&now, "Application launcher");
        let back = reset(&changed, &base, launcher);
        assert!(find(&list(&back, &base), "Terminal").keys.is_empty());
    }

    #[test]
    fn a_wheel_binds_cooldown_stays_with_the_wheel() {
        let base = defaults();
        let all = list(&base, &base);
        let up = find(&all, "Workspace above");
        let added = with_key(&base, up, None, "Mod+Alt+K");
        assert_eq!(added["Mod+Alt+K"].cooldown_ms, None);
    }

    #[test]
    fn a_command_line_becomes_words_and_back() {
        let read = |line: &str| words(line).unwrap();
        assert_eq!(read("  foot  -e a "), ["foot", "-e", "a"]);
        assert_eq!(
            read(r#"a 'b c' "d \"e\" \n" f\ g '' x'y'z"#),
            ["a", "b c", r#"d "e" \n"#, "f g", "", "xyz"]
        );
        assert!(read("  ").is_empty());
        for bad in ["a 'b", "a \"b", "a \\"] {
            assert!(words(bad).is_err(), "{bad}");
        }
        for args in [
            vec!["sh", "-c", "echo \"$(id)\" 'x' `y` \\ $HOME"],
            vec!["a", "", " ", "\n", "line\nline", "'", "\"", "\\", "\\\\'"],
            vec!["~/bin/x", "a|b", "日本 語"],
        ] {
            let action = Action {
                name: "spawn".into(),
                args: args.iter().map(|a| Arg::Text((*a).into())).collect(),
            };
            let line = action.command().unwrap();
            assert_eq!(read(&line), args, "{line}");
            let bind = command_bind("n", &line, false).unwrap();
            assert_eq!(Action::of(&bind), action);
        }
        // The shell's text is not touched.
        let line = "echo \"$(id)\"  | cat 'x";
        let bind = command_bind("n", line, true).unwrap();
        assert_eq!(bind.action, "spawn-sh");
        assert_eq!(Action::of(&bind).command().unwrap(), line);
        assert!(command_bind("n", " ", false).is_err());
        assert!(command_bind("n", "''", false).is_err());
        assert!(command_bind("n", " ", true).is_err());
    }

    #[test]
    fn a_shells_line_is_ones_own_even_if_halfling_has_it_too() {
        let base = defaults();
        let bind = command_bind("My lock", "halflingctl lock", true).unwrap();
        let all = list(&added(&base, "Mod+Alt+L", bind), &base);
        let mine = find(&all, "My lock");
        assert!(mine.custom);
        assert_eq!(mine.group, Group::Custom);
    }

    #[test]
    fn a_rename_keeps_how_the_key_behaves() {
        let base = defaults();
        let mut bind = command_bind("Music", "x", false).unwrap();
        bind.allow_when_locked = true;
        bind.repeat = true;
        let binds = added(&base, "Mod+Alt+M", bind);
        let all = list(&binds, &base);
        let new = command_bind("Tunes", "y", false).unwrap();
        let renamed = replaced(&binds, find(&all, "Music"), &new);
        let bind = &renamed["Mod+Alt+M"];
        assert!(bind.allow_when_locked && bind.repeat);
        assert_eq!(bind.title.as_deref(), Some("Tunes"));
        assert_eq!(bind.args, new.args);
    }

    #[test]
    fn own_commands_keep_their_keys_while_off() {
        let base = defaults();
        let binds = added(
            &base,
            "mod+alt+m",
            command_bind("Music", "playerctl play-pause", false).unwrap(),
        );
        let all = list(&binds, &base);
        let music = find(&all, "Music");
        assert!(music.custom);
        assert_eq!(music.group, Group::Custom);
        assert_eq!(music.keys, ["Mod+Alt+M"]);
        let off = disabled(&binds, music);
        assert!(off["Mod+Alt+M"].disabled);
        let all = list(&off, &base);
        let music = find(&all, "Music");
        assert!(music.keys.is_empty());
        assert_eq!(music.off_keys, ["Mod+Alt+M"]);
        assert_eq!(enabled(&off, music), binds);
        assert_eq!(removed(&off, music), base);
        let renamed = replaced(&off, music, &command_bind("Tunes", "x", true).unwrap());
        assert!(renamed["Mod+Alt+M"].disabled);
        assert_eq!(renamed["Mod+Alt+M"].title.as_deref(), Some("Tunes"));
    }
}
