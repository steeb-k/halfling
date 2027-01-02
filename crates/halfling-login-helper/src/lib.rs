//! The few login screen settings that the settings application may have
//! written into the system's config file by an administrator.
//!
//! The program in `main.rs` runs as root through `pkexec`, so everything here
//! is an allowlist. It takes four settings by name, checks each value, and
//! writes them into `/etc/halfling/config.toml` and nowhere else. It never
//! reads the environment, a path or TOML from its caller.

use std::fmt;
use std::fs;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use halfling_config::edit::{self, Edit, Scalar};
use halfling_config::{Paths, SYSTEM_CONFIG};

/// The most settings one call may carry: one each.
const MOST: usize = 4;
/// The longest session name taken.
const LONGEST_SESSION: usize = 64;

/// One setting of the login screen, with a value that has been checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Setting {
    /// `greeter.show_user_list`
    ShowUserList(bool),
    /// `greeter.default_session`; empty is halfling.
    DefaultSession(String),
    /// `greeter.show_logo`
    ShowLogo(bool),
    /// `wallpaper.use_on_login`
    WallpaperOnLogin(bool),
}

/// Why an argument was not taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused(pub String);

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refused {}

fn refuse<T>(text: impl Into<String>) -> Result<T, Refused> {
    Err(Refused(text.into()))
}

fn boolean(value: &str) -> Result<bool, Refused> {
    match value {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => refuse("a switch is true or false"),
    }
}

/// A session is named as its `.desktop` file is, without the ending: letters,
/// digits and `._+-`, and no dot first. Empty stands for halfling.
fn session(value: &str) -> Result<String, Refused> {
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+' | '-');
    if value.len() > LONGEST_SESSION || !value.chars().all(plain) || value.starts_with('.') {
        return refuse("that is not the name of a session");
    }
    Ok(value.to_owned())
}

impl Setting {
    /// The name this setting goes by in an argument.
    pub fn name(&self) -> &'static str {
        match self {
            Self::ShowUserList(_) => "show_user_list",
            Self::DefaultSession(_) => "default_session",
            Self::ShowLogo(_) => "show_logo",
            Self::WallpaperOnLogin(_) => "wallpaper_on_login",
        }
    }

    /// The argument that carries it: `name=value`.
    pub fn argument(&self) -> String {
        let value = match self {
            Self::ShowUserList(on) | Self::ShowLogo(on) | Self::WallpaperOnLogin(on) => {
                on.to_string()
            }
            Self::DefaultSession(id) => id.clone(),
        };
        format!("{}={value}", self.name())
    }

    /// Takes one argument, or refuses it.
    pub fn parse(argument: &str) -> Result<Self, Refused> {
        let Some((name, value)) = argument.split_once('=') else {
            return refuse("an argument is name=value");
        };
        Ok(match name {
            "show_user_list" => Self::ShowUserList(boolean(value)?),
            "default_session" => Self::DefaultSession(session(value)?),
            "show_logo" => Self::ShowLogo(boolean(value)?),
            "wallpaper_on_login" => Self::WallpaperOnLogin(boolean(value)?),
            _ => return refuse("that setting cannot be changed here"),
        })
    }

    /// The same change as an edit of the config file.
    pub fn edit(&self) -> Edit {
        match self {
            Self::ShowUserList(on) => Edit::set(["greeter", "show_user_list"], Scalar::Bool(*on)),
            Self::DefaultSession(id) => {
                Edit::set(["greeter", "default_session"], Scalar::Text(id.clone()))
            }
            Self::ShowLogo(on) => Edit::set(["greeter", "show_logo"], Scalar::Bool(*on)),
            Self::WallpaperOnLogin(on) => {
                Edit::set(["wallpaper", "use_on_login"], Scalar::Bool(*on))
            }
        }
    }
}

/// Takes all the arguments, or refuses the lot: no more than one of each
/// setting, and not more than [`MOST`].
pub fn parse_all<S: AsRef<str>>(arguments: &[S]) -> Result<Vec<Setting>, Refused> {
    if arguments.len() > MOST {
        return refuse("too many arguments");
    }
    let mut settings: Vec<Setting> = Vec::new();
    for argument in arguments {
        let setting = Setting::parse(argument.as_ref())?;
        if settings.iter().any(|other| other.name() == setting.name()) {
            return refuse("a setting is given twice");
        }
        settings.push(setting);
    }
    Ok(settings)
}

/// The file that is changed, as it is named in this program and nowhere else.
pub fn system_file() -> PathBuf {
    PathBuf::from(SYSTEM_CONFIG)
}

