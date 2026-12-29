//! The sessions to log in to: the `.desktop` files of the `wayland-sessions`
//! directories.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use halfling_services::apps::{Fields, expand};

/// The session offered when nothing else is said.
pub const HALFLING: &str = "halfling";
/// Longer than any session file.
const LONGEST: u64 = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    /// The file's name without `.desktop`.
    pub id: String,
    pub name: String,
    pub command: Vec<String>,
    /// `DesktopNames`.
    pub desktops: Vec<String>,
}

impl Session {
    /// The command as greetd wants it: it puts `exec` before it and gives it
    /// to a shell.
    pub fn shell_command(&self) -> String {
        self.command
            .iter()
            .map(|argument| quote(argument))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// What a session needs to be told apart.
    pub fn environment(&self) -> Vec<String> {
        let desktop = if self.desktops.is_empty() {
            self.id.clone()
        } else {
            self.desktops.join(":")
        };
        vec![
            "XDG_SESSION_TYPE=wayland".into(),
            format!("XDG_CURRENT_DESKTOP={desktop}"),
            format!("XDG_SESSION_DESKTOP={}", self.id),
        ]
    }
}

/// One word for a shell.
fn quote(argument: &str) -> String {
    let plain = !argument.is_empty()
        && argument
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./:,+@%".contains(c));
    if plain {
        argument.to_owned()
    } else {
        format!("'{}'", argument.replace('\'', "'\\''"))
    }
}

/// Undoes the escapes of a desktop file's string values.
fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('s') => out.push(' '),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('\\') => out.push('\\'),
            Some(other) => out.extend(['\\', other]),
            None => out.push('\\'),
        }
    }
    out
}

/// `None` for a file that offers no session: hidden, broken, or for a program
/// that `installed` does not find.
pub fn parse(id: &str, text: &str, installed: impl Fn(&str) -> bool) -> Option<Session> {
    let mut keys = BTreeMap::new();
    let mut in_entry = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
        } else if in_entry
            && !line.starts_with('#')
            && let Some((key, value)) = line.split_once('=')
        {
            keys.entry(key.trim()).or_insert_with(|| value.trim());
        }
    }
    let yes = |key| keys.get(key) == Some(&"true");
    if yes("Hidden") || yes("NoDisplay") {
        return None;
    }
    if let Some(program) = keys.get("TryExec")
        && !installed(&unescape(program))
    {
        return None;
    }
    let name = unescape(keys.get("Name")?);
    let exec = unescape(keys.get("Exec")?);
    let command = expand(
        &exec,
        Fields {
            name: &name,
            ..Fields::default()
        },
    )
    .ok()?;
    let desktops = keys
        .get("DesktopNames")
        .map(|names| {
            names
                .split(';')
                .filter(|name| !name.is_empty() && !name.chars().any(char::is_control))
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    Some(Session {
        id: id.to_owned(),
        name,
        command,
        desktops,
    })
}

fn installed(program: &str) -> bool {
    let is_there = |path: &Path| path.is_file();
    if program.contains('/') {
        return is_there(Path::new(program));
    }
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| is_there(&dir.join(program))))
}

/// The `wayland-sessions` directories: the system's data directories, the one
/// that wins first.
pub fn directories(xdg_data_dirs: Option<&str>) -> Vec<PathBuf> {
    let mut directories: Vec<PathBuf> = Vec::new();
    for base in xdg_data_dirs.unwrap_or_default().split(':').chain([
        "/run/current-system/sw/share",
        "/usr/local/share",
        "/usr/share",
    ]) {
        let directory = Path::new(base).join("wayland-sessions");
        if Path::new(base).is_absolute() && !directories.contains(&directory) {
            directories.push(directory);
        }
    }
    directories
}

/// Every session of `directories`, `default` (or halfling) first and the rest
/// by name. A file masks those of the same name in later directories.
pub fn discover(directories: &[PathBuf], default: &str) -> Vec<Session> {
    let mut found: BTreeMap<String, Option<Session>> = BTreeMap::new();
    for directory in directories {
        let Ok(files) = std::fs::read_dir(directory) else {
            continue;
        };
        for file in files.flatten().take(1000) {
            let path = file.path();
            let Some(id) = path
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.strip_suffix(".desktop"))
            else {
                continue;
            };
            found.entry(id.to_owned()).or_insert_with(|| {
                let small = std::fs::metadata(&path)
                    .is_ok_and(|found| found.is_file() && found.len() <= LONGEST);
                let text = small.then(|| std::fs::read_to_string(&path).ok())??;
                parse(id, &text, installed)
            });
        }
    }
    let mut sessions: Vec<Session> = found.into_values().flatten().collect();
    sessions.sort_by_key(|session| {
        (
            session.id != default,
            session.id != HALFLING,
            session.name.to_lowercase(),
        )
    });
    sessions
}

