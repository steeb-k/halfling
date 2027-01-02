//! Changes the login shell of the person who ran `pkexec` to fish, under the
//! polkit action `org.halfling.settings.shell`.
//!
//! Runs as root, so it takes nothing from its caller: no argument, no name, no
//! path. The account is the one `pkexec` names in `PKEXEC_UID`, and fish is
//! what this program finds itself, in `/etc/shells`.

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The lowest and the highest uid of an ordinary account, as `useradd` hands
/// them out (`UID_MIN`, and below `nobody`'s 65534).
const FIRST_UID: u32 = 1000;
const LAST_UID: u32 = 60000;

/// Where the files and the program are. `Places::system()` for real use.
pub struct Places {
    pub passwd: PathBuf,
    pub shells: PathBuf,
    /// Where `usermod` may be, in order.
    pub usermod: Vec<PathBuf>,
    /// Who must own the fish that is chosen: root.
    pub owner: u32,
}

impl Places {
    pub fn system() -> Self {
        Self {
            passwd: "/etc/passwd".into(),
            shells: "/etc/shells".into(),
            usermod: ["/usr/bin", "/usr/sbin", "/sbin", "/bin"]
                .map(|dir| Path::new(dir).join("usermod"))
                .into(),
            owner: 0,
        }
    }
}

/// What came of a call.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The account's login shell is fish already; nothing was run.
    Already,
    /// The account got this shell.
    Changed { name: String, shell: String },
}

/// The uid as `pkexec` sets it: digits only.
fn parse_uid(text: Option<&str>) -> Result<u32, String> {
    let text = text.ok_or("not started by pkexec")?;
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return Err("not started by pkexec".into());
    }
    text.parse().map_err(|_| "not started by pkexec".into())
}

/// An account name as `useradd` takes it, and nothing that could be an option.
fn plain_name(name: &str) -> bool {
    name.chars()
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
        && name.len() <= 32
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-' | '.'))
}

/// The entries of `/etc/shells`: absolute paths, without comments.
fn listed(text: &str) -> Vec<&str> {
    text.lines()
        .map(str::trim)
        .filter(|line| line.starts_with('/') && !line.contains(char::is_whitespace))
        .collect()
}

/// The entry of `/etc/shells` that is a fish we can trust: a program of that
/// name that exists, that anybody can run, that only `owner` can change.
fn find_fish(shells: &[&str], owner: u32) -> Option<String> {
    shells.iter().find_map(|entry| {
        let path = Path::new(entry);
        if path.file_name()? != "fish" {
            return None;
        }
        // What the entry points to: a link in `/bin` is usual.
        let found = fs::metadata(path).ok()?;
        let mode = found.permissions().mode();
        let safe =
            found.is_file() && mode & 0o111 != 0 && mode & 0o022 == 0 && found.uid() == owner;
        safe.then(|| (*entry).to_owned())
    })
}

/// Makes fish the login shell of the account `pkexec_uid` (the value of
/// `PKEXEC_UID`), or says why not. `arguments` must be empty.
pub fn run(
    pkexec_uid: Option<&str>,
    arguments: &[String],
    places: &Places,
) -> Result<Outcome, String> {
    run_with(pkexec_uid, arguments, places, |usermod, fish, name| {
        Command::new(usermod)
            .env_clear()
            .args(["-s", fish, name])
            .stdin(Stdio::null())
            .status()
            .map_err(|error| format!("{}: {error}", usermod.display()))
            .and_then(|status| {
                status
                    .success()
                    .then_some(())
                    .ok_or_else(|| format!("usermod failed: {status}"))
            })
    })
}

/// What is to be done for an account.
enum Decision {
    Already,
    Switch {
        name: String,
        fish: String,
        usermod: PathBuf,
    },
}

/// The account with this uid, as (name, shell): exactly one is taken.
fn account(uid: u32, passwd: &str) -> Result<(String, String), String> {
    let mut mine = passwd.lines().filter_map(|line| {
        let fields: Vec<&str> = line.split(':').collect();
        (fields.len() == 7 && fields[2].parse::<u32>().ok() == Some(uid))
            .then(|| (fields[0].to_owned(), fields[6].to_owned()))
    });
    let found = mine.next().ok_or("no such account")?;
    if mine.next().is_some() {
        return Err("more than one account has that uid".into());
    }
    Ok(found)
}

