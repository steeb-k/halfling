//! Starting an application: [`plan`] works out what is to happen and checks
//! that it can, and [`launch`] has it done. The doing is behind [`Spawner`]
//! and [`Activator`].

use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gio::prelude::*;
use glib::variant::{ObjectPath, Variant};

use super::exec::{self, Fields};
use super::{Action, App, Environment};

/// Starts a program that is not to be the shell's child.
pub trait Spawner {
    /// False if there is nothing to ask to start it.
    fn spawn(&self, command: Vec<String>) -> bool;
}

/// A D-Bus activatable application.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Activation {
    pub bus_name: String,
    pub object_path: String,
    /// The desktop action, if not the application itself.
    pub action: Option<String>,
    /// An xdg-activation token for the window the application is to bring
    /// forward, given to it as platform data.
    pub token: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActivationError {
    /// No answer in time. It may still be starting.
    NoAnswer,
    Failed(String),
}

pub type ActivationDone = Box<dyn FnOnce(Result<(), ActivationError>)>;

pub trait Activator {
    /// Does not block; `done` is called later.
    fn activate(&self, activation: &Activation, done: ActivationDone);
}

/// What launching an entry is to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    Spawn(Vec<String>),
    Activate {
        activation: Activation,
        /// The `Exec` line's command, for when activation fails.
        fallback: Result<Vec<String>, String>,
    },
}

fn executable(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

/// Where `program` is, as `exec` would find it: a path, taken from `directory`
/// if relative, or a name looked for in `path`.
pub fn find_program(program: &str, path: &[PathBuf], directory: Option<&Path>) -> Option<PathBuf> {
    if program.is_empty() {
        return None;
    }
    if program.contains('/') {
        let program = Path::new(program);
        let program = if program.is_absolute() {
            program.to_owned()
        } else {
            directory?.join(program)
        };
        return executable(&program).then_some(program);
    }
    path.iter()
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(program))
        .find(|candidate| executable(candidate))
}

fn resolve(
    program: &str,
    environment: &Environment,
    directory: Option<&Path>,
) -> Result<String, String> {
    find_program(program, &environment.path, directory)
        .and_then(|path| path.into_os_string().into_string().ok())
        .ok_or_else(|| format!("{program} is not installed or cannot be run"))
}

/// The command an `Exec` line comes to here: its program found, inside a
/// terminal if it wants one, and in its directory.
fn command(
    app: &App,
    line: &str,
    environment: &Environment,
    terminal: &str,
    token: Option<&str>,
) -> Result<Vec<String>, String> {
    let file = app.file.to_string_lossy();
    let fields = Fields {
        name: &app.name,
        icon: app.icon.as_deref(),
        file: &file,
    };
    let mut command = exec::expand(line, fields).map_err(|error| error.to_string())?;
    let directory = match app.directory.as_deref() {
        Some(directory)
            if !Path::new(directory).is_absolute() || !Path::new(directory).is_dir() =>
        {
            return Err(format!("its folder {directory} does not exist"));
        }
        directory => directory,
    };
    command[0] = resolve(&command[0], environment, directory.map(Path::new))?;
    if app.terminal {
        let mut wrapped = exec::split(terminal)
            .and_then(|words| exec::check(&words).map(|()| words))
            .map_err(|error| format!("the terminal setting: {error}"))?;
        wrapped[0] = resolve(&wrapped[0], environment, None)
            .map_err(|error| format!("the terminal {error}"))?;
        wrapped.append(&mut command);
        command = wrapped;
    }
    if let Some(directory) = directory {
        // niri starts programs where it is itself. `env` changes there first,
        // taking no part of the command for anything but what it is, as long as
        // the program's name has no "=".
        if command[0].contains('=') {
            return Err("its program's path has a \"=\" in it".into());
        }
        let mut wrapped = vec![
            resolve("env", environment, None)?,
            format!("--chdir={directory}"),
        ];
        wrapped.append(&mut command);
        command = wrapped;
    }
    // Without `env` the program is still started, only not told.
    let env = resolve("env", environment, None).ok();
    Ok(with_token(command, env, token))
}

