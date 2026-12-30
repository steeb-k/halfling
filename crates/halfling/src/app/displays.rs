//! Carrying out a display change: look, write, generate niri's files, see what
//! niri made of them, and then wait to hear whether to keep it. Each step that
//! takes time runs off the main loop and comes back as a message.

use std::io;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use gtk::glib;
use halfling_config::edit::{self, Change, Edit};
use halfling_ipc::Response;
use halfling_ipc::display::{ChangeEnd, Display, OutputChange};
use halfling_niri::{Entry, Niri, Outcome, Verdict};

use super::{Msg, Shell};
use crate::display_change::{self, COUNTDOWN};

/// How often niri is asked whether it has taken up the new files, for 3 s in
/// all. It looks for changes every half second. Counted in answers, so that a
/// niri too busy to answer is not taken for one that disagrees.
const LOOKS: u32 = 15;
const LOOK_AGAIN: Duration = Duration::from_millis(200);
/// How long a niri that does not answer is waited for, so that one that is busy
/// for a moment does not lose the change.
const BUSY: Duration = Duration::from_secs(10);

const OVERRIDDEN: &str = "The change did not take effect: another setting overrides this display, \
                          for example an output block in user.kdl. Nothing was changed.";

/// A change on its way to the screen.
pub(super) struct Applying {
    id: u64,
    /// `None` takes away all that the user's file says about displays.
    changes: Option<Vec<OutputChange>>,
    reply: mpsc::Sender<Response>,
    before: Vec<Display>,
    /// The file already said so.
    unchanged: bool,
    awaiting_generation: bool,
}

fn error(message: impl Into<String>) -> Response {
    Response::Error {
        message: message.into(),
    }
}

impl Shell {
    pub(super) fn apply_displays(
        &mut self,
        changes: Option<Vec<OutputChange>>,
        connection: u64,
        reply: mpsc::Sender<Response>,
    ) {
        if let Some(reason) = self.unmanaged() {
            // The client may have given up.
            let _ = reply.send(error(reason));
            return;
        }
        let id = match self.pending.begin(connection) {
            Ok(id) => id,
            Err(reason) => {
                let _ = reply.send(error(reason));
                return;
            }
        };
        self.applying = Some(Applying {
            id,
            changes,
            reply,
            before: Vec::new(),
            unchanged: false,
            awaiting_generation: false,
        });
        let (niri, input) = (self.niri.clone(), self.input.clone());
        thread::spawn(move || {
            let displays = niri.displays().map_err(|error| error.to_string());
            // Fails only during shutdown.
            let _ = input.send(Msg::DisplaysRead(id, displays));
        });
    }

