//! Putting the generated files into niri's config directory.
//!
//! The rules, which the tests below hold this to:
//! - a `config.kdl` halfling did not write is never overwritten ([`Request::adopt`]
//!   moves it aside first);
//! - `user.kdl` is created if missing and otherwise never written;
//! - nothing is installed unless niri accepts it. A `user.kdl` niri rejects is
//!   left out of the entry, so that the rest still applies.

use std::fs;
use std::io::{self, Read, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use halfling_config::capture::Dirs;
use halfling_config::niri::Niri;
use halfling_config::{Gestures, Loaded};
use serde::{Deserialize, Serialize};

use crate::computer::Computer;
use crate::render::{self, ENTRY, Files, MARKER, USER, USER_TEMPLATE};
use crate::rules::{self, RejectedRule};

/// What niri thinks of a config file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Validation {
    Valid,
    Invalid(String),
    /// There is no niri to ask.
    Unavailable,
    /// niri did not answer in time, which says nothing about the file.
    TimedOut,
}

/// Far longer than `niri validate` takes; a hung one must not hang halfling.
pub const VALIDATE_PATIENCE: Duration = Duration::from_secs(5);

/// `niri validate -c <config>`, with whatever `niri` is on `PATH`.
pub fn validate_with_niri(config: &Path) -> Validation {
    validate_with("niri", config)
}

fn validate_with(program: &str, config: &Path) -> Validation {
    let mut command = Command::new(program);
    command
        .args(["validate", "-c"])
        .arg(config)
        .env("NO_COLOR", "1");
    run_validation(command, VALIDATE_PATIENCE)
}

fn run_validation(mut command: Command, patience: Duration) -> Validation {
    let spawned = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Validation::Unavailable,
        Err(error) => return Validation::Invalid(format!("cannot run niri validate: {error}")),
    };
    // Drained alongside, so that a long complaint cannot block niri.
    let mut pipe = child.stderr.take();
    let reader = std::thread::spawn(move || {
        let mut stderr = Vec::new();
        if let Some(pipe) = &mut pipe {
            let _ = pipe.read_to_end(&mut stderr);
        }
        stderr
    });
    let deadline = Instant::now() + patience;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Validation::Valid,
            Ok(Some(_)) => {
                let stderr = reader.join().unwrap_or_default();
                return Validation::Invalid(tidy(&String::from_utf8_lossy(&stderr)));
            }
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Validation::TimedOut;
            }
            Err(error) => {
                return Validation::Invalid(format!("cannot wait for niri validate: {error}"));
            }
        }
    }
}

/// niri's complaint without color codes and its own log lines.
fn tidy(stderr: &str) -> String {
    let mut plain = String::new();
    let mut chars = stderr.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            // Skip `ESC [ ... letter`.
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            plain.push(c);
        }
    }
    // Log lines start with a timestamp.
    let lines: Vec<_> = plain
        .lines()
        .filter(|line| !line.starts_with("20") || !line.contains('T'))
        .collect();
    let text = lines.join("\n").trim().to_owned();
    match text.char_indices().nth(4000) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text,
    }
}

/// Who `config.kdl` belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    Missing,
    /// halfling wrote it.
    Ours,
    /// Anyone else did, or it is a symlink, or it cannot be read.
    Foreign,
}

pub fn entry_owner(dir: &Path) -> Entry {
    let path = dir.join(ENTRY);
    match fs::symlink_metadata(&path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Entry::Missing,
        // A symlink (into dotfiles, say) is someone's arrangement even if what
        // it points to carries the marker.
        Ok(metadata) if metadata.is_file() => {
            let mut start = Vec::new();
            let read = fs::File::open(&path).and_then(|file| {
                file.take(MARKER.len() as u64 + 1)
                    .read_to_end(&mut start)
                    .map(drop)
            });
            match read {
                Ok(()) if start == format!("{MARKER}\n").into_bytes() => Entry::Ours,
                _ => Entry::Foreign,
            }
        }
        _ => Entry::Foreign,
    }
}

