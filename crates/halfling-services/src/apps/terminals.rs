//! The terminal emulators that are installed, and what the launcher puts in
//! front of a program to run it in one.

use super::{App, exec};

/// A terminal emulator a program can be run in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Terminal {
    /// What it is called.
    pub name: String,
    /// What `launcher.terminal` says for it: the program, and what introduces
    /// a command to run when it needs one. The program to run is appended.
    pub command: String,
}

/// What introduces the command for the terminals that are well known and do
/// not say so in their desktop entry. An empty text is for those that take
/// the command as it is.
const KNOWN: &[(&str, &str)] = &[
    ("alacritty", "-e"),
    ("blackbox", "--"),
    ("cool-retro-term", "-e"),
    ("foot", ""),
    ("footclient", ""),
    ("ghostty", "-e"),
    ("gnome-terminal", "--"),
    ("kgx", "--"),
    ("kitty", ""),
    ("konsole", "-e"),
    ("lxterminal", "-e"),
    ("ptyxis", "--"),
    ("sakura", "-x"),
    ("st", "-e"),
    ("terminator", "-x"),
    ("terminology", "-e"),
    ("tilix", "-e"),
    ("urxvt", "-e"),
    ("wezterm", "start --"),
    ("xfce4-terminal", "-x"),
    ("xterm", "-e"),
];

/// The program an entry's `Exec` runs, as written there.
fn program(line: &str) -> Option<String> {
    exec::split(line).ok()?.into_iter().next()
}

/// What goes between the program and the command to run in it. A terminal's
/// own desktop entry comes first, then what is known of the common ones, and
/// `-e` for all others.
fn introducer(app: &App, program: &str) -> String {
    if let Some(said) = &app.terminal_arg_exec {
        return said.trim().to_owned();
    }
    let name = program.rsplit('/').next().unwrap_or(program);
    KNOWN
        .iter()
        .find(|(known, _)| *known == name)
        .map_or("-e", |(_, argument)| argument)
        .to_owned()
}

/// The terminal emulators among `apps`, in the order given.
pub fn installed(apps: &[App]) -> Vec<Terminal> {
    apps.iter()
        .filter(|app| app.categories.iter().any(|c| c == "TerminalEmulator"))
        .filter_map(|app| {
            let program = program(app.exec.as_deref()?)?;
            let introducer = introducer(app, &program);
            let command = if introducer.is_empty() {
                program
            } else {
                format!("{program} {introducer}")
            };
            Some(Terminal {
                name: app.name.clone(),
                command,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, exec: &str, more: &[&str], arg: Option<&str>) -> App {
        App {
            name: name.into(),
            exec: Some(exec.into()),
            categories: more.iter().map(|c| (*c).to_owned()).collect(),
            terminal_arg_exec: arg.map(str::to_owned),
            ..App::default()
        }
    }

    #[test]
    fn terminals_are_found_by_their_category_and_told_how_to_run_a_program() {
        let apps = [
            entry("Files", "files %U", &["System", "FileManager"], None),
            entry("Kitty", "kitty", &["System", "TerminalEmulator"], None),
            entry(
                "GNOME Terminal",
                "gnome-terminal",
                &["TerminalEmulator"],
                None,
            ),
            entry("Mine", "/opt/my/mine %F", &["TerminalEmulator"], None),
            entry("Said", "said", &["TerminalEmulator"], Some("--run")),
            entry("Term", "wezterm", &["TerminalEmulator"], None),
        ];
        let found: Vec<(String, String)> = installed(&apps)
            .into_iter()
            .map(|t| (t.name, t.command))
            .collect();
        assert_eq!(
            found,
            [
                ("Kitty".to_owned(), "kitty".to_owned()),
                ("GNOME Terminal".into(), "gnome-terminal --".into()),
                ("Mine".into(), "/opt/my/mine -e".into()),
                ("Said".into(), "said --run".into()),
                ("Term".into(), "wezterm start --".into()),
            ]
        );
    }
}
