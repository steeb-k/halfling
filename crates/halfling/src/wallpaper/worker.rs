//! The thread that reads pictures and writes the copies for the lock and login
//! screens, one job at a time, so that no more than one picture is being
//! decoded and the copies are written in the order they were asked for.

use std::collections::HashSet;
use std::fmt;
use std::fs::{self, DirBuilder};
use std::io;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use gtk::gdk;
use halfling_config::wallpaper::Fit;
use halfling_screen::backdrop::{self, LoginSource};
use halfling_screen::generated;
use halfling_screen::picture::{self, Canvas, Stamp, Unusable};

/// The longest a job may take before the others go on without it: a vector
/// picture can ask for minutes of drawing, and a file on a network that is gone
/// for ever.
const LONGEST: Duration = Duration::from_secs(10);
/// A file changed more recently than this may still be being written.
const SETTLED: Duration = Duration::from_secs(1);

/// One thing to be drawn: what, how, and how large.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Key {
    /// `None` for the color alone.
    pub path: Option<PathBuf>,
    pub fit: Fit,
    pub color: [u8; 3],
    /// In the output's pixels.
    pub size: (u32, u32),
    /// halfling's own wallpaper, in place of a file.
    pub generated: Option<generated::Spec>,
}

/// What the screens are to show now, so that a drawing asked for by a preview
/// already passed over is left out.
#[derive(Clone, Default)]
pub struct Wanted(Arc<Mutex<HashSet<Key>>>);

impl Wanted {
    pub fn set(&self, keys: impl Iterator<Item = Key>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = keys.collect();
    }

    fn has(&self, key: &Key) -> bool {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(key)
    }
}

/// A picture drawn for a screen.
#[derive(Clone)]
pub struct Rendered {
    pub texture: gdk::Texture,
    /// The blurred copy for the lock and login screens.
    pub soft: Canvas,
    pub stamp: Option<Stamp>,
}

/// Each copy the lock screen is to have, by file name.
pub type LockFiles = Vec<(String, Option<Canvas>)>;

/// The copies to be written, or removed where there is no picture.
#[derive(Default)]
pub struct Copies {
    /// The lock screen's directory, and each file it is to have; any other
    /// copy in it is removed.
    pub lock: Option<(PathBuf, LockFiles)>,
    /// The login screen's directory, which the system has to have made.
    pub login: Option<(PathBuf, LoginCopy)>,
}

/// What the login screen is to find.
pub enum LoginCopy {
    Picture(Canvas),
    /// Nothing to copy: a line says what it is to show.
    Source(LoginSource),
    /// Neither: the system's own.
    Nothing,
}

pub enum Job {
    Render(Key),
    /// Has any of these files become something else?
    Check(Vec<(PathBuf, Option<Stamp>)>),
    Publish(Copies),
}

pub enum Done {
    Rendered(Key, Box<Result<Rendered, (Unusable, Option<Stamp>)>>),
    /// No longer wanted when its turn came.
    Skipped(Key),
    Changed(Vec<PathBuf>),
}

impl fmt::Debug for Done {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rendered(key, result) => {
                write!(f, "Rendered({key:?}, {})", result.is_ok())
            }
            Self::Skipped(key) => write!(f, "Skipped({key:?})"),
            Self::Changed(paths) => write!(f, "Changed({paths:?})"),
        }
    }
}

fn render(key: &Key) -> Result<Rendered, (Unusable, Option<Stamp>)> {
    if let Some(spec) = &key.generated {
        let started = Instant::now();
        let canvas = generated::render(spec).ok_or((Unusable::Broken, None))?;
        log::debug!("drew {spec:?} in {:?}", started.elapsed());
        return Ok(Rendered {
            texture: canvas.texture(),
            // The lock and login screens draw their own.
            soft: Canvas::plain(1, 1, key.color),
            stamp: None,
        });
    }
    let Some(path) = &key.path else {
        let canvas = Canvas::plain(1, 1, key.color);
        return Ok(Rendered {
            texture: canvas.texture(),
            soft: canvas,
            stamp: None,
        });
    };
    match picture::render(path, key.fit, key.size, key.color, 1.0) {
        Ok((canvas, stamp)) => Ok(Rendered {
            texture: canvas.texture(),
            soft: backdrop::soften(&canvas),
            stamp: Some(stamp),
        }),
        Err(error) => Err((error, picture::stamp(path))),
    }
}