/// Whether the installed entry leaves `user.kdl` out because of an error.
pub fn user_skipped(dir: &Path) -> bool {
    unchanged(&dir.join(ENTRY), &render::entry(None))
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Request {
    /// Move a foreign `config.kdl` aside and take over.
    pub adopt: bool,
    /// Work out what would happen and write nothing.
    pub dry_run: bool,
    /// Generate even if `niri.manage` is false (`--out`).
    pub ignore_manage: bool,
    /// The niri that reads the files has the gesture patches
    /// ([`crate::gestures::supported`]). [`crate::apply`] finds out itself.
    pub swipes: bool,
    /// And the patch for swipes on a locked session
    /// ([`crate::gestures::lock_supported`]).
    pub swipe_lock: bool,
    /// And the one that lets the lock be all the section says
    /// ([`crate::gestures::lock_only_supported`]).
    pub swipe_lock_only: bool,
    /// The niri that reads the files can fill the column on a window's maximize
    /// request ([`crate::maximize::supported`]).
    pub maximize_request: bool,
    /// And remember the sizes of windows ([`crate::memory::supported`]).
    pub window_memory: bool,
    /// The desktop is in the light style. Only matters where the config
    /// follows it (`appearance.color_scheme = "system"`); the shell knows, and
    /// without it the style is dark.
    pub system_light: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "kebab-case")]
pub enum Outcome {
    /// niri's files now match the config. `changed` is empty if they already
    /// did; `validated` is false when there was no niri to check them.
    Installed {
        changed: Vec<String>,
        validated: bool,
    },
    /// Installed without `user.kdl`, because niri rejects that file.
    UserError { changed: Vec<String>, error: String },
    /// halfling could not produce a config niri accepts, or could not write it.
    /// The existing files stay. `fallback` means there were none, and the
    /// built-in defaults were installed so that the session has keybinds.
    Failed { error: String, fallback: bool },
    /// `config.kdl` is not halfling's. Nothing written.
    Unmanaged,
    /// `niri.manage` is false. Nothing written.
    Disabled,
    /// A halfling config file was rejected, so the existing niri files stay.
    Kept { errors: String },
    /// Installed without some window rules, because niri rejects them; with
    /// `user_error`, without `user.kdl` too.
    RulesRejected {
        changed: Vec<String>,
        rejected: Vec<RejectedRule>,
        user_error: Option<String>,
    },
}