    /// Why writing `[niri]` would change nothing.
    fn unmanaged(&self) -> Option<&'static str> {
        if !self.config.niri.manage {
            return Some("halfling does not manage niri's config (niri.manage is false)");
        }
        let dir = self.paths.niri.as_ref()?;
        (halfling_niri::entry_owner(dir) == Entry::Foreign).then_some(
            "halfling does not manage niri's config: config.kdl is not its own \
             (see `halflingctl niri adopt`)",
        )
    }

    /// The change `id` that is still wanted.
    fn still_wanted(&mut self, id: u64) -> Option<&mut Applying> {
        let wanted = self.pending.is_applying(id);
        self.applying
            .as_mut()
            .filter(|applying| wanted && applying.id == id)
    }

    pub(super) fn displays_read(&mut self, id: u64, displays: Result<Vec<Display>, String>) {
        let Some(applying) = self.still_wanted(id) else {
            return;
        };
        let changes = applying.changes.clone();
        let displays = match displays {
            Ok(displays) => displays,
            Err(reason) => return self.abandon(format!("cannot ask niri: {reason}")),
        };
        // The file as it is now, which a settings page may have just written.
        let loaded = halfling_config::load(&self.paths);
        if let Some(problem) = loaded.errors.first() {
            return self.abandon(format!("Nothing was changed: {problem}"));
        }
        let edits = match &changes {
            Some(changes) => display_change::edits(changes, &displays, &loaded.config.niri.outputs),
            None => Ok(vec![Edit::unset(["niri", "outputs"])]),
        };
        let written = edits
            .and_then(|edits| edit::prepare(&self.paths, &edits).map_err(|error| error.to_string()))
            .and_then(|prepared| self.pending.write(id, &prepared));
        let change = match written {
            Ok(change) => change,
            Err(reason) => return self.abandon(format!("Nothing was changed: {reason}")),
        };
        if let Some(applying) = &mut self.applying {
            applying.before = displays;
            applying.unchanged = change == Change::Unchanged;
        }
        if change == Change::Unchanged {
            return self.check_displays();
        }
        if let Some(applying) = &mut self.applying {
            applying.awaiting_generation = true;
        }
        if let Err(reason) = self.reload(true) {
            return self.abandon(format!("Nothing was changed: {reason}"));
        }
        if self.niri_running.is_none() {
            self.abandon("Nothing was changed: niri's config could not be written".into());
        }
    }

    /// niri's files are written, or could not be.
    pub(super) fn displays_generated(&mut self) {
        let waiting = self
            .applying
            .as_mut()
            .is_some_and(|applying| std::mem::replace(&mut applying.awaiting_generation, false));
        if !waiting {
            return;
        }
        let problem = match &self.niri_outcome {
            // With a broken user.kdl, halfling's own settings still apply.
            Some(
                Outcome::Installed { .. }
                | Outcome::UserError { .. }
                | Outcome::RulesRejected { .. },
            ) => None,
            Some(Outcome::Failed { error, .. }) => {
                Some(format!("niri rejected the config: {error}"))
            }
            Some(Outcome::Kept { errors }) => Some(errors.clone()),
            Some(Outcome::Disabled | Outcome::Unmanaged) | None => {
                Some("halfling does not manage niri's config".into())
            }
        };
        match problem {
            Some(problem) => self.abandon(format!("Nothing was applied. {problem}")),
            None => self.check_displays(),
        }
    }

    /// Watches niri until it shows the change, or has had long enough.
    fn check_displays(&mut self) {
        let Some(applying) = &self.applying else {
            return;
        };
        let (id, before, changes) = (
            applying.id,
            applying.before.clone(),
            // What is not said is niri's to choose: there is nothing to compare
            // with, and the person looking decides.
            applying.changes.clone().unwrap_or_default(),
        );
        let (niri, input) = (self.niri.clone(), self.input.clone());
        thread::spawn(move || {
            let verdict = watch(&niri, &before, &changes);
            let _ = input.send(Msg::DisplaysChecked(id, verdict));
        });
    }

    pub(super) fn displays_checked(&mut self, id: u64, verdict: Result<Verdict, String>) {
        let Some(applying) = self.still_wanted(id) else {
            return;
        };
        let unchanged = applying.unchanged;
        let warning = match verdict {
            Ok(Verdict::Applied) => None,
            Ok(Verdict::Partial(outputs)) => Some(format!(
                "Not everything took effect on {}: another setting may override it.",
                outputs.join(", ")
            )),
            Ok(Verdict::NotApplied) => return self.abandon(OVERRIDDEN.into()),
            Err(reason) => return self.abandon(format!("cannot ask niri: {reason}")),
        };
        // Nothing was written, so there is nothing to take back.
        if unchanged {
            self.pending.settle(id);
            return self.answer(Response::Ok);
        }
        if self.pending.count_down(id, Instant::now()) {
            self.schedule(id, COUNTDOWN);
            self.answer(Response::DisplayPending {
                seconds_left: COUNTDOWN.as_secs() as u32,
                warning,
            });
        }
    }

    fn schedule(&self, id: u64, after: Duration) {
        let input = self.input.clone();
        glib::timeout_add_local_once(after, move || {
            let _ = input.send(Msg::DisplayCountdown(id));
        });
    }

    pub(super) fn countdown(&mut self, id: u64) {
        let now = Instant::now();
        if self.pending.remaining(id, now).is_none() {
            // Kept, reverted or a later change.
            return;
        }
        if self.pending.expire(now) {
            log::info!("display change not kept in time; {}", self.revert_outcome());
            self.reverted();
        } else if let Some(left) = self.pending.remaining(id, now) {
            self.schedule(id, left);
        }
    }

    pub(super) fn keep_displays(&mut self) -> Response {
        match self.pending.keep(Instant::now()) {
            Ok(()) => Response::Ok,
            Err(reason) => error(reason),
        }
    }

    pub(super) fn revert_displays(&mut self) -> Response {
        if !self.pending.revert(ChangeEnd::Reverted) {
            return error("no display change is waiting");
        }
        self.answer(error(format!("the change is {}", self.revert_outcome())));
        self.reverted();
        match self.pending.waiting() {
            Some(reason) => error(format!("waiting to revert: {reason}")),
            None => Response::Ok,
        }
    }

    pub(super) fn lease_lost(&mut self, connection: u64) {
        if self.pending.lease_lost(connection) {
            log::info!(
                "whoever changed the displays went away; {}",
                self.revert_outcome()
            );
            self.applying = None;
            self.reverted();
        }
    }

    /// Takes a change back that failed on the way, and says why.
    fn abandon(&mut self, reason: String) {
        log::warn!("display change: {reason}");
        self.pending.revert(ChangeEnd::Reverted);
        let reason = match self.pending.waiting() {
            Some(problem) => format!("{reason}\nWaiting to revert the file: {problem}"),
            None => reason,
        };
        self.answer(error(reason));
        self.reverted();
    }

    /// What became of a change that was just to be taken back.
    fn revert_outcome(&self) -> &'static str {
        if self.pending.waiting().is_some() {
            "waiting to be reverted"
        } else {
            "reverted"
        }
    }

    fn answer(&mut self, response: Response) {
        if let Some(applying) = self.applying.take() {
            let _ = applying.reply.send(response);
        }
    }

    /// Tries a revert that could not be done again, as a file has changed.
    pub(super) fn retry_revert(&mut self) {
        match self.pending.retry() {
            Some(Ok(())) => log::info!("reverted the display change that was waiting"),
            Some(Err(reason)) => log::debug!("the revert is still waiting: {reason}"),
            None => {}
        }
    }

    /// Brings niri's files back in line with a restored user file.
    fn reverted(&mut self) {
        if let Some(reason) = self.pending.waiting() {
            log::error!("waiting to revert the display change until the file changes: {reason}");
        }
        if let Err(reason) = self.reload(false) {
            log::warn!("{reason}");
        }
    }

    /// A shell that is told to stop does not leave a change unconfirmed.
    pub(super) fn revert_before_quitting(&mut self) {
        if !self.pending.is_pending() {
            return;
        }
        self.pending.revert(ChangeEnd::Reverted);
        // Here and now: there will be no main loop to hear from a thread.
        let loaded = halfling_config::load(&self.paths);
        halfling_niri::apply(&loaded, &self.paths, "halfling", Default::default());
    }
}

/// niri's verdict on a change, as soon as it shows all of it.
fn watch(niri: &Niri, before: &[Display], changes: &[OutputChange]) -> Result<Verdict, String> {
    let mut verdict = Verdict::NotApplied;
    let start = Instant::now();
    let mut looks = 0;
    while looks < LOOKS {
        thread::sleep(LOOK_AGAIN);
        let now = match niri.displays() {
            Ok(now) => now,
            Err(error) if error.kind() == io::ErrorKind::TimedOut && start.elapsed() < BUSY => {
                continue;
            }
            Err(error) => return Err(error.to_string()),
        };
        looks += 1;
        verdict = halfling_niri::check_change(before, &now, changes);
        if verdict == Verdict::Applied {
            break;
        }
    }
    Ok(verdict)
}
