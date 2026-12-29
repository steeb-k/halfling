//! The thread that reads pictures and writes the copies for the lock and login
//! screens, one job at a time, so that no more than one picture is being
//! decoded and the copies are written in the order they were asked for.

use std::fmt;
use std::fs::{self, DirBuilder};
use std::io;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;

use gtk::gdk;
use halfling_config::wallpaper::Fit;
use halfling_screen::backdrop;
use halfling_screen::picture::{self, Canvas, Stamp, Unusable};

/// One thing to be drawn: what, how, and how large.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Key {
    /// `None` for the color alone.
    pub path: Option<PathBuf>,
    pub fit: Fit,
    pub color: [u8; 3],
    /// In the output's pixels.
    pub size: (u32, u32),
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
    pub login: Option<(PathBuf, Option<Canvas>)>,
}

pub enum Job {
    Render(Key),
    /// Has any of these files become something else?
    Check(Vec<(PathBuf, Option<Stamp>)>),
    Publish(Copies),
}

pub enum Done {
    Rendered(Key, Box<Result<Rendered, (Unusable, Option<Stamp>)>>),
    Changed(Vec<PathBuf>),
}

impl fmt::Debug for Done {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rendered(key, result) => {
                write!(f, "Rendered({key:?}, {})", result.is_ok())
            }
            Self::Changed(paths) => write!(f, "Changed({paths:?})"),
        }
    }
}

fn render(key: &Key) -> Result<Rendered, (Unusable, Option<Stamp>)> {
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
    if let Some((dir, canvas)) = copies.login {
        let result = match canvas {
            // Readable by the directory's group, which is the login screen's.
            Some(canvas) => backdrop::write(&dir, backdrop::LOGIN_FILE, &canvas, 0o640),
            None => remove(&dir.join(backdrop::LOGIN_FILE)),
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

/// Starts the thread; `done` hears from it and returns false to end it.
pub fn start(done: impl Fn(Done) -> bool + Send + 'static) -> mpsc::Sender<Job> {
    let (jobs, queue) = mpsc::channel::<Job>();
    let spawned = thread::Builder::new()
        .name("wallpaper".into())
        .spawn(move || {
            for job in queue {
                let answered = match job {
                    Job::Render(key) => {
                        let result = render(&key);
                        done(Done::Rendered(key, Box::new(result)))
                    }
                    Job::Check(files) => {
                        let changed = files
                            .into_iter()
                            .filter(|(path, stamp)| picture::stamp(path) != *stamp)
                            .map(|(path, _)| path)
                            .collect();
                        done(Done::Changed(changed))
                    }
                    Job::Publish(copies) => {
                        publish(copies);
                        true
                    }
                };
                if !answered {
                    break;
                }
            }
        });
    if let Err(error) = spawned {
        log::error!("no wallpaper: {error}");
    }
    jobs
}