impl Outcome {
    /// Whether niri's files reflect the config, `user.kdl` included.
    pub fn is_success(&self) -> bool {
        matches!(self, Self::Installed { .. } | Self::Disabled)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub outcome: Outcome,
    /// Where `adopt` moved the foreign `config.kdl`.
    pub backup: Option<PathBuf>,
}

/// Brings `dir` (niri's config directory) in line with `loaded`. `computer`
/// answers for the computer's keyboard ([`crate::computer_keyboard`]).
pub fn generate(
    loaded: &Loaded,
    dir: &Path,
    request: Request,
    computer: &dyn Fn() -> Option<Computer>,
    validate: &dyn Fn(&Path) -> Validation,
) -> Report {
    let report = |outcome| Report {
        outcome,
        backup: None,
    };
    let mut niri = loaded.config.effective_niri_for(!request.system_light);
    if !niri.manage && !request.ignore_manage {
        return report(Outcome::Disabled);
    }
    // Before the lock: the answer may take a moment.
    crate::computer::fill(&mut niri.input.keyboard, computer);
    let niri = &niri;
    // Generations of this program take turns first, however long that takes,
    // so that only one of them at a time waits for the lock other programs see.
    let _turn = (!request.dry_run).then(|| TURN.lock().unwrap_or_else(PoisonError::into_inner));
    // Held until the end: the shell and halflingctl may generate at once.
    let _lock = if request.dry_run {
        None
    } else {
        match lock(dir) {
            Ok(lock) => lock,
            Err(error) => {
                return report(Outcome::Failed {
                    error: format!("{}: {error}", dir.display()),
                    fallback: false,
                });
            }
        }
    };
    // Only with the lock is it certain that no one is using them.
    if _lock.is_some() {
        remove_stale_stages(dir);
    }
    let owner = entry_owner(dir);
    if owner == Entry::Foreign && !request.adopt {
        return report(Outcome::Unmanaged);
    }
    let errors: Vec<_> = loaded.errors.iter().map(ToString::to_string).collect();
    // With nothing generated yet, what did load is better than no keybinds.
    // Adopting replaces a working config, so it waits for a clean one.
    let generated = owner == Entry::Ours && complete(dir);
    if !errors.is_empty() && (generated || owner == Entry::Foreign) {
        return report(Outcome::Kept {
            errors: errors.join("\n"),
        });
    }

    let generator = Generator {
        dir,
        request,
        validate,
    };
    let screenshot_path = loaded.config.capture.niri_path(&Dirs::from_env());
    let screenshot_path = screenshot_path.as_deref();
    let wallpaper = &loaded.config.wallpaper;
    let backdrop = wallpaper.enabled && wallpaper.in_overview_backdrop;
    let gestures = request.swipes.then_some(&loaded.config.gestures);
    let failed = match generator.run(niri, gestures, screenshot_path, backdrop) {
        Ok(done) => return done,
        Err(error) => error,
    };
    // A window rule niri will not take costs that rule, not the rest.
    if let Some(done) = without_rejected(&generator, niri, gestures, screenshot_path, backdrop) {
        return done;
    }
    // niri writes a config of its own when it starts without one, which would
    // then be foreign. Never leave a first session in that state.
    let fallback = owner == Entry::Missing
        && entry_owner(dir) == Entry::Missing
        && *niri != Niri::default()
        && matches!(
            generator.run(&Niri::default(), None, screenshot_path, backdrop),
            Ok(Report {
                outcome: Outcome::Installed { .. } | Outcome::UserError { .. },
                ..
            })
        );
    report(Outcome::Failed {
        error: failed,
        fallback,
    })
}

/// Again without the window rules and swipe entries niri refuses.
fn without_rejected(
    generator: &Generator,
    niri: &Niri,
    gestures: Option<&Gestures>,
    screenshot_path: Option<&str>,
    backdrop: bool,
) -> Option<Report> {
    let bad = rules::rejected(&niri.window_rules, generator.validate);
    let bad_apps = gestures.map_or_else(Vec::new, |gestures| {
        crate::gestures::rejected(gestures, generator.validate)
    });
    if bad.is_empty() && bad_apps.is_empty() {
        return None;
    }
    let mut rest = niri.clone();
    let mut rejected: Vec<_> = bad
        .into_iter()
        .map(|(at, error)| {
            rest.window_rules[at].enabled = false;
            RejectedRule {
                name: niri.window_rules[at].title(),
                error,
            }
        })
        .collect();
    let mut apps = gestures.cloned();
    for (at, error) in bad_apps {
        let app = &mut apps.as_mut()?.apps[at];
        app.enabled = false;
        rejected.push(RejectedRule {
            name: format!("swipes: {}", app.title()),
            error,
        });
    }
    let report = generator
        .run(&rest, apps.as_ref(), screenshot_path, backdrop)
        .ok()?;
    let (changed, user_error) = match report.outcome {
        Outcome::Installed { changed, .. } => (changed, None),
        Outcome::UserError { changed, error } => (changed, Some(error)),
        _ => return None,
    };
    Some(Report {
        outcome: Outcome::RulesRejected {
            changed,
            rejected,
            user_error,
        },
        backup: report.backup,
    })
}

/// See where it is taken, in [`generate`].
static TURN: Mutex<()> = Mutex::new(());

/// How long to wait for another program's generation, which takes well under a
/// second.
const LOCK_PATIENCE: Duration = Duration::from_secs(3);

/// Keeps other generators out of `dir` while the result lives. The directory
/// itself is locked, so no lock file is left in it.
fn lock(dir: &Path) -> io::Result<Option<fs::File>> {
    fs::create_dir_all(dir)?;
    let file = fs::File::open(dir)?;
    let deadline = Instant::now() + LOCK_PATIENCE;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(Some(file)),
            Err(fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(fs::TryLockError::WouldBlock) => {
                return Err(io::Error::other("another generation is still running"));
            }
            // Not every filesystem can lock; that is no reason to do nothing.
            Err(fs::TryLockError::Error(error)) => {
                log::debug!("cannot lock {}: {error}", dir.display());
                return Ok(None);
            }
        }
    }
}

