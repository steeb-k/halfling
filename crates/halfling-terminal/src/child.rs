//! What a tab runs, and with what environment. No GTK.
//!
//! The rule: `[terminal] command` if it says anything, else fish if it is
//! installed, else the shell in the user's passwd entry, never `$SHELL` as
//! halfling happens to have it. The login shell stays the user's; only what the
//! terminal starts is fish. It is
//! started as an interactive shell, not a login one, as most Linux terminals
//! do, in the home directory.

use std::ffi::{OsStr, OsString};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

/// What is run when the passwd entry names nothing usable.
pub const FALLBACK: &str = "/bin/sh";

#[derive(Debug, Clone)]
pub struct Account {
    pub name: String,
    pub home: PathBuf,
    pub shell: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    pub argv: Vec<String>,
    /// Said in the terminal, when this is not what was asked for.
    pub notice: Option<String>,
}

pub fn runnable(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|found| found.is_file() && found.permissions().mode() & 0o111 != 0)
}

/// Where fish is looked for besides `$PATH`, which a session started from a
/// service may have little of.
const FISH_DIRECTORIES: &[&str] = &[
    "/run/current-system/sw/bin",
    "/usr/local/bin",
    "/usr/bin",
    "/bin",
];

/// The fish to start: the first one that can be run, in `path` (a `$PATH`
/// value) and then in [`FISH_DIRECTORIES`].
pub fn find_fish(path: Option<&OsStr>, runnable: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let listed = path.into_iter().flat_map(std::env::split_paths);
    let known = FISH_DIRECTORIES.iter().map(PathBuf::from);
    listed
        .chain(known)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("fish"))
        .find(|candidate| runnable(candidate))
}

/// What to run: `command` if it says anything, else `fish`, else the
/// account's shell.
pub fn launch(
    command: &[String],
    fish: Option<&Path>,
    account: &Account,
    runnable: impl Fn(&Path) -> bool,
) -> Launch {
    if command.first().is_some_and(|program| !program.is_empty()) {
        return Launch {
            argv: command.to_vec(),
            notice: None,
        };
    }
    if let Some(fish) = fish
        .and_then(Path::to_str)
        .filter(|text| !text.contains('\0'))
    {
        return Launch {
            argv: vec![fish.to_owned()],
            notice: None,
        };
    }
    let shell = &account.shell;
    let text = shell.to_str().filter(|text| !text.contains('\0'));
    match text {
        Some(text) if shell.is_absolute() && runnable(shell) => Launch {
            argv: vec![text.to_owned()],
            notice: None,
        },
        _ => Launch {
            argv: vec![FALLBACK.to_owned()],
            // Not an account without a shell: that means the default.
            notice: (!shell.as_os_str().is_empty()).then(|| {
                format!(
                    "The login shell {:?} cannot be run; this is {FALLBACK}.",
                    shell.to_string_lossy()
                )
            }),
        },
    }
}

/// The home directory, or `/` if the entry's is not one.
pub fn home(account: &Account) -> PathBuf {
    if account.home.is_absolute() && account.home.is_dir() {
        account.home.clone()
    } else {
        "/".into()
    }
}

/// Variables that describe halfling's own service or another terminal.
const DROPPED: &[&str] = &[
    "NOTIFY_SOCKET",
    "LISTEN_PID",
    "LISTEN_FDS",
    "LISTEN_FDNAMES",
    "WATCHDOG_PID",
    "WATCHDOG_USEC",
    "INVOCATION_ID",
    "JOURNAL_STREAM",
    "SYSTEMD_EXEC_PID",
    "MANAGERPID",
    "MANAGERPIDFDID",
    "MEMORY_PRESSURE_WATCH",
    "MEMORY_PRESSURE_WRITE",
    "TERM",
    "TERMCAP",
    "COLORTERM",
    "TERM_PROGRAM",
    "TERM_PROGRAM_VERSION",
    "VTE_VERSION",
    "COLUMNS",
    "LINES",
    "SHLVL",
    "PWD",
    "OLDPWD",
    "WINDOWID",
    "XDG_ACTIVATION_TOKEN",
    "DESKTOP_STARTUP_ID",
    "_",
];

/// Lists that the package's wrapper adds store directories to.
const WRAPPED: &[&str] = &["XDG_DATA_DIRS", "GI_TYPELIB_PATH", "GIO_EXTRA_MODULES"];