/// Writes `settings` into `file`, which is the system's file. Nothing else in
/// it changes. A file that Nix made is refused; a missing file is made
/// readable by everyone, as it has to be for the login screen.
pub fn write(file: &Path, settings: &[Setting]) -> Result<(), String> {
    if settings.is_empty() {
        return Ok(());
    }
    let real = fs::canonicalize(file).ok();
    if real
        .as_ref()
        .is_some_and(|real| real.starts_with("/nix/store"))
    {
        return Err("the file is made by the system's configuration".into());
    }
    if real.is_none() {
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent).map_err(|error| format!("{}: {error}", parent.display()))?;
        }
        // `create_new` does not follow a link that is in the way.
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o644)
            .open(file)
            .map_err(|error| format!("{}: {error}", file.display()))?;
    }
    let paths = Paths {
        // Nothing else takes part in what the result means.
        system: PathBuf::new(),
        user: Some(file.to_owned()),
        style: None,
        niri: None,
        state: None,
    };
    let edits: Vec<Edit> = settings.iter().map(Setting::edit).collect();
    edit::apply(&paths, &edits)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("halfling-helper-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_four_settings_are_taken() {
        let all = parse_all(&[
            "show_user_list=false",
            "default_session=sway",
            "show_logo=true",
            "wallpaper_on_login=false",
        ])
        .unwrap();
        assert_eq!(all.len(), 4);
        assert_eq!(
            Setting::parse("default_session=").unwrap(),
            Setting::DefaultSession(String::new())
        );
        for setting in all {
            assert_eq!(Setting::parse(&setting.argument()).unwrap(), setting);
        }
        assert_eq!(parse_all::<&str>(&[]).unwrap(), vec![]);
    }

    #[test]
    fn anything_else_is_refused() {
        let long = format!("default_session={}", "a".repeat(65));
        for hostile in [
            "",
            "=",
            "show_logo",
            "show_logo=yes",
            "show_logo=True",
            "show_logo= true",
            "show_logo=true\n",
            "show_logo==true",
            "Show_Logo=true",
            "greeter.show_logo=true",
            "bar.clock.format=x",
            "appearance.color_scheme=dark",
            "system=/etc/shadow",
            "--config=/etc/passwd",
            "../etc/passwd",
            "default_session=../../etc/passwd",
            "default_session=a/b",
            "default_session=.hidden",
            "default_session=..",
            "default_session=a b",
            "default_session=a\"b",
            "default_session=a\nb = 1",
            "default_session=a\0b",
            "default_session=\u{e9}cole",
            long.as_str(),
            "wallpaper_on_login=1",
        ] {
            assert!(Setting::parse(hostile).is_err(), "{hostile:?}");
        }
        assert!(parse_all(&["show_logo=true", "show_logo=false"]).is_err());
        assert!(parse_all(&["show_logo=true"; 5]).is_err());
        assert!(parse_all(&["show_logo=true", "oops"]).is_err());
    }

    #[test]
    fn a_session_name_of_the_longest_length_is_taken() {
        let name = "a".repeat(64);
        assert!(Setting::parse(&format!("default_session={name}")).is_ok());
    }

    #[test]
    fn only_the_named_keys_change_and_the_rest_stays() {
        let dir = scratch("write");
        let file = dir.join("config.toml");
        fs::write(
            &file,
            "# mine\n[bar]\nposition = \"top\"\n[greeter]\nshow_logo = true\n",
        )
        .unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
        write(
            &file,
            &[
                Setting::ShowLogo(false),
                Setting::DefaultSession("sway".into()),
            ],
        )
        .unwrap();
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.starts_with("# mine\n"), "{text}");
        assert!(text.contains("position = \"top\""), "{text}");
        assert!(text.contains("show_logo = false"), "{text}");
        assert!(text.contains("default_session = \"sway\""), "{text}");
        let mode = fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o640);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_missing_file_is_made_readable_by_everyone() {
        let dir = scratch("new");
        let file = dir.join("etc/halfling/config.toml");
        write(&file, &[Setting::ShowUserList(false)]).unwrap();
        assert!(
            fs::read_to_string(&file)
                .unwrap()
                .contains("show_user_list = false")
        );
        let mode = fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode & 0o044, 0o044);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_file_with_a_mistake_in_it_is_left_alone() {
        let dir = scratch("broken");
        let file = dir.join("config.toml");
        fs::write(&file, "[greeter\n").unwrap();
        assert!(write(&file, &[Setting::ShowLogo(false)]).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "[greeter\n");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_dangling_link_is_not_followed() {
        let dir = scratch("link");
        let file = dir.join("config.toml");
        let elsewhere = dir.join("elsewhere");
        std::os::unix::fs::symlink(&elsewhere, &file).unwrap();
        assert!(write(&file, &[Setting::ShowLogo(false)]).is_err());
        assert!(!elsewhere.exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_file_is_the_systems_and_no_other() {
        assert_eq!(system_file(), PathBuf::from("/etc/halfling/config.toml"));
    }
}