/// The start of the name of a staging directory.
const STAGE_PREFIX: &str = ".halfling-stage-";

/// Removes what generators that were killed left behind.
fn remove_stale_stages(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let ours = entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(STAGE_PREFIX));
        // Not through a symlink.
        if ours
            && entry.file_type().is_ok_and(|kind| kind.is_dir())
            && let Err(error) = fs::remove_dir_all(entry.path())
        {
            log::warn!("cannot remove {}: {error}", entry.path().display());
        }
    }
}

/// Whether every file halfling generates is there.
fn complete(dir: &Path) -> bool {
    render::render(&Niri::default(), None, false)
        .is_ok_and(|files| files.keys().all(|name| dir.join(name).exists()))
}

struct Generator<'a> {
    dir: &'a Path,
    request: Request,
    validate: &'a dyn Fn(&Path) -> Validation,
}

impl Generator<'_> {
    /// Stages, validates and installs. An error means nothing was installed.
    fn run(
        &self,
        niri: &Niri,
        gestures: Option<&Gestures>,
        screenshot_path: Option<&str>,
        backdrop: bool,
    ) -> Result<Report, String> {
        let mut niri = niri.clone();
        niri.maximize_request = self.request.maximize_request;
        niri.window_memory = self.request.window_memory;
        let mut files =
            render::render(&niri, screenshot_path, backdrop).map_err(|error| error.0)?;
        if let Some(gestures) = gestures {
            let text = crate::gestures::file(
                gestures,
                self.request.swipe_lock,
                self.request.swipe_lock_only,
            );
            files.insert(crate::gestures::FILE, text);
        }
        let io = |error: io::Error| format!("{}: {error}", self.dir.display());

        // Beside the targets, so that installing is a rename.
        let parent = if self.request.dry_run {
            std::env::temp_dir()
        } else {
            fs::create_dir_all(self.dir).map_err(io)?;
            self.dir.to_owned()
        };
        let stage = Stage::new(&parent).map_err(io)?;
        for (name, text) in &files {
            stage.write(name, text).map_err(io)?;
        }

        // The staged entry reads the real user.kdl, so that whatever that file
        // includes by a relative path is found where niri will find it.
        let user = self.dir.join(USER);
        let user = if fs::symlink_metadata(&user).is_ok() {
            let user = std::path::absolute(&user).map_err(io)?;
            user.to_str()
                .ok_or_else(|| format!("{} is not UTF-8", user.display()))?
                .to_owned()
        } else {
            stage.write(USER, USER_TEMPLATE).map_err(io)?;
            USER.to_owned()
        };
        stage
            .write(ENTRY, &render::entry(Some(&user)))
            .map_err(io)?;

        let staged = stage.path.join(ENTRY);
        let real_paths = |error: String| {
            error.replace(
                &stage.path.display().to_string(),
                &self.dir.display().to_string(),
            )
        };
        let mut user_error = None;
        let mut validated = true;
        const TIMED_OUT: &str = "niri validate did not finish in time";
        match (self.validate)(&staged) {
            Validation::TimedOut => return Err(TIMED_OUT.into()),
            Validation::Valid => {}
            Validation::Unavailable => validated = false,
            Validation::Invalid(error) => {
                stage.write(ENTRY, &render::entry(None)).map_err(io)?;
                match (self.validate)(&staged) {
                    Validation::Invalid(own) => return Err(real_paths(own)),
                    Validation::TimedOut => return Err(TIMED_OUT.into()),
                    Validation::Valid | Validation::Unavailable => {}
                }
                user_error = Some(real_paths(error));
                files.insert(ENTRY, render::entry(None));
            }
        }
        stage.write(ENTRY, &files[ENTRY]).map_err(io)?;

        let (changed, backup) = self.install(&stage, &files).map_err(io)?;
        let outcome = match user_error {
            Some(error) => Outcome::UserError { changed, error },
            None => Outcome::Installed { changed, validated },
        };
        Ok(Report { outcome, backup })
    }

    /// Renames what differs into place, the entry last.
    fn install(&self, stage: &Stage, files: &Files) -> io::Result<(Vec<String>, Option<PathBuf>)> {
        let mut changed = Vec::new();
        let write = !self.request.dry_run;
        if write {
            fs::create_dir_all(self.dir.join("halfling"))?;
        }
        for (&name, text) in files {
            let target = self.dir.join(name);
            if name == ENTRY || unchanged(&target, text) {
                continue;
            }
            if write {
                stage.sync(name)?;
                fs::rename(stage.path.join(name), &target)?;
            }
            changed.push(name.to_owned());
        }

        let user = self.dir.join(USER);
        if fs::symlink_metadata(&user).is_err() {
            if write {
                // `create_new`: never over a file that has appeared meanwhile.
                match fs::File::create_new(&user) {
                    Ok(mut file) => file.write_all(USER_TEMPLATE.as_bytes())?,
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(error),
                }
            }
            changed.push(USER.to_owned());
        }

        let target = self.dir.join(ENTRY);
        let staged = stage.path.join(ENTRY);
        let mut backup = None;
        if write && !unchanged(&target, &files[ENTRY]) {
            stage.sync(ENTRY)?;
        }
        // Looked at again: it may have changed since the start.
        match entry_owner(self.dir) {
            Entry::Ours if unchanged(&target, &files[ENTRY]) => return Ok((changed, backup)),
            Entry::Ours => {
                if write {
                    fs::rename(staged, &target)?;
                }
            }
            // A hard link fails rather than replace a file that has appeared.
            Entry::Missing => {
                if write {
                    fs::hard_link(staged, &target)?;
                }
            }
            Entry::Foreign if self.request.adopt => {
                let aside = if write {
                    let aside = keep_aside(&target)?;
                    // Replaces atomically: there is always a config.kdl.
                    fs::rename(staged, &target)?;
                    aside
                } else {
                    self.dir.join(format!("{ENTRY}.pre-halfling"))
                };
                backup = Some(aside);
            }
            Entry::Foreign => {
                return Err(io::Error::other("config.kdl is no longer halfling's"));
            }
        }
        changed.push(ENTRY.to_owned());
        Ok((changed, backup))
    }
}

