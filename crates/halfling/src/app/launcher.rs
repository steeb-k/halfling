//! What the shell does for the launcher: keeping the applications, starting
//! them and answering `halflingctl apps`.

use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use halfling_ipc::Response;
use halfling_ipc::apps::{ActionEntry, AppEntry, LauncherAction};
use halfling_niri::Niri;
use halfling_services::apps::{self, App, Environment, SessionBus, Spawner, Started};

use super::{Msg, Shell};
use crate::launcher::LauncherMsg;
use crate::panels::Panel;
use halfling_config::watch;

/// Programs are started by niri, so that they outlive the shell.
struct NiriSpawner(Niri);

impl Spawner for NiriSpawner {
    fn spawn(&self, command: Vec<String>) -> bool {
        self.0.spawn(command)
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// Reads the applications on another thread, now and whenever their
/// directories change.
pub(super) fn watch_applications(environment: Environment, input: relm4::Sender<Msg>) {
    let directories = environment.directories.clone();
    let mut last = None;
    let read = move || {
        let apps = apps::scan(&environment);
        if last.as_ref() == Some(&apps) {
            return true;
        }
        last = Some(apps.clone());
        input.send(Msg::Apps(apps)).is_ok()
    };
    if let Err(error) = watch::spawn_tree(directories, read) {
        log::error!("the list of applications is not read or kept up: {error}");
    }
}

impl Shell {
    pub(super) fn set_apps(&mut self, apps: Vec<App>) {
        log::debug!("{} applications", apps.len());
        let apps = Rc::new(apps);
        self.apps = Some(apps.clone());
        self.launcher.set_apps(apps);
    }

    pub(super) fn show_launcher(&mut self) {
        self.close_others(Panel::Launcher);
        self.launcher.show();
        // Critical popups stay above it.
        self.popups.raise();
    }

    pub(super) fn launcher_request(&mut self, action: LauncherAction) -> Response {
        match action {
            LauncherAction::Toggle if self.launcher.visible() => self.launcher.hide(),
            LauncherAction::Toggle | LauncherAction::Show => self.show_launcher(),
            LauncherAction::Hide => self.launcher.hide(),
        }
        Response::Ok
    }

    /// The applications as the launcher would list them.
    pub(super) fn list_apps(&self, query: Option<&str>) -> Response {
        let Some(apps) = &self.apps else {
            return Response::Unavailable {
                message: "the applications have not been read yet".into(),
            };
        };
        let found = apps::search::results(
            apps,
            &self.usage.borrow(),
            query.unwrap_or_default(),
            self.config.launcher.max_results as usize,
            now(),
        );
        let apps = found
            .into_iter()
            .map(|at| {
                let app = &apps[at];
                AppEntry {
                    id: app.id.clone(),
                    name: app.name.clone(),
                    description: app.description().map(str::to_owned),
                    terminal: app.terminal,
                    actions: app
                        .actions
                        .iter()
                        .map(|action| ActionEntry {
                            id: action.id.clone(),
                            name: action.name.clone(),
                        })
                        .collect(),
                }
            })
            .collect();
        Response::Apps { apps }
    }

    /// Carries out what was asked for in the launcher.
    pub(super) fn launcher_asked(&mut self, message: LauncherMsg) {
        match message {
            LauncherMsg::Launch { id, action } => self.launch(id, action.as_deref()),
            LauncherMsg::Close | LauncherMsg::FocusLost => self.launcher.hide(),
        }
    }

    fn launch(&mut self, id: String, action: Option<&str>) {
        // A second click may still arrive once it has closed.
        if !self.launcher.visible() {
            return;
        }
        let Some(app) = self
            .apps
            .as_ref()
            .and_then(|apps| apps.iter().find(|app| app.id == id))
        else {
            return;
        };
        let name = app.name.clone();
        let terminal = &self.config.launcher.terminal;
        let plan = match apps::plan(app, action, &self.environment, terminal) {
            Ok(plan) => plan,
            Err(reason) => return self.not_started(&name, &reason),
        };
        let input = self.input.clone();
        let (done_id, done_name) = (id.clone(), name.clone());
        let spawner = Rc::new(NiriSpawner(self.niri.clone()));
        let started = apps::launch(plan, spawner, &SessionBus, move |result| {
            // Fails only during shutdown.
            let _ = input.send(Msg::Launched {
                id: done_id,
                name: done_name,
                result,
            });
        });
        match started {
            Started::Now(Ok(())) => {
                self.launcher.hide();
                self.launched(&id, &name, Ok(()));
            }
            Started::Now(Err(reason)) => self.not_started(&name, &reason),
            Started::Later => self.launcher.hide(),
        }
    }

    fn not_started(&mut self, name: &str, reason: &str) {
        log::warn!("{name} was not started: {reason}");
        self.launcher
            .show_message(&format!("{name} was not started: {reason}"));
    }

    /// What came of a launch, which may be some time after it.
    pub(super) fn launched(&mut self, id: &str, name: &str, result: Result<(), String>) {
        match result {
            Ok(()) => {
                self.usage.borrow_mut().record(id, now());
                self.launcher.prepare();
            }
            Err(reason) => {
                // It closed while the application was asked; say so after all.
                self.show_launcher();
                self.not_started(name, &reason);
            }
        }
    }
}