fn publish(copies: Copies) {
    if let Some((dir, files)) = copies.lock {
        if let Err(error) = DirBuilder::new().recursive(true).mode(0o700).create(&dir) {
            log::warn!("{}: {error}", dir.display());
        }
        remove_others(&dir, &files);
        for (name, canvas) in files {
            if let Some(canvas) = canvas
                && let Err(error) = backdrop::write(&dir, &name, &canvas, 0o600)
            {
                log::warn!("cannot write the lock screen's wallpaper: {error}");
            }
        }
    }
    if let Some((dir, copy)) = copies.login {
        let picture = dir.join(backdrop::LOGIN_FILE);
        let source = dir.join(backdrop::LOGIN_SOURCE);
        let result = match copy {
            // Readable by the directory's group, which is the login screen's.
            LoginCopy::Picture(canvas) => remove(&source)
                .and_then(|()| backdrop::write(&dir, backdrop::LOGIN_FILE, &canvas, 0o640)),
            LoginCopy::Source(said) => {
                remove(&picture).and_then(|()| backdrop::write_source(&dir, said))
            }
            LoginCopy::Nothing => remove(&picture).and_then(|()| remove(&source)),
        };
        match result {
            Ok(()) => {}
            // No directory: no login screen of ours, or not for this account.
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                log::debug!("no login screen wallpaper in {}", dir.display());
            }
            Err(error) => log::warn!("cannot write the login screen's wallpaper: {error}"),
        }
    }
}

/// Removes the copies that are not about to be written: an output that has no
/// picture now, or one that is gone.
fn remove_others(dir: &std::path::Path, files: &[(String, Option<Canvas>)]) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str().filter(|name| name.ends_with(".halfwall")) else {
            continue;
        };
        let kept = files
            .iter()
            .any(|(file, canvas)| file == name && canvas.is_some());
        if !kept && let Err(error) = remove(&entry.path()) {
            log::warn!("{name}: {error}");
        }
    }
}