fn wrapped(name: &str) -> bool {
    WRAPPED.contains(&name) || name == "GDK_PIXBUF_MODULE_FILE"
}

/// `NAME=value` lines for the child, from halfling-terminal's own environment:
/// the session's variables stay, halfling's and its wrapper's do not.
/// `session` is the session's environment as systemd has it, from before the
/// wrapper; without it, what looks like the wrapper's is left out.
/// `pixbuf` is the loader file the build was given.
pub fn environment(
    base: impl IntoIterator<Item = (OsString, OsString)>,
    session: Option<&[String]>,
    account: &Account,
    shell: &str,
    pixbuf: Option<&str>,
) -> Vec<String> {
    let mut environment: Vec<String> = base
        .into_iter()
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
        .filter(|(name, value)| {
            !name.starts_with("HALFLING_")
                && !DROPPED.contains(&name.as_str())
                && !["SHELL", "HOME", "USER", "LOGNAME"].contains(&name.as_str())
                && !(name == "GDK_PIXBUF_MODULE_FILE" && Some(value.as_str()) == pixbuf)
        })
        .filter_map(|(name, value)| {
            if !WRAPPED.contains(&name.as_str()) {
                return Some(format!("{name}={value}"));
            }
            let kept: Vec<_> = value
                .split(':')
                .filter(|entry| !entry.is_empty() && !entry.starts_with("/nix/store/"))
                .collect();
            (!kept.is_empty()).then(|| format!("{name}={}", kept.join(":")))
        })
        .collect();
    if let Some(session) = session {
        let own = |line: &str| line.split_once('=').is_some_and(|(name, _)| wrapped(name));
        environment.retain(|line| !own(line));
        environment.extend(session.iter().filter(|line| own(line)).cloned());
    }
    let home = home(account);
    for (name, value) in [
        ("SHELL", shell),
        ("HOME", home.to_str().unwrap_or("/")),
        ("USER", &account.name),
        ("LOGNAME", &account.name),
        ("TERM", "xterm-256color"),
        ("COLORTERM", "truecolor"),
    ] {
        if !value.contains('\0') {
            environment.push(format!("{name}={value}"));
        }
    }
    environment
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

    fn account(shell: &str) -> Account {
        Account {
            name: "ada".into(),
            home: std::env::temp_dir(),
            shell: shell.into(),
        }
    }

    #[test]
    fn the_shell_is_the_passwd_entrys() {
        let any = |_: &Path| true;
        assert_eq!(
            launch(&[], None, &account("/bin/zsh"), any).argv,
            ["/bin/zsh"]
        );
        let command = ["tmux".to_owned(), "a b; c".to_owned()];
        assert_eq!(
            launch(&command, None, &account("/bin/zsh"), any).argv,
            command
        );
        assert_eq!(
            launch(&[], None, &account(""), any),
            Launch {
                argv: vec![FALLBACK.into()],
                notice: None,
            }
        );
        for hostile in ["zsh", "../zsh", "/bin/a\0b", "-c"] {
            let launch = launch(&[], None, &account(hostile), any);
            assert_eq!(launch.argv, [FALLBACK], "{hostile:?}");
            assert!(launch.notice.is_some());
        }
        let gone = launch(&[], None, &account("/no/such/shell"), runnable);
        assert_eq!(gone.argv, [FALLBACK]);
        assert!(gone.notice.unwrap().contains("/no/such/shell"));
        // A directory is not a program.
        assert!(!runnable(Path::new("/tmp")));
        // Spaces and shell syntax in the entry are a file name, not a command.
        assert_eq!(
            launch(&[], None, &account("/bin/sh -c reboot"), any).argv,
            ["/bin/sh -c reboot"]
        );
    }

    #[test]
    fn fish_is_the_shell_when_there_is_one() {
        let any = |_: &Path| true;
        let fish = Path::new("/usr/bin/fish");
        let made = launch(&[], Some(fish), &account("/bin/zsh"), any);
        assert_eq!(made.argv, ["/usr/bin/fish"]);
        assert_eq!(made.notice, None);
        // A command of one's own, and the login shell without fish.
        let command = ["tmux".to_owned()];
        assert_eq!(
            launch(&command, Some(fish), &account("/bin/zsh"), any).argv,
            command
        );
        assert_eq!(
            launch(&[], None, &account("/bin/zsh"), any).argv,
            ["/bin/zsh"]
        );

        let only = |wanted: &'static str| move |path: &Path| path == Path::new(wanted);
        let path = OsStr::new("/nope:/opt/bin:relative");
        assert_eq!(
            find_fish(Some(path), only("/opt/bin/fish")),
            Some("/opt/bin/fish".into())
        );
        // Where a service's path has none of the system's.
        assert_eq!(
            find_fish(None, only("/run/current-system/sw/bin/fish")),
            Some("/run/current-system/sw/bin/fish".into())
        );
        assert_eq!(find_fish(Some(path), |_| false), None);
        // A relative directory is never a place to find a shell.
        assert_eq!(
            find_fish(Some(OsStr::new("relative")), only("relative/fish")),
            None
        );
    }

    #[test]
    fn a_hostile_home_falls_back() {
        for bad in ["", "relative", "/no/such/home"] {
            let account = Account {
                home: bad.into(),
                ..account("/bin/sh")
            };
            assert_eq!(home(&account), Path::new("/"), "{bad:?}");
        }
    }

    #[test]
    fn the_environment_is_the_sessions_and_not_halflings() {
        let base = [
            ("PATH", "/run/current-system/sw/bin"),
            ("WAYLAND_DISPLAY", "wayland-1"),
            ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/x"),
            ("NIRI_SOCKET", "/n"),
            ("SHELL", "/bin/bash"),
            ("HOME", "/elsewhere"),
            ("TERM", "linux"),
            ("HALFLING_LOG", "debug"),
            ("HALFLING_TERMINAL_SOCKET", "/s"),
            ("NOTIFY_SOCKET", "/run/x"),
            ("INVOCATION_ID", "1"),
            ("GDK_PIXBUF_MODULE_FILE", "/nix/store/built"),
            (
                "XDG_DATA_DIRS",
                "/nix/store/a/share:/run/current-system/sw/share",
            ),
            ("GI_TYPELIB_PATH", "/nix/store/b/lib"),
        ]
        .map(|(name, value)| (name.into(), value.into()));
        let made = environment(
            base.clone(),
            None,
            &account("/bin/zsh"),
            "/bin/zsh",
            Some("/nix/store/built"),
        );
        let home = format!("HOME={}", std::env::temp_dir().display());
        assert_eq!(
            made,
            [
                "PATH=/run/current-system/sw/bin",
                "WAYLAND_DISPLAY=wayland-1",
                "DBUS_SESSION_BUS_ADDRESS=unix:path=/x",
                "NIRI_SOCKET=/n",
                "XDG_DATA_DIRS=/run/current-system/sw/share",
                "SHELL=/bin/zsh",
                &home,
                "USER=ada",
                "LOGNAME=ada",
                "TERM=xterm-256color",
                "COLORTERM=truecolor",
            ]
        );

        // What the session itself has in these lists stays, store or not.
        let session = [
            "GIO_EXTRA_MODULES=/nix/store/gvfs/lib",
            "XDG_DATA_DIRS=/nix/store/desktops/share:/usr/share",
            "PATH=/not/taken",
            "HALFLING_LOG=debug",
        ]
        .map(str::to_owned);
        let made = environment(
            base,
            Some(&session),
            &account("/bin/zsh"),
            "/bin/zsh",
            Some("/nix/store/built"),
        );
        assert!(made.contains(&session[0]) && made.contains(&session[1]));
        assert!(!made.contains(&session[2]) && !made.contains(&session[3]));
        for gone in ["GI_TYPELIB_PATH=", "GDK_PIXBUF_MODULE_FILE="] {
            assert!(!made.iter().any(|line| line.starts_with(gone)), "{gone}");
        }
        let lists = made
            .iter()
            .filter(|line| line.starts_with("XDG_DATA_DIRS="));
        assert_eq!(lists.count(), 1);
    }

    /// The environment given to a program is the one it sees. A fixed `sh`,
    /// never the user's shell.
    #[test]
    fn a_child_sees_it() {
        let account = account("/bin/sh");
        let made = environment(
            [
                ("KEEP".into(), "a b".into()),
                ("HALFLING_X".into(), "1".into()),
            ],
            None,
            &account,
            "/bin/sh",
            None,
        );
        let output = Command::new("/bin/sh")
            .args([
                "-c",
                "printf '%s|%s|%s' \"$KEEP\" \"$TERM\" \"${HALFLING_X-unset}\"",
            ])
            .env_clear()
            .envs(made.iter().filter_map(|line| line.split_once('=')))
            .current_dir(home(&account))
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            "a b|xterm-256color|unset"
        );
    }
}