/// The session to offer somebody who last chose `remembered`.
pub fn choose(sessions: &[Session], remembered: Option<&str>) -> usize {
    remembered
        .and_then(|id| sessions.iter().position(|session| session.id == id))
        // They are ordered with the default first.
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "[Desktop Entry]\nName=halfling\nExec=/nix/store/x/bin/halfling-session\n\
                        Type=Application\nDesktopNames=niri;\n[Other]\nName=no\nExec=no\n";

    #[test]
    fn a_session_file_gives_command_and_environment() {
        let session = parse("halfling", FILE, |_| true).unwrap();
        assert_eq!(session.command, ["/nix/store/x/bin/halfling-session"]);
        assert_eq!(
            session.environment(),
            [
                "XDG_SESSION_TYPE=wayland",
                "XDG_CURRENT_DESKTOP=niri",
                "XDG_SESSION_DESKTOP=halfling"
            ]
        );
        assert_eq!(session.shell_command(), "/nix/store/x/bin/halfling-session");
    }

    #[test]
    fn nothing_in_a_command_is_left_to_the_shell() {
        let text = "[Desktop Entry]\nName=x\nExec=run \"a b\" \"it's\" \"$(rm)\" %U\n";
        let session = parse("x", text, |_| true).unwrap();
        assert_eq!(session.shell_command(), r"run 'a b' 'it'\''s' '$(rm)'");
        assert_eq!(session.environment()[1], "XDG_CURRENT_DESKTOP=x");
    }

    #[test]
    fn hidden_broken_and_missing_sessions_are_left_out() {
        for text in [
            "",
            "[Desktop Entry]\nName=x\n",
            "[Desktop Entry]\nExec=x\n",
            "[Desktop Entry]\nName=x\nExec=x\nHidden=true\n",
            "[Desktop Entry]\nName=x\nExec=x\nNoDisplay=true\n",
            "[Desktop Entry]\nName=x\nExec=\"x\n",
            "[Desktop Entry]\nName=x\nExec=x\nTryExec=gone\n",
        ] {
            assert_eq!(parse("x", text, |_| false), None, "{text:?}");
        }
    }

    #[test]
    fn earlier_directories_win_and_the_default_comes_first() {
        let root = std::env::temp_dir().join(format!("halfling-sessions-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (a, b) = (root.join("a"), root.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let file = |dir: &Path, id: &str, extra: &str| {
            let text = format!("[Desktop Entry]\nName={id}\nExec={id}\n{extra}");
            std::fs::write(dir.join(format!("{id}.desktop")), text).unwrap();
        };
        file(&a, "masked", "Hidden=true\n");
        file(&b, "masked", "");
        file(&b, "halfling", "");
        file(&b, "aaa", "");
        file(&b, "niri", "");
        std::fs::write(b.join("notes.txt"), "no").unwrap();
        std::fs::write(b.join("junk.desktop"), [0xff, 0x00]).unwrap();

        let ids = |default| -> Vec<String> {
            discover(&[a.clone(), b.clone()], default)
                .into_iter()
                .map(|session| session.id)
                .collect()
        };
        assert_eq!(ids(""), ["halfling", "aaa", "niri"]);
        assert_eq!(ids("niri"), ["niri", "halfling", "aaa"]);
        let sessions = discover(std::slice::from_ref(&b), "");
        assert_eq!(choose(&sessions, Some("niri")), 3);
        assert_eq!(choose(&sessions, Some("gone")), 0);
        assert_eq!(choose(&sessions, None), 0);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_system_directories_are_searched_once() {
        let found = directories(Some("/x:relative:/usr/share"));
        assert_eq!(
            found,
            [
                "/x/wayland-sessions",
                "/usr/share/wayland-sessions",
                "/run/current-system/sw/share/wayland-sessions",
                "/usr/local/share/wayland-sessions",
            ]
            .map(PathBuf::from)
        );
    }
}