fn remove(file: &std::path::Path) -> io::Result<()> {
    match fs::remove_file(file) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// What the thread is at.
struct Current {
    since: Instant,
    /// `None` for anything but a drawing.
    key: Option<Key>,
    /// The file as it was before the drawing.
    stamp: Option<Stamp>,
}

/// The thread, and what it is at.
pub struct Worker {
    jobs: mpsc::Sender<Job>,
    current: Arc<Mutex<Option<Current>>>,
    given_up: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}

/// What a job that takes too long was.
pub enum Overdue {
    Render(Key, Option<Stamp>),
    Other,
}

impl Worker {
    /// Whether the job was taken.
    pub fn send(&self, job: Job) -> bool {
        self.jobs.send(job).is_ok()
    }

    pub fn overdue(&self) -> Option<Overdue> {
        let current = self.current.lock().unwrap_or_else(PoisonError::into_inner);
        let current = current.as_ref().filter(|c| c.since.elapsed() > LONGEST)?;
        Some(match &current.key {
            Some(key) => Overdue::Render(key.clone(), current.stamp),
            None => Overdue::Other,
        })
    }

    /// Lets it finish what it is at, whose answer still comes, and nothing more.
    pub fn give_up(&self) {
        self.given_up.store(true, Ordering::Relaxed);
    }

    pub fn finished(&self) -> bool {
        self.thread.as_ref().is_none_or(|t| t.is_finished())
    }
}

/// Whether the file is another one now, and complete as far as can be told.
fn changed(path: &std::path::Path, before: Option<Stamp>) -> bool {
    let now = picture::stamp(path);
    let writing = now.is_some_and(|stamp| {
        let (seconds, nanoseconds) = stamp.modified;
        let written = u64::try_from(seconds).ok().and_then(|seconds| {
            SystemTime::UNIX_EPOCH.checked_add(Duration::new(seconds, nanoseconds as u32))
        });
        // A time in the future says nothing.
        written.is_some_and(|written| written.elapsed().is_ok_and(|age| age < SETTLED))
    });
    now != before && !writing
}

/// Starts the thread; `done` hears from it and returns false to end it.
pub fn start(wanted: Wanted, done: impl Fn(Done) -> bool + Send + 'static) -> Worker {
    let (jobs, queue) = mpsc::channel::<Job>();
    let current: Arc<Mutex<Option<Current>>> = Arc::default();
    let given_up: Arc<AtomicBool> = Arc::default();
    let (at, ended) = (current.clone(), given_up.clone());
    let set = move |value| *at.lock().unwrap_or_else(PoisonError::into_inner) = value;
    let spawned = thread::Builder::new()
        .name("wallpaper".into())
        .spawn(move || {
            for job in queue {
                if ended.load(Ordering::Relaxed) {
                    break;
                }
                let begin = |key: Option<Key>, stamp| {
                    set(Some(Current {
                        since: Instant::now(),
                        key,
                        stamp,
                    }));
                };
                begin(None, None);
                let answered = match job {
                    Job::Render(key) if !wanted.has(&key) => done(Done::Skipped(key)),
                    Job::Render(key) => {
                        begin(Some(key.clone()), None);
                        let stamp = key.path.as_deref().and_then(picture::stamp);
                        begin(Some(key.clone()), stamp);
                        let result = render(&key);
                        done(Done::Rendered(key, Box::new(result)))
                    }
                    Job::Check(files) => {
                        let changed = files
                            .into_iter()
                            .filter(|(path, stamp)| changed(path, *stamp))
                            .map(|(path, _)| path)
                            .collect();
                        done(Done::Changed(changed))
                    }
                    Job::Publish(copies) => {
                        publish(copies);
                        true
                    }
                };
                set(None);
                if !answered {
                    break;
                }
            }
        });
    let thread = spawned
        .map_err(|error| log::error!("no wallpaper: {error}"))
        .ok();
    Worker {
        jobs,
        current,
        given_up,
        thread,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_still_being_written_is_left_alone() {
        let file = std::env::temp_dir().join(format!("halfling-changed-{}", std::process::id()));
        fs::write(&file, "new").unwrap();
        assert!(!changed(&file, None));
        let handle = fs::File::options().write(true).open(&file).unwrap();
        for then in [
            SystemTime::now() - Duration::from_secs(5),
            // A wrong clock does not keep it from being shown.
            SystemTime::now() + Duration::from_secs(500),
        ] {
            handle.set_modified(then).unwrap();
            assert!(changed(&file, None));
            assert!(!changed(&file, picture::stamp(&file)));
        }
        let before = picture::stamp(&file);
        fs::remove_file(&file).unwrap();
        assert!(changed(&file, before));
    }

    #[test]
    fn a_picture_passed_over_is_not_drawn() {
        let key = |path: &str| Key {
            path: Some(path.into()),
            fit: Fit::Fill,
            color: [0; 3],
            size: (8, 8),
            generated: None,
        };
        let wanted = Wanted::default();
        wanted.set([key("/nonexistent/last")].into_iter());
        let (answers, heard) = mpsc::channel();
        let jobs = start(wanted, move |done| answers.send(done).is_ok());
        for path in ["/nonexistent/first", "/nonexistent/last"] {
            assert!(jobs.send(Job::Render(key(path))));
        }
        assert!(
            matches!(heard.recv().unwrap(), Done::Skipped(k) if k == key("/nonexistent/first"))
        );
        assert!(
            matches!(heard.recv().unwrap(), Done::Rendered(k, _) if k == key("/nonexistent/last"))
        );
    }
}