/// A token is text without control characters; anything else is not passed on.
pub fn usable_token(token: Option<&str>) -> Option<&str> {
    token.filter(|token| !token.is_empty() && token.chars().all(|c| !c.is_control()))
}

/// The environment that tells a program which activation it was started for:
/// `XDG_ACTIVATION_TOKEN` for toolkits after xdg-activation and
/// `DESKTOP_STARTUP_ID` for older ones.
pub fn token_environment(token: &str) -> [String; 2] {
    [
        format!("XDG_ACTIVATION_TOKEN={token}"),
        format!("DESKTOP_STARTUP_ID={token}"),
    ]
}

/// `command` started through `env` (the path of it, if it was found) with the
/// token in its environment. niri's spawn has no environment of its own.
fn with_token(command: Vec<String>, env: Option<String>, token: Option<&str>) -> Vec<String> {
    let (Some(env), Some(token)) = (env, usable_token(token)) else {
        return command;
    };
    let mut wrapped = vec![env];
    wrapped.extend(token_environment(token));
    wrapped.extend(command);
    wrapped
}

/// The bus name and object path an application with this id answers at, if the
/// id is fit to be a name.
fn bus_names(id: &str) -> Option<(String, String)> {
    let name = id.strip_suffix(".desktop")?;
    let fit = name.len() <= 255
        && name.contains('.')
        && name.split('.').all(|part| {
            !part.is_empty()
                && !part.starts_with(|c: char| c.is_ascii_digit())
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        });
    fit.then(|| {
        let path = format!("/{}", name.replace('.', "/").replace('-', "_"));
        (name.to_owned(), path)
    })
}

/// What launching `app`, or its action `action`, is to do. The error says why
/// it cannot be done. `token` is the xdg-activation token of the user's click
/// or key press, if there is one; the application is given it as it is started
/// or asked.
pub fn plan(
    app: &App,
    action: Option<&str>,
    environment: &Environment,
    terminal: &str,
    token: Option<&str>,
) -> Result<Plan, String> {
    let chosen: Option<&Action> = match action {
        Some(id) => Some(
            app.actions
                .iter()
                .find(|action| action.id == id)
                .ok_or_else(|| format!("{} has no action {id}", app.name))?,
        ),
        None => None,
    };
    let line = match chosen {
        Some(action) => action.exec.as_deref(),
        None => app.exec.as_deref(),
    };
    let command = match line {
        Some(line) => command(app, line, environment, terminal, token),
        None => Err("there is no program to run".into()),
    };
    match bus_names(&app.id).filter(|_| app.dbus_activatable) {
        Some((bus_name, object_path)) => Ok(Plan::Activate {
            activation: Activation {
                bus_name,
                object_path,
                action: action.map(str::to_owned),
                token: usable_token(token).map(str::to_owned),
            },
            fallback: command,
        }),
        None => command.map(Plan::Spawn),
    }
}

/// How far [`launch`] got.
#[derive(Debug, PartialEq, Eq)]
pub enum Started {
    /// Done, one way or the other.
    Now(Result<(), String>),
    /// The application was asked over D-Bus; `done` will say.
    Later,
}

fn spawn(spawner: &dyn Spawner, command: Vec<String>) -> Result<(), String> {
    if spawner.spawn(command) {
        Ok(())
    } else {
        Err("there is no niri to start it".into())
    }
}

/// Carries a plan out. `done` is called only if the result is [`Started::Later`].
pub fn launch(
    plan: Plan,
    spawner: Rc<dyn Spawner>,
    activator: &dyn Activator,
    done: impl FnOnce(Result<(), String>) + 'static,
) -> Started {
    match plan {
        Plan::Spawn(command) => Started::Now(spawn(spawner.as_ref(), command)),
        Plan::Activate {
            activation,
            fallback,
        } => {
            let name = activation.bus_name.clone();
            activator.activate(
                &activation,
                Box::new(move |result| {
                    done(match result {
                        Ok(()) => Ok(()),
                        // Starting it again could give two of it.
                        Err(ActivationError::NoAnswer) => {
                            log::warn!("{name} did not answer in time");
                            Ok(())
                        }
                        Err(ActivationError::Failed(error)) => {
                            log::warn!("cannot activate {name}: {error}");
                            fallback.and_then(|command| spawn(spawner.as_ref(), command))
                        }
                    });
                }),
            );
            Started::Later
        }
    }
}