/// Gives the foreign file a second name that nothing else has.
fn keep_aside(entry: &Path) -> io::Result<PathBuf> {
    let base = format!("{}.pre-halfling", entry.display());
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let names = std::iter::once(base.clone())
        .chain(std::iter::once(format!("{base}.{stamp}")))
        .chain((2..100).map(|n| format!("{base}.{stamp}-{n}")));
    for name in names {
        let aside = PathBuf::from(name);
        // Links a symlink itself, not what it points to.
        match fs::hard_link(entry, &aside) {
            Ok(()) => return Ok(aside),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other("no free name for the backup"))
}

fn unchanged(target: &Path, text: &str) -> bool {
    fs::symlink_metadata(target).is_ok_and(|metadata| metadata.is_file())
        && fs::read(target).is_ok_and(|old| old == text.as_bytes())
}

/// A temporary copy of the tree, removed when dropped.
struct Stage {
    path: PathBuf,
}

impl Stage {
    fn new(parent: &Path) -> io::Result<Self> {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let path = parent.join(format!("{STAGE_PREFIX}{}-{n}", std::process::id()));
        let path = std::path::absolute(path)?;
        // Left by a process that was killed and had this id.
        let _ = fs::remove_dir_all(&path);
        fs::create_dir(&path)?;
        let stage = Self { path };
        fs::create_dir(stage.path.join("halfling"))?;
        Ok(stage)
    }

    fn write(&self, name: &str, text: &str) -> io::Result<()> {
        fs::write(self.path.join(name), text)
    }

    /// To disk before the rename: a crash must not leave an empty config.kdl,
    /// which would look foreign.
    fn sync(&self, name: &str) -> io::Result<()> {
        fs::File::open(self.path.join(name))?.sync_all()
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[cfg(test)]
mod tests;