fn decide(uid: u32, places: &Places) -> Result<Decision, String> {
    if !(FIRST_UID..LAST_UID).contains(&uid) {
        return Err("only an ordinary account can change its shell here".into());
    }
    let passwd = fs::read_to_string(&places.passwd)
        .map_err(|error| format!("{}: {error}", places.passwd.display()))?;
    let (name, current) = account(uid, &passwd)?;
    if !plain_name(&name) {
        return Err("that account's name is not one to hand to usermod".into());
    }

    let shells = fs::read_to_string(&places.shells)
        .map_err(|error| format!("{}: {error}", places.shells.display()))?;
    let shells = listed(&shells);
    // As `chsh` has it: an account whose shell is not a listed one, like
    // `nologin`, was shut out by somebody and is not to be let back in.
    if !shells.contains(&current.as_str()) {
        return Err("the account's shell is not one that /etc/shells lists".into());
    }
    if is_fish(&current) {
        return Ok(Decision::Already);
    }
    let fish = find_fish(&shells, places.owner).ok_or("no fish is installed and listed")?;
    let usermod = places
        .usermod
        .iter()
        .find(|path| path.is_absolute() && path.is_file())
        .ok_or("usermod is not installed")?
        .clone();
    Ok(Decision::Switch {
        name,
        fish,
        usermod,
    })
}

fn is_fish(shell: &str) -> bool {
    Path::new(shell)
        .file_name()
        .is_some_and(|name| name == "fish")
}

/// The login shell of the account with this uid, as the file names it.
pub fn login_shell(uid: u32, places: &Places) -> Option<String> {
    let passwd = fs::read_to_string(&places.passwd).ok()?;
    account(uid, &passwd).ok().map(|(_, shell)| shell)
}

/// Whether [`run`] would change this account's shell now: for the settings
/// application to know whether to offer it.
pub fn can_switch(uid: u32, places: &Places) -> bool {
    matches!(decide(uid, places), Ok(Decision::Switch { .. }))
}

