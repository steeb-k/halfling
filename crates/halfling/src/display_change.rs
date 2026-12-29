//! A display change that waits to be kept: the state it passes through, and
//! putting the user file back when it is not.
//!
//! The clock is the caller's (`now`), so that the countdown can be tested. The
//! way back is also written to the state directory before the change is made:
//! a shell that dies with a change pending takes it back when it next starts.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use halfling_config::edit::{self, Change, Edit, Prepared, Saved, Scalar};
use halfling_config::niri::Output;
use halfling_ipc::display::{ChangeEnd, Display, OutputChange};

/// How long a change stays before it is taken back.
pub const COUNTDOWN: Duration = Duration::from_secs(15);

const JOURNAL: &str = "display-pending.json";
/// What a journal says once its change is over, should it not go away.
const OVER: &[u8] = br#"{"over":true}"#;

/// The writes that make `changes`, given what is connected and what `[niri]`
/// already configures.
pub fn edits(
    changes: &[OutputChange],
    displays: &[Display],
    outputs: &BTreeMap<String, Output>,
) -> Result<Vec<Edit>, String> {
    if changes.iter().all(OutputChange::is_empty) {
        return Err("there is nothing to change".into());
    }
    let mut edits = Vec::new();
    for (index, change) in changes.iter().enumerate() {
        let name = &change.output;
        let display = displays
            .iter()
            .find(|display| display.name == *name)
            .ok_or_else(|| format!("there is no display called {name}"))?;
        if changes[..index].iter().any(|other| other.output == *name) {
            return Err(format!("{name} is changed twice"));
        }
        let key = halfling_niri::config_key(outputs, display);
        let mut set = |field: &[&str], value: Scalar| {
            let path = ["niri", "outputs", key]
                .into_iter()
                .chain(field.iter().copied());
            edits.push(Edit::set(path, value));
        };
        if let Some(enabled) = change.enabled {
            set(&["off"], Scalar::Bool(!enabled));
        }
        if let Some(mode) = change.mode {
            let offered = display.modes.iter().any(|known| {
                (known.width, known.height, known.refresh)
                    == (mode.width, mode.height, mode.refresh)
            });
            if !offered {
                return Err(format!("{name} has no mode {}", mode.to_config()));
            }
            set(&["mode"], Scalar::Text(mode.to_config()));
        }
        if let Some(scale) = change.scale {
            set(&["scale"], Scalar::Float(scale));
        }
        if let Some(transform) = &change.transform {
            set(&["transform"], Scalar::Text(transform.clone()));
        }
        if let Some(vrr) = change.variable_refresh_rate {
            if vrr && !display.vrr_supported {
                return Err(format!("{name} has no variable refresh rate"));
            }
            set(&["variable_refresh_rate"], Scalar::Bool(vrr));
        }
        if let Some((x, y)) = change.position {
            set(&["position", "x"], Scalar::Int(x.into()));
            set(&["position", "y"], Scalar::Int(y.into()));
        }
    }
    let stays_on = displays.iter().any(|display| {
        changes
            .iter()
            .find(|change| change.output == display.name)
            .and_then(|change| change.enabled)
            .unwrap_or(display.enabled)
    });
    if !stays_on {
        return Err("at least one display has to stay on".into());
    }
    Ok(edits)
}

#[derive(Debug)]
enum State {
    Idle,
    /// Being written and taken up; nothing to take back until `saved` is set.
    Applying {
        id: u64,
        lease: u64,
        saved: Option<Saved>,
    },
    /// On screen, waiting to be kept.
    Counting {
        id: u64,
        lease: u64,
        saved: Saved,
        deadline: Instant,
    },
    /// The file could not be put back, for `reason`. The journal stays, and it
    /// is tried again.
    Waiting {
        saved: Saved,
        why: ChangeEnd,
        reason: String,
    },
}