/// How long an application has to answer its activation.
const ACTIVATION: i32 = 20_000;

/// What the platform has to say to the application: which activation this is.
/// `desktop-startup-id` is for toolkits from before xdg-activation.
fn platform_data(token: Option<&str>) -> HashMap<String, Variant> {
    let mut data = HashMap::new();
    if let Some(token) = usable_token(token) {
        data.insert("activation-token".to_owned(), token.to_variant());
        data.insert("desktop-startup-id".to_owned(), token.to_variant());
    }
    data
}

/// The method of `org.freedesktop.Application` to call, and with what.
fn method(activation: &Activation) -> (&'static str, Variant) {
    let data = platform_data(activation.token.as_deref());
    match &activation.action {
        Some(action) => (
            "ActivateAction",
            (action, Vec::<Variant>::new(), data).to_variant(),
        ),
        None => ("Activate", (data,).to_variant()),
    }
}

/// [`Activator`] on the session bus, after `org.freedesktop.Application`.
pub struct SessionBus;

impl Activator for SessionBus {
    fn activate(&self, activation: &Activation, done: ActivationDone) {
        let activation = activation.clone();
        gio::bus_get(gio::BusType::Session, gio::Cancellable::NONE, move |bus| {
            let bus = match bus {
                Ok(bus) => bus,
                Err(error) => return done(Err(ActivationError::Failed(error.to_string()))),
            };
            let (method, parameters) = method(&activation);
            // A name made from a desktop id may still not make a path.
            if ObjectPath::try_from(activation.object_path.as_str()).is_err() {
                return done(Err(ActivationError::Failed("not an object path".into())));
            }
            bus.call(
                Some(&activation.bus_name),
                &activation.object_path,
                "org.freedesktop.Application",
                method,
                Some(&parameters),
                None,
                gio::DBusCallFlags::NONE,
                ACTIVATION,
                gio::Cancellable::NONE,
                move |result| {
                    done(match result {
                        Ok(_) => Ok(()),
                        Err(error)
                            if error.matches(gio::IOErrorEnum::TimedOut)
                                || error.matches(gio::DBusError::NoReply)
                                || error.matches(gio::DBusError::Timeout) =>
                        {
                            Err(ActivationError::NoAnswer)
                        }
                        Err(error) => Err(ActivationError::Failed(error.to_string())),
                    });
                },
            );
        });
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;
    use crate::apps::fixtures::{program, scratch};

    fn environment(dir: &Path) -> Environment {
        for name in ["app", "kitty", "foot", "env"] {
            program(&dir.join("bin").join(name));
        }
        Environment {
            path: vec![dir.join("bin")],
            ..Environment::default()
        }
    }

    fn app(exec: &str) -> App {
        App {
            id: "org.example.My-App.desktop".into(),
            file: "/apps/a.desktop".into(),
            name: "A".into(),
            exec: Some(exec.into()),
            ..App::default()
        }
    }

    fn spawned(plan: Result<Plan, String>) -> Vec<String> {
        match plan.unwrap() {
            Plan::Spawn(command) => command,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_program_is_found_before_it_is_started() {
        let dir = scratch("plan");
        let environment = environment(&dir);
        let bin = |name: &str| dir.join("bin").join(name).display().to_string();
        let command = spawned(plan(&app("app -x %U"), None, &environment, "kitty", None));
        assert_eq!(command, [bin("app"), "-x".into()]);
        for line in ["missing", "/nowhere/app", "bin/app", "app \"", "%f"] {
            assert!(
                plan(&app(line), None, &environment, "kitty", None).is_err(),
                "{line}"
            );
        }
        // There, but not to be run.
        fs::write(dir.join("bin/data"), "").unwrap();
        assert!(plan(&app("data"), None, &environment, "kitty", None).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_terminal_and_a_directory_wrap_the_command() {
        let dir = scratch("wrap");
        let environment = environment(&dir);
        let bin = |name: &str| dir.join("bin").join(name).display().to_string();
        let mut entry = app("app -e 'a b'");
        entry.terminal = true;
        assert_eq!(
            spawned(plan(&entry, None, &environment, "kitty", None)),
            [bin("kitty"), bin("app"), "-e".into(), "a b".into()]
        );
        assert_eq!(
            spawned(plan(
                &entry,
                None,
                &environment,
                "foot --title 'x y' -e",
                None
            ))[..4],
            [bin("foot"), "--title".into(), "x y".into(), "-e".into()]
        );
        for terminal in ["", "missing", "kitty \""] {
            let error = plan(&entry, None, &environment, terminal, None).unwrap_err();
            assert!(error.contains("terminal"), "{error}");
        }
        entry.directory = Some(dir.display().to_string());
        assert_eq!(
            spawned(plan(&entry, None, &environment, "kitty", None))[..3],
            [
                bin("env"),
                format!("--chdir={}", dir.display()),
                bin("kitty")
            ]
        );
        for directory in ["relative", "/nowhere/at/all"] {
            entry.directory = Some(directory.into());
            assert!(plan(&entry, None, &environment, "kitty", None).is_err());
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn actions_have_their_own_command() {
        let dir = scratch("action");
        let environment = environment(&dir);
        let mut entry = app("app");
        entry.actions = vec![Action {
            id: "private".into(),
            name: "Private".into(),
            exec: Some("app --private".into()),
            ..Action::default()
        }];
        let command = spawned(plan(&entry, Some("private"), &environment, "kitty", None));
        assert_eq!(command[1], "--private");
        assert!(plan(&entry, Some("other"), &environment, "kitty", None).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[derive(Default)]
    struct Fake {
        spawned: RefCell<Vec<Vec<String>>>,
        refuse: bool,
        activation: Option<Result<(), ActivationError>>,
    }

    impl Spawner for Fake {
        fn spawn(&self, command: Vec<String>) -> bool {
            self.spawned.borrow_mut().push(command);
            !self.refuse
        }
    }

    impl Activator for Fake {
        fn activate(&self, _: &Activation, done: ActivationDone) {
            done(self.activation.clone().expect("an activation"));
        }
    }

    fn run(plan: Plan, fake: Fake) -> (Started, Option<Result<(), String>>, usize) {
        let fake = Rc::new(fake);
        let result = Rc::new(RefCell::new(None));
        let sink = result.clone();
        let started = launch(plan, fake.clone(), fake.as_ref(), move |r| {
            *sink.borrow_mut() = Some(r);
        });
        let count = fake.spawned.borrow().len();
        (started, result.take(), count)
    }

    #[test]
    fn spawning_says_what_came_of_it() {
        let plan = Plan::Spawn(vec!["x".into()]);
        let (started, later, count) = run(plan.clone(), Fake::default());
        assert_eq!((started, later, count), (Started::Now(Ok(())), None, 1));
        let refused = Fake {
            refuse: true,
            ..Fake::default()
        };
        assert!(matches!(run(plan, refused).0, Started::Now(Err(_))));
    }

    #[test]
    fn activation_speaks_the_application_interface() {
        let mut activation = Activation {
            bus_name: "org.x".into(),
            object_path: "/org/x".into(),
            action: None,
            token: None,
        };
        let (name, parameters) = method(&activation);
        assert_eq!((name, parameters.type_().as_str()), ("Activate", "(a{sv})"));
        activation.action = Some("new-window".into());
        let (name, parameters) = method(&activation);
        assert_eq!(
            (name, parameters.type_().as_str()),
            ("ActivateAction", "(sava{sv})")
        );
    }

    #[test]
    fn activation_falls_back_to_exec() {
        let dir = scratch("dbus");
        let environment = environment(&dir);
        let mut entry = app("app");
        entry.dbus_activatable = true;
        let planned = plan(&entry, None, &environment, "kitty", None).unwrap();
        let Plan::Activate { activation, .. } = &planned else {
            panic!("{planned:?}");
        };
        assert_eq!(activation.bus_name, "org.example.My-App");
        assert_eq!(activation.object_path, "/org/example/My_App");
        let answered = |result| Fake {
            activation: Some(result),
            ..Fake::default()
        };
        assert_eq!(
            run(planned.clone(), answered(Ok(()))),
            (Started::Later, Some(Ok(())), 0)
        );
        assert_eq!(
            run(planned.clone(), answered(Err(ActivationError::NoAnswer))),
            (Started::Later, Some(Ok(())), 0)
        );
        let failed = Err(ActivationError::Failed("no such name".into()));
        assert_eq!(
            run(planned, answered(failed.clone())),
            (Started::Later, Some(Ok(())), 1)
        );
        // Nothing to fall back on.
        entry.exec = Some("missing".into());
        let planned = plan(&entry, None, &environment, "kitty", None).unwrap();
        let (_, result, count) = run(planned, answered(failed));
        assert!(result.unwrap().is_err() && count == 0);
        // An id that is no bus name is only run.
        entry.id = "plain.desktop".into();
        entry.exec = Some("app".into());
        assert!(matches!(
            plan(&entry, None, &environment, "kitty", None),
            Ok(Plan::Spawn(_))
        ));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_token_reaches_the_program_and_the_application() {
        let dir = scratch("token");
        let environment = environment(&dir);
        let bin = |name: &str| dir.join("bin").join(name).display().to_string();
        let command = spawned(plan(
            &app("app -x"),
            None,
            &environment,
            "kitty",
            Some("t0k"),
        ));
        assert_eq!(
            command,
            [
                bin("env"),
                "XDG_ACTIVATION_TOKEN=t0k".into(),
                "DESKTOP_STARTUP_ID=t0k".into(),
                bin("app"),
                "-x".into()
            ]
        );
        // None that cannot be an environment value.
        for token in ["", "a\nb", "a\0b"] {
            let command = spawned(plan(&app("app"), None, &environment, "kitty", Some(token)));
            assert_eq!(command, [bin("app")], "{token:?}");
        }
        // Flatpak's markers, a terminal and a folder to start in keep their
        // arguments as they were; the token only goes in front.
        let tokens = |mut rest: Vec<String>| {
            let mut all = vec![
                bin("env"),
                "XDG_ACTIVATION_TOKEN=t0k".to_owned(),
                "DESKTOP_STARTUP_ID=t0k".to_owned(),
            ];
            all.append(&mut rest);
            all
        };
        program(&dir.join("bin/flatpak"));
        let command = spawned(plan(
            &app("flatpak run --branch=stable --command=x --file-forwarding org.x.Y @@u %U @@"),
            None,
            &environment,
            "kitty",
            Some("t0k"),
        ));
        assert_eq!(
            command,
            tokens(vec![
                bin("flatpak"),
                "run".into(),
                "--branch=stable".into(),
                "--command=x".into(),
                "--file-forwarding".into(),
                "org.x.Y".into(),
                // What flatpak takes out itself, around the files.
                "@@u".into(),
                "@@".into()
            ])
        );
        let mut entry = app("app -e 'a b'");
        entry.terminal = true;
        entry.directory = Some(dir.display().to_string());
        let command = spawned(plan(&entry, None, &environment, "kitty", Some("t0k")));
        assert_eq!(
            command,
            tokens(vec![
                bin("env"),
                format!("--chdir={}", dir.display()),
                bin("kitty"),
                bin("app"),
                "-e".into(),
                "a b".into()
            ])
        );
        // Where there is no `env`, the program still starts.
        fs::remove_file(dir.join("bin/env")).unwrap();
        let command = spawned(plan(&app("app"), None, &environment, "kitty", Some("t")));
        assert_eq!(command, [bin("app")]);

        let mut entry = app("app");
        entry.dbus_activatable = true;
        let Ok(Plan::Activate { activation, .. }) =
            plan(&entry, None, &environment, "kitty", Some("t0k"))
        else {
            panic!("not activated");
        };
        assert_eq!(activation.token.as_deref(), Some("t0k"));
        let data = platform_data(Some("t0k"));
        assert_eq!(data.len(), 2);
        for key in ["activation-token", "desktop-startup-id"] {
            assert_eq!(data[key].get::<String>().as_deref(), Some("t0k"));
        }
        assert!(platform_data(None).is_empty());
        assert!(platform_data(Some("")).is_empty());
        fs::remove_dir_all(dir).unwrap();
    }
}