/// [`run`], with the command that changes the shell given: its program, the
/// shell and the account name.
pub fn run_with(
    pkexec_uid: Option<&str>,
    arguments: &[String],
    places: &Places,
    change: impl FnOnce(&Path, &str, &str) -> Result<(), String>,
) -> Result<Outcome, String> {
    if !arguments.is_empty() {
        return Err("takes no arguments".into());
    }
    match decide(parse_uid(pkexec_uid)?, places)? {
        Decision::Already => Ok(Outcome::Already),
        Decision::Switch {
            name,
            fish,
            usermod,
        } => {
            change(&usermod, &fish, &name)?;
            Ok(Outcome::Changed { name, shell: fish })
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    struct Scene {
        dir: PathBuf,
        places: Places,
    }

    fn me() -> u32 {
        fs::metadata("/proc/self").unwrap().uid()
    }

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("halfling-shell-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn program(path: &Path, mode: u32) {
        fs::write(path, "#!/bin/sh\n").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    /// A machine with bash and fish, and Alice (bash), Bob (nologin), Carol
    /// (fish), root, a system account and a few that are not to be touched.
    fn scene(name: &str) -> Scene {
        let dir = scratch(name);
        let fish = dir.join("fish");
        let bash = dir.join("bash");
        program(&fish, 0o755);
        program(&bash, 0o755);
        program(&dir.join("usermod"), 0o755);
        fs::write(
            dir.join("shells"),
            format!(
                "# comment\n/bin/nonexistent/fish\n{}\n{}\n",
                bash.display(),
                fish.display()
            ),
        )
        .unwrap();
        fs::write(
            dir.join("passwd"),
            format!(
                "root:x:0:0:root:/root:{bash}\n\
                 daemon:x:1:1::/:{bash}\n\
                 alice:x:1000:1000:Alice,,,:/home/alice:{bash}\n\
                 bob:x:1001:1001::/home/bob:/usr/bin/nologin\n\
                 carol:x:1002:1002::/home/carol:{fish}\n\
                 Bad-Name:x:1003:1003::/home/x:{bash}\n\
                 -x:x:1004:1004::/home/x:{bash}\n\
                 twin:x:1005:1005::/h:{bash}\n\
                 twin2:x:1005:1005::/h:{bash}\n\
                 nobody:x:65534:65534::/:{bash}\n",
                bash = bash.display(),
                fish = fish.display()
            ),
        )
        .unwrap();
        let places = Places {
            passwd: dir.join("passwd"),
            shells: dir.join("shells"),
            usermod: vec!["relative/usermod".into(), dir.join("usermod")],
            owner: me(),
        };
        Scene { dir, places }
    }

    fn with(places: &Places, owner: u32) -> Places {
        Places {
            passwd: places.passwd.clone(),
            shells: places.shells.clone(),
            usermod: places.usermod.clone(),
            owner,
        }
    }

    type Attempt = (Result<Outcome, String>, Vec<String>);

    /// The result, and what the stand-in for usermod was asked, if it ran.
    fn attempt(uid: Option<&str>, args: &[&str], places: &Places) -> Attempt {
        let calls = RefCell::new(Vec::new());
        let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        let result = run_with(uid, &args, places, |program, shell, name| {
            calls
                .borrow_mut()
                .push(format!("{} -s {shell} {name}", program.display()));
            Ok(())
        });
        (result, calls.into_inner())
    }

    #[test]
    fn the_caller_gets_fish() {
        let s = scene("ok");
        let (result, calls) = attempt(Some("1000"), &[], &s.places);
        let fish = s.dir.join("fish").display().to_string();
        assert_eq!(
            result,
            Ok(Outcome::Changed {
                name: "alice".into(),
                shell: fish.clone()
            })
        );
        // The absolute program that exists, and the listed shell.
        assert_eq!(
            calls,
            [format!("{}/usermod -s {fish} alice", s.dir.display())]
        );
    }

    #[test]
    fn fish_already_is_not_run_again() {
        let s = scene("already");
        let (result, calls) = attempt(Some("1002"), &[], &s.places);
        assert_eq!(result, Ok(Outcome::Already));
        assert!(calls.is_empty());
    }

    #[test]
    fn every_refusal_runs_nothing() {
        let s = scene("refuse");
        let cases: &[(Option<&str>, &[&str])] = &[
            // Not from pkexec, or not a number.
            (None, &[]),
            (Some(""), &[]),
            (Some("alice"), &[]),
            (Some("+1000"), &[]),
            (Some("-1"), &[]),
            (Some("1000 "), &[]),
            (Some("1000\n0"), &[]),
            (Some("99999999999999999999"), &[]),
            // Root, system accounts, the top.
            (Some("0"), &[]),
            (Some("1"), &[]),
            (Some("999"), &[]),
            (Some("60000"), &[]),
            (Some("65534"), &[]),
            // No such account; two with one uid.
            (Some("4242"), &[]),
            (Some("1005"), &[]),
            // A name not for usermod.
            (Some("1003"), &[]),
            (Some("1004"), &[]),
            // A shell that shut the account out.
            (Some("1001"), &[]),
            // Anything handed in.
            (Some("1000"), &["/bin/sh"]),
            (Some("1000"), &["alice"]),
            (Some("1000"), &[""]),
        ];
        for (uid, args) in cases {
            let (result, calls) = attempt(*uid, args, &s.places);
            assert!(result.is_err(), "{uid:?} {args:?}: {result:?}");
            assert!(calls.is_empty(), "{uid:?} {args:?}");
        }
    }

    #[test]
    fn a_fish_that_cannot_be_trusted_is_not_taken() {
        let s = scene("untrusted");
        let fish = s.dir.join("fish");
        let alice = Some("1000");
        // Anybody can change it.
        fs::set_permissions(&fish, fs::Permissions::from_mode(0o777)).unwrap();
        assert!(attempt(alice, &[], &s.places).0.is_err());
        // Nobody can run it.
        fs::set_permissions(&fish, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(attempt(alice, &[], &s.places).0.is_err());
        // Somebody else owns it.
        fs::set_permissions(&fish, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(attempt(alice, &[], &with(&s.places, me() + 1)).0.is_err());
        // A folder of that name.
        fs::remove_file(&fish).unwrap();
        fs::create_dir(&fish).unwrap();
        assert!(attempt(alice, &[], &s.places).0.is_err());
        // Gone.
        fs::remove_dir(&fish).unwrap();
        assert!(attempt(alice, &[], &s.places).0.is_err());
    }

    #[test]
    fn only_a_program_called_fish_in_the_list_is_taken() {
        let s = scene("names");
        // The list names no fish; one exists, but is not listed.
        let fish = s.dir.join("fish").display().to_string();
        let bash = s.dir.join("bash").display().to_string();
        let shells = fs::read_to_string(&s.places.shells)
            .unwrap()
            .replace(&fish, &bash);
        fs::write(&s.places.shells, shells).unwrap();
        assert!(attempt(Some("1000"), &[], &s.places).0.is_err());
        // Programs with a name like fish's are not fish.
        let fishy = s.dir.join("fishy");
        program(&fishy, 0o755);
        let mut text = fs::read_to_string(&s.places.shells).unwrap();
        text.push_str(&format!("{}\nfish\n", fishy.display()));
        fs::write(&s.places.shells, text).unwrap();
        assert!(attempt(Some("1000"), &[], &s.places).0.is_err());
    }

    #[test]
    fn without_usermod_or_a_readable_file_nothing_is_run() {
        let s = scene("missing");
        let none = Places {
            usermod: vec![s.dir.join("nowhere")],
            ..with(&s.places, me())
        };
        assert!(attempt(Some("1000"), &[], &none).0.is_err());
        fs::remove_file(&s.places.shells).unwrap();
        let (result, calls) = attempt(Some("1000"), &[], &s.places);
        assert!(result.is_err() && calls.is_empty());
        fs::remove_file(&s.places.passwd).unwrap();
        assert!(attempt(Some("1000"), &[], &s.places).0.is_err());
    }

    #[test]
    fn a_failing_usermod_is_an_error() {
        let s = scene("fails");
        let result = run_with(Some("1000"), &[], &s.places, |_, _, _| Err("no".into()));
        assert_eq!(result, Err("no".into()));
    }

    #[test]
    fn the_real_command_runs_with_nothing_of_the_environment() {
        let s = scene("command");
        let log = s.dir.join("log");
        fs::write(
            s.dir.join("usermod"),
            format!(
                "#!/bin/sh\nprintf '%s|' \"$@\" > {log}\nexport -p >> {log}\n",
                log = log.display()
            ),
        )
        .unwrap();
        let result = run(Some("1000"), &[], &s.places);
        assert!(matches!(result, Ok(Outcome::Changed { .. })), "{result:?}");
        let text = fs::read_to_string(&log).unwrap();
        let fish = s.dir.join("fish").display().to_string();
        assert!(text.starts_with(&format!("-s|{fish}|alice|")), "{text}");
        assert!(!text.contains("HOME="), "{text}");
        assert!(!text.contains("PATH=\"/"), "{text}");
    }

    #[test]
    fn the_settings_know_the_shell_and_whether_it_can_change() {
        let s = scene("offer");
        let bash = s.dir.join("bash").display().to_string();
        assert_eq!(login_shell(1000, &s.places), Some(bash));
        assert_eq!(login_shell(4242, &s.places), None);
        // Bash: can. Fish: nothing to do. nologin, root, unknown: no.
        assert!(can_switch(1000, &s.places));
        for uid in [1002, 1001, 0, 999, 4242, 1005] {
            assert!(!can_switch(uid, &s.places), "{uid}");
        }
        // No fish that can be trusted.
        assert!(!can_switch(1000, &with(&s.places, me() + 1)));
    }

    #[test]
    fn the_real_places_are_the_systems() {
        let real = Places::system();
        assert_eq!(real.passwd, Path::new("/etc/passwd"));
        assert_eq!(real.shells, Path::new("/etc/shells"));
        assert_eq!(real.owner, 0);
        assert!(real.usermod.iter().all(|p| p.is_absolute()));
    }
}