/// At most one change at a time.
pub struct Pending {
    /// `None` when there is nowhere to record the way back.
    state_dir: Option<PathBuf>,
    state: State,
    last_id: u64,
    end: Option<ChangeEnd>,
}

impl Pending {
    pub fn new(state_dir: Option<PathBuf>) -> Self {
        Self {
            state_dir,
            state: State::Idle,
            last_id: 0,
            end: None,
        }
    }

    /// Takes back a change that an earlier shell left pending. `None` if there
    /// was none. To be called before the config is read. A change that cannot
    /// be taken back yet waits, as after [`Self::revert`].
    pub fn recover(&mut self) -> Option<Result<(), String>> {
        let journal = self.journal()?;
        let text = match fs::read(&journal) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
            Err(error) => return Some(Err(format!("{}: {error}", journal.display()))),
        };
        // Kept, or already taken back, by a shell that could not delete it.
        if text.starts_with(OVER) {
            remove_synced(&journal);
            return None;
        }
        let saved = match serde_json::from_slice::<Saved>(&text) {
            Ok(saved) => saved,
            // Nothing can be done with it, now or later.
            Err(error) => {
                let message = format!("{}: {error}", journal.display());
                remove_synced(&journal);
                return Some(Err(message));
            }
        };
        Some(self.take_back(saved, ChangeEnd::Reverted))
    }

    /// Puts the file back and ends the change, or else waits to try again.
    fn take_back(&mut self, saved: Saved, why: ChangeEnd) -> Result<(), String> {
        match put_back(&saved) {
            Ok(()) => {
                self.finish(why);
                Ok(())
            }
            Err(reason) => {
                self.end = Some(ChangeEnd::RevertFailed(reason.clone()));
                self.state = State::Waiting {
                    saved,
                    why,
                    reason: reason.clone(),
                };
                Err(reason)
            }
        }
    }

    /// Tries a waiting revert again. `None` if none waits.
    pub fn retry(&mut self) -> Option<Result<(), String>> {
        match std::mem::replace(&mut self.state, State::Idle) {
            State::Waiting { saved, why, .. } => Some(self.take_back(saved, why)),
            other => {
                self.state = other;
                None
            }
        }
    }

    /// Why a revert is waiting, if one is.
    pub fn waiting(&self) -> Option<&str> {
        match &self.state {
            State::Waiting { reason, .. } => Some(reason),
            _ => None,
        }
    }

    /// Claims the one slot for a change asked for over connection `lease`.
    /// The result names it in later calls.
    pub fn begin(&mut self, lease: u64) -> Result<u64, String> {
        if let Some(Err(reason)) = self.retry() {
            return Err(format!(
                "a display change is still waiting to be reverted: {reason}"
            ));
        }
        if !matches!(self.state, State::Idle) {
            return Err("another display change is waiting to be kept or reverted".into());
        }
        self.last_id += 1;
        self.end = None;
        self.state = State::Applying {
            id: self.last_id,
            lease,
            saved: None,
        };
        Ok(self.last_id)
    }

    /// Whether change `id` is still on its way: not ended, say by a revert.
    pub fn is_applying(&self, id: u64) -> bool {
        matches!(self.state, State::Applying { id: current, .. } if current == id)
    }

    /// Records the way back, then writes the file.
    pub fn write(&mut self, id: u64, prepared: &Prepared) -> Result<Change, String> {
        if !self.is_applying(id) {
            return Err("the change was called off".into());
        }
        let journal = self
            .journal()
            .ok_or("there is no state directory to record the change in")?;
        record(&journal, prepared.saved())
            .map_err(|error| format!("{}: {error}", journal.display()))?;
        match prepared.commit() {
            Ok(change) => {
                if let State::Applying { saved, .. } = &mut self.state {
                    *saved = Some(prepared.saved().clone());
                }
                Ok(change)
            }
            Err(error) => {
                remove_synced(&journal);
                Err(error.to_string())
            }
        }
    }

    /// The change is on screen: start the countdown.
    pub fn count_down(&mut self, id: u64, now: Instant) -> bool {
        match std::mem::replace(&mut self.state, State::Idle) {
            State::Applying {
                id: current,
                lease,
                saved: Some(saved),
            } if current == id => {
                self.state = State::Counting {
                    id,
                    lease,
                    saved,
                    deadline: now + COUNTDOWN,
                };
                true
            }
            other => {
                self.state = other;
                false
            }
        }
    }

    /// Keeps the change that is counting down, or calls off a waiting revert.
    pub fn keep(&mut self, now: Instant) -> Result<(), String> {
        match self.state {
            State::Waiting { .. } => {
                self.finish(ChangeEnd::Kept);
                Ok(())
            }
            State::Counting { deadline, .. } if now < deadline => {
                self.finish(ChangeEnd::Kept);
                Ok(())
            }
            State::Counting { .. } => Err("too late: the time to keep the change is up".into()),
            _ => Err("no display change is waiting".into()),
        }
    }

    /// Takes the pending change back. False if there is none. A failure shows
    /// in [`Self::status`] and [`Self::waiting`].
    pub fn revert(&mut self, why: ChangeEnd) -> bool {
        let saved = match std::mem::replace(&mut self.state, State::Idle) {
            State::Idle => return false,
            State::Applying { saved, .. } => saved,
            State::Counting { saved, .. } => Some(saved),
            waiting @ State::Waiting { .. } => {
                self.state = waiting;
                // The outcome is in the status.
                let _ = self.retry();
                return true;
            }
        };
        match saved {
            Some(saved) => {
                let _ = self.take_back(saved, why);
            }
            None => self.finish(why),
        }
        true
    }

    /// Ends a change that turned out to need no countdown, leaving the file as
    /// it is.
    pub fn settle(&mut self, id: u64) {
        if self.is_applying(id) {
            self.finish(ChangeEnd::Kept);
        }
    }

    fn finish(&mut self, end: ChangeEnd) {
        self.state = State::Idle;
        self.end = Some(end);
        if let Some(journal) = self.journal() {
            // First say so in the file itself: that takes only the file being
            // writable, where deleting it takes the directory.
            if let Err(error) = mark_over(&journal) {
                log::warn!("{}: {error}", journal.display());
            }
            remove_synced(&journal);
        }
    }

    /// Takes the change back once its time is up. True if it did.
    pub fn expire(&mut self, now: Instant) -> bool {
        matches!(self.state, State::Counting { deadline, .. } if now >= deadline)
            && self.revert(ChangeEnd::TimedOut)
    }

    /// Connection `lease` closed: take back the change it asked for.
    pub fn lease_lost(&mut self, lease: u64) -> bool {
        let holds = match self.state {
            State::Idle | State::Waiting { .. } => false,
            State::Applying { lease: held, .. } | State::Counting { lease: held, .. } => {
                held == lease
            }
        };
        holds && self.revert(ChangeEnd::Disconnected)
    }

    /// Time left of the countdown of change `id`.
    pub fn remaining(&self, id: u64, now: Instant) -> Option<Duration> {
        match self.state {
            State::Counting {
                id: current,
                deadline,
                ..
            } if current == id => Some(deadline.saturating_duration_since(now)),
            _ => None,
        }
    }

    /// Whole seconds left of a running countdown, and how the last change
    /// ended.
    pub fn status(&self, now: Instant) -> (Option<u32>, Option<ChangeEnd>) {
        let left = match self.state {
            State::Counting { deadline, .. } => {
                let left = deadline.saturating_duration_since(now);
                Some(u32::try_from(left.as_millis().div_ceil(1000)).unwrap_or(u32::MAX))
            }
            _ => None,
        };
        (left, self.end.clone())
    }

    /// Whether a change is under way.
    pub fn is_pending(&self) -> bool {
        !matches!(self.state, State::Idle)
    }

    fn journal(&self) -> Option<PathBuf> {
        Some(self.state_dir.as_ref()?.join(JOURNAL))
    }
}

