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
use crate::launcher::arm::Facts;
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

    /// Has the launcher wait for typing while niri would hand a typed key on.
    pub(super) fn sync_standby(&mut self) {
        // Only the patched niri keeps a password out of the search.
        let set = self.config.launcher.overview_search && self.niri_features.overview_guard;
        // An open launcher would take what is typed over the overview and stay
        // hidden by it. It goes, with what was typed, and the typing that follows
        // opens it again as for any closed launcher. Before the rest, which then
        // sees it closed.
        if self
            .launcher_cover
            .see(self.snapshot.overview, self.launcher.visible())
        {
            self.launcher.hide();
        }
        let open = self.open_panel();
        let locked = self.session_lock.locked;
        let armed = self.overview_arm.see(Facts {
            overview: self.snapshot.overview,
            ready: self.search_ready,
            password_prompt: self.snapshot.password_prompt,
            barred: locked || open.is_some_and(|panel| panel != Panel::Launcher),
        });
        // What was opened by typing goes when something else asks for the
        // keyboard, and what was typed with it.
        if self.snapshot.overview && !armed && self.launcher.opened_by_typing() {
            self.launcher.hide();
        }
        let wanted = waits_for_typing(set, armed, self.open_panel());
        let output = wanted
            .then(|| self.snapshot.focused().map(|(name, _)| name.to_owned()))
            .flatten();
        // The surface stays on the output it was mapped on, and niri only looks
        // on the focused one.
        let changed = !wanted || output != self.standby_output;
        if changed && (!self.launcher.warming() || self.session_lock.locked) {
            self.launcher.stand_down();
        }
        if wanted {
            self.launcher.stand_by();
        }
        self.standby_output = output;
        if !self.launcher_warmed
            && !wanted
            && set
            && self.apps.is_some()
            && self.snapshot.focused().is_some()
            && !self.session_lock.locked
            && self.open_panel().is_none()
        {
            self.launcher_warmed = true;
            self.launcher.warm_up();
        }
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
            LauncherMsg::Typed => {
                self.close_others(Panel::Launcher);
                self.popups.raise();
            }
        }
    }

    fn launch(&mut self, id: String, action: Option<&str>) {
        // A second click may still arrive once it has closed.
        if !self.launcher.visible() {
            return;
        }
        self.start(id, action);
    }

    pub(super) fn start(&mut self, id: String, action: Option<&str>) {
        let Some(app) = self
            .apps
            .as_ref()
            .and_then(|apps| apps.iter().find(|app| app.id == id))
        else {
            return;
        };
        let name = app.name.clone();
        let terminal = &self.config.launcher.terminal;
        // One per launch: a token is good for one use.
        let token = crate::token::activation_token();
        let plan = match apps::plan(app, action, &self.environment, terminal, token.as_deref()) {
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
        if leaves_overview(&started) {
            self.leave_overview();
        }
        match started {
            Started::Now(Ok(())) => {
                self.launcher.hide();
                self.launched(&id, &name, Ok(()));
            }
            Started::Now(Err(reason)) => self.not_started(&name, &reason),
            Started::Later => self.launcher.hide(),
        }
    }

    /// What was started is to be seen, not the overview. niri gives it the
    /// focus as its activation rules have it.
    pub(super) fn leave_overview(&mut self) {
        self.niri.close_overview();
        // Before niri says so, so that nothing waits for typing meanwhile.
        self.snapshot.overview = false;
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

/// Whether what came of a launch leaves the overview: anything on its way does,
/// whether or not a window ever follows. A refusal stays to be read.
fn leaves_overview(started: &Started) -> bool {
    !matches!(started, Started::Now(Err(_)))
}

/// Whether the launcher is to wait for typing.
fn waits_for_typing(set: bool, armed: bool, open: Option<Panel>) -> bool {
    set && armed && open.is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_launch_leaves_the_overview_unless_refused() {
        assert!(leaves_overview(&Started::Now(Ok(()))));
        assert!(leaves_overview(&Started::Later));
        assert!(!leaves_overview(&Started::Now(Err("no program".into()))));
    }

    #[test]
    fn typing_is_waited_for_only_while_armed_and_nothing_is_open() {
        assert!(waits_for_typing(true, true, None));
        assert!(!waits_for_typing(false, true, None));
        assert!(!waits_for_typing(true, false, None));
        for panel in [Panel::Launcher, Panel::QuickSettings, Panel::Clipboard] {
            assert!(!waits_for_typing(true, true, Some(panel)));
        }
    }

    /// What is typed is not logged: the launcher's own code logs nothing.
    #[test]
    fn the_launcher_logs_nothing_it_is_given() {
        for source in [
            include_str!("../launcher/mod.rs"),
            include_str!("../launcher/keys.rs"),
            include_str!("../launcher/rows.rs"),
            include_str!("../launcher/icons.rs"),
            include_str!("../launcher/arm.rs"),
        ] {
            for way in ["log::", "print!", "println!", "dbg!"] {
                assert!(!source.contains(way), "{way}");
            }
        }
    }
}