fn put_back(saved: &Saved) -> Result<(), String> {
    edit::restore(saved)
        .map(drop)
        .map_err(|error| error.to_string())
}

/// Gone from the disk too: a journal that came back after a power cut would
/// undo a change that was kept.
fn remove_synced(journal: &Path) {
    match fs::remove_file(journal) {
        Ok(()) => {
            let synced = journal
                .parent()
                .map(|dir| fs::File::open(dir).and_then(|dir| dir.sync_all()));
            if let Some(Err(error)) = synced {
                log::warn!("{}: {error}", journal.display());
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => log::warn!("{}: {error}", journal.display()),
    }
}

/// Records in the journal that there is nothing to take back, so that a journal
/// that stays behind cannot undo a change that was kept.
fn mark_over(journal: &Path) -> io::Result<()> {
    use std::io::Write as _;

    let mut file = match fs::OpenOptions::new().write(true).open(journal) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    // Overwritten from the start: a half done write is not a journal either.
    file.write_all(OVER)?;
    file.set_len(OVER.len() as u64)?;
    file.sync_all()
}

/// Written whole and to the disk, before the change it is the way back from.
fn record(journal: &Path, saved: &Saved) -> io::Result<()> {
    use std::io::Write as _;

    let dir = journal
        .parent()
        .ok_or_else(|| io::Error::other("there is no directory to write into"))?;
    fs::create_dir_all(dir)?;
    let partial = journal.with_extension("tmp");
    let mut file = fs::File::create(&partial)?;
    file.write_all(&serde_json::to_vec(saved)?)?;
    file.sync_all()?;
    fs::rename(partial, journal)
}

#[cfg(test)]
mod tests {
    use halfling_config::Paths;
    use halfling_ipc::display::DisplayMode;

    use super::*;

    struct Scratch {
        dir: PathBuf,
        paths: Paths,
    }

    const BEFORE: &str = "# mine\n[bar]\nsize = 40\n";

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("halfling-pending-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            let paths = Paths {
                system: dir.join("system.toml"),
                user: Some(dir.join("config.toml")),
                style: None,
                niri: None,
                state: Some(dir.join("state")),
            };
            fs::write(&paths.system, "[niri.outputs.\"Virtual-1\"]\nscale = 2\n").unwrap();
            fs::write(paths.user.as_ref().unwrap(), BEFORE).unwrap();
            Self { dir, paths }
        }

        fn pending(&self) -> Pending {
            Pending::new(self.paths.state.clone())
        }

        fn text(&self) -> String {
            fs::read_to_string(self.paths.user.as_ref().unwrap()).unwrap()
        }

        fn journal(&self) -> bool {
            self.dir.join("state").join(JOURNAL).exists()
        }

        fn prepare(&self) -> Prepared {
            let edit = Edit::set(
                ["niri", "outputs", "Virtual-1", "scale"],
                Scalar::Float(1.5),
            );
            edit::prepare(&self.paths, &[edit]).unwrap()
        }

        /// A change that is on screen and counting down.
        fn counting(&self, pending: &mut Pending, lease: u64, now: Instant) -> u64 {
            let id = pending.begin(lease).unwrap();
            pending.write(id, &self.prepare()).unwrap();
            assert!(pending.count_down(id, now));
            assert_ne!(self.text(), BEFORE);
            assert!(self.journal());
            id
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn keeping_leaves_the_change() {
        let scratch = Scratch::new("keep");
        let mut pending = scratch.pending();
        let now = Instant::now();
        scratch.counting(&mut pending, 1, now);
        assert_eq!(pending.status(now), (Some(15), None));
        assert_eq!(
            pending.status(now + Duration::from_millis(14_100)),
            (Some(1), None)
        );
        pending.keep(now + Duration::from_secs(14)).unwrap();
        assert!(scratch.text().contains("scale = 1.5"));
        assert!(!scratch.journal());
        assert!(!pending.expire(now + Duration::from_secs(60)));
        assert_eq!(pending.status(now), (None, Some(ChangeEnd::Kept)));
        assert!(pending.keep(now).is_err());
        assert!(!pending.revert(ChangeEnd::Reverted));
    }

    #[test]
    fn a_kept_change_stays_when_the_journal_cannot_be_deleted() {
        use std::os::unix::fs::PermissionsExt as _;

        let scratch = Scratch::new("stuck");
        let mut pending = scratch.pending();
        let now = Instant::now();
        scratch.counting(&mut pending, 1, now);
        let state = scratch.dir.join("state");
        // Nothing can be removed from it; the journal can still be written.
        fs::set_permissions(&state, fs::Permissions::from_mode(0o500)).unwrap();
        pending.keep(now).unwrap();
        assert!(scratch.pending().recover().is_none());
        assert!(scratch.text().contains("scale = 1.5"));
        fs::set_permissions(&state, fs::Permissions::from_mode(0o700)).unwrap();
        // Gone at the next start that can.
        assert!(scratch.pending().recover().is_none());
        assert!(!scratch.journal());
        assert!(scratch.text().contains("scale = 1.5"));
    }

    #[test]
    fn a_half_overwritten_journal_takes_nothing_back() {
        let scratch = Scratch::new("torn");
        let mut pending = scratch.pending();
        scratch.counting(&mut pending, 1, Instant::now());
        let journal = scratch.dir.join("state").join(JOURNAL);
        // As a power cut between the writing and the shortening would leave it.
        let mut text = fs::read(&journal).unwrap();
        text[..OVER.len()].copy_from_slice(OVER);
        fs::write(&journal, text).unwrap();
        assert!(scratch.pending().recover().is_none());
        assert!(scratch.text().contains("scale = 1.5"));
        assert!(!scratch.journal());
    }

    #[test]
    fn reverting_puts_the_file_back() {
        let scratch = Scratch::new("revert");
        let mut pending = scratch.pending();
        let now = Instant::now();
        scratch.counting(&mut pending, 1, now);
        assert!(pending.revert(ChangeEnd::Reverted));
        assert_eq!(scratch.text(), BEFORE);
        assert!(!scratch.journal());
        assert_eq!(pending.status(now), (None, Some(ChangeEnd::Reverted)));
    }

    #[test]
    fn the_countdown_reverts_when_it_runs_out() {
        let scratch = Scratch::new("timeout");
        let mut pending = scratch.pending();
        let now = Instant::now();
        let id = scratch.counting(&mut pending, 1, now);
        assert!(!pending.expire(now + COUNTDOWN - Duration::from_millis(1)));
        assert_eq!(
            pending.remaining(id, now + Duration::from_secs(10)),
            Some(Duration::from_secs(5))
        );
        assert!(pending.keep(now + COUNTDOWN).is_err());
        assert!(pending.expire(now + COUNTDOWN));
        assert_eq!(scratch.text(), BEFORE);
        assert_eq!(pending.status(now), (None, Some(ChangeEnd::TimedOut)));
        assert_eq!(pending.remaining(id, now), None);
    }

    #[test]
    fn only_one_change_is_pending() {
        let scratch = Scratch::new("second");
        let mut pending = scratch.pending();
        let now = Instant::now();
        let first = pending.begin(1).unwrap();
        assert!(pending.begin(2).is_err(), "while applying");
        pending.write(first, &scratch.prepare()).unwrap();
        pending.count_down(first, now);
        let written = scratch.text();
        assert!(pending.begin(2).is_err(), "while counting down");
        assert_eq!(scratch.text(), written);
        pending.keep(now).unwrap();
        let second = pending.begin(2).unwrap();
        assert_ne!(first, second);
        // News of the first change no longer counts.
        assert!(!pending.is_applying(first));
        assert!(!pending.count_down(first, now));
        assert!(pending.write(first, &scratch.prepare()).is_err());
        assert!(pending.is_applying(second));
    }

    #[test]
    fn a_restarted_shell_takes_a_pending_change_back() {
        let scratch = Scratch::new("restart");
        let now = Instant::now();
        let mut first = scratch.pending();
        scratch.counting(&mut first, 1, now);
        drop(first);
        let mut second = scratch.pending();
        assert_eq!(second.recover(), Some(Ok(())));
        assert_eq!(scratch.text(), BEFORE);
        assert!(!scratch.journal());
        assert_eq!(second.recover(), None);

        // Also one that had not yet started counting.
        let mut third = scratch.pending();
        let id = third.begin(1).unwrap();
        third.write(id, &scratch.prepare()).unwrap();
        drop(third);
        assert_eq!(scratch.pending().recover(), Some(Ok(())));
        assert_eq!(scratch.text(), BEFORE);
    }

    #[test]
    fn a_change_is_taken_back_when_its_asker_goes() {
        let scratch = Scratch::new("lease");
        let mut pending = scratch.pending();
        let now = Instant::now();
        scratch.counting(&mut pending, 7, now);
        assert!(!pending.lease_lost(8));
        assert!(pending.is_pending());
        assert!(pending.lease_lost(7));
        assert_eq!(scratch.text(), BEFORE);
        assert_eq!(pending.status(now), (None, Some(ChangeEnd::Disconnected)));

        // Before anything was written, there is only the slot to give up.
        let id = pending.begin(9).unwrap();
        assert!(pending.lease_lost(9));
        assert!(pending.write(id, &scratch.prepare()).is_err());
        assert_eq!(scratch.text(), BEFORE);
    }

    const BROKEN: &str = "nonsense =\n";

    impl Scratch {
        fn write_user(&self, text: &str) {
            fs::write(self.paths.user.as_ref().unwrap(), text).unwrap();
        }

        /// A counting change whose file is then broken, and reverted.
        fn waiting(&self, pending: &mut Pending, now: Instant) -> String {
            self.counting(pending, 1, now);
            let broken = self.text() + BROKEN;
            self.write_user(&broken);
            assert!(pending.expire(now + COUNTDOWN));
            assert_eq!(self.text(), broken, "a broken file is left alone");
            assert!(self.journal());
            assert!(pending.is_pending() && pending.waiting().is_some());
            assert!(matches!(
                pending.status(now),
                (None, Some(ChangeEnd::RevertFailed(_)))
            ));
            broken
        }
    }

    #[test]
    fn a_revert_waits_until_the_file_is_repaired() {
        let scratch = Scratch::new("repair");
        let mut pending = scratch.pending();
        let now = Instant::now();
        let broken = scratch.waiting(&mut pending, now);
        assert!(matches!(pending.retry(), Some(Err(_))));
        assert!(pending.revert(ChangeEnd::Reverted));
        assert!(pending.waiting().is_some() && scratch.journal());
        assert!(!pending.lease_lost(1));
        assert!(pending.begin(2).unwrap_err().contains("waiting"));

        scratch.write_user(broken.strip_suffix(BROKEN).unwrap());
        assert_eq!(pending.retry(), Some(Ok(())));
        assert_eq!(scratch.text(), BEFORE);
        assert!(!scratch.journal() && !pending.is_pending());
        assert_eq!(pending.status(now), (None, Some(ChangeEnd::TimedOut)));
        assert_eq!(pending.retry(), None);
    }

    #[test]
    fn keeping_calls_off_a_waiting_revert() {
        let scratch = Scratch::new("waitkeep");
        let mut pending = scratch.pending();
        let now = Instant::now();
        let broken = scratch.waiting(&mut pending, now);
        // Long after the countdown.
        pending.keep(now + COUNTDOWN * 10).unwrap();
        assert!(!scratch.journal() && !pending.is_pending());
        assert_eq!(pending.retry(), None);
        assert_eq!(scratch.text(), broken);
        assert_eq!(pending.status(now), (None, Some(ChangeEnd::Kept)));
    }

    #[test]
    fn a_restarted_shell_goes_on_waiting() {
        let scratch = Scratch::new("waitrestart");
        let now = Instant::now();
        let mut first = scratch.pending();
        let broken = scratch.waiting(&mut first, now);
        drop(first);
        let mut second = scratch.pending();
        assert!(matches!(second.recover(), Some(Err(_))));
        assert!(second.waiting().is_some() && scratch.journal());
        scratch.write_user(broken.strip_suffix(BROKEN).unwrap());
        assert_eq!(second.retry(), Some(Ok(())));
        assert_eq!(scratch.text(), BEFORE);
        assert!(!scratch.journal());

        // A journal that cannot be read is given up on.
        fs::write(scratch.dir.join("state").join(JOURNAL), "{").unwrap();
        assert!(matches!(second.recover(), Some(Err(_))));
        assert!(!scratch.journal() && !second.is_pending());
    }

    #[test]
    fn nothing_is_written_without_somewhere_to_record_it() {
        let scratch = Scratch::new("nostate");
        let mut pending = Pending::new(None);
        let id = pending.begin(1).unwrap();
        assert!(pending.write(id, &scratch.prepare()).is_err());
        assert_eq!(scratch.text(), BEFORE);
    }

    fn display(name: &str, enabled: bool) -> Display {
        Display {
            name: name.into(),
            make: "Make".into(),
            model: "Model".into(),
            modes: vec![DisplayMode {
                width: 1920,
                height: 1200,
                refresh: 60000,
                preferred: true,
            }],
            enabled,
            ..Display::default()
        }
    }

    #[test]
    fn changes_become_one_set_of_edits() {
        let displays = [display("DP-1", true), display("DP-2", true)];
        let mut change = OutputChange::new("DP-1");
        change.enabled = Some(false);
        change.mode = Some(displays[0].modes[0]);
        change.scale = Some(1.25);
        change.transform = Some("90".into());
        change.position = Some((5, -5));
        let edits = edits(&[change], &displays, &BTreeMap::new()).unwrap();
        let keys: Vec<_> = edits.iter().map(|edit| edit.key[2..].join(".")).collect();
        assert_eq!(
            keys,
            [
                "DP-1.off",
                "DP-1.mode",
                "DP-1.scale",
                "DP-1.transform",
                "DP-1.position.x",
                "DP-1.position.y",
            ]
        );
        assert_eq!(edits[0].value, Some(Scalar::Bool(true)));
        assert_eq!(
            edits[1].value,
            Some(Scalar::Text("1920x1200@60.000".into()))
        );
    }

    #[test]
    fn impossible_changes_are_refused() {
        let displays = [display("DP-1", true), display("DP-2", false)];
        let refused =
            |changes: &[OutputChange]| edits(changes, &displays, &BTreeMap::new()).unwrap_err();
        assert!(refused(&[]).contains("nothing"));
        assert!(refused(&[OutputChange::new("DP-1")]).contains("nothing"));
        let mut change = OutputChange::new("DP-9");
        change.scale = Some(1.0);
        assert!(refused(&[change.clone()]).contains("no display"));
        change.output = "DP-1".into();
        assert!(refused(&[change.clone(), change.clone()]).contains("twice"));
        change.variable_refresh_rate = Some(true);
        assert!(refused(&[change.clone()]).contains("variable refresh"));
        change.variable_refresh_rate = None;
        change.mode = Some(DisplayMode {
            width: 1,
            height: 1,
            refresh: 1,
            preferred: false,
        });
        assert!(refused(&[change.clone()]).contains("no mode"));
        change.mode = None;
        change.enabled = Some(false);
        assert!(refused(&[change.clone()]).contains("stay on"));
        // Turning one on while the other goes off is fine.
        let mut other = OutputChange::new("DP-2");
        other.enabled = Some(true);
        assert!(edits(&[change, other], &displays, &BTreeMap::new()).is_ok());
    }
}
