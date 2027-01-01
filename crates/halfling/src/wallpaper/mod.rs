//! The desktop background: a layer surface at the bottom of every output,
//! which takes no input, and what it shows.
//!
//! A picture is decoded once for each size it is shown at and drawn onto
//! exactly the output's pixels, so that what is kept is one screen's worth
//! however large the file. Outputs that show the same share it.

pub mod browser;
mod thumbnails;
mod worker;

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::{cairo, gdk, glib};
use halfling_config::capture::Dirs;
use halfling_config::wallpaper::Choice;
use halfling_config::{Accent, Wallpaper};
use halfling_screen::backdrop;
use halfling_screen::generated::{self, constants::BACKGROUND};
use halfling_screen::picture::{Canvas, Stamp, Unusable};

pub use worker::Done;
use worker::{Copies, Job, Key, Overdue, Rendered, Worker};

use crate::app::{Msg, WallpaperMsg};
use crate::layer::{self, KeyboardMode, Layer, Zone};

const NAMESPACE: &str = "halfling-wallpaper";
const FADE: Duration = Duration::from_millis(300);
/// How long the blur takes to come and go with the overview, in milliseconds.
const BLUR: u32 = 250;
/// Threads that may be left to finish something slow.
const MOST_STUCK: usize = 3;

/// What the screens are to show now.
pub struct Wanted<'a> {
    pub config: &'a Wallpaper,
    pub dark: bool,
    pub dirs: &'a Dirs,
    /// The generated wallpaper takes the accent, and keeps its bars and logo
    /// out of what a bar takes of an edge.
    pub accent: Accent,
    pub reserved: [u32; 4],
    /// Whether a change may fade.
    pub animate: bool,
    /// Whether the lock and login screens are to get this; not a preview.
    pub publish: bool,
}

/// One output's surface.
struct Surface {
    monitor: gdk::Monitor,
    window: gtk::Window,
    stack: gtk::Stack,
    /// Over what is shown, the same blurred.
    blurred: gtk::Picture,
    /// Brings that in and takes it away.
    blur: adw::TimedAnimation,
    wanted: Key,
    shown: Option<Key>,
    /// What is shown has been drawn anew.
    stale: bool,
    /// Counts changes, so that only the last one clears up.
    changes: Rc<Cell<u64>>,
    signals: Vec<glib::SignalHandlerId>,
}

impl Surface {
    fn new(monitor: &gdk::Monitor, wanted: Key, input: &relm4::Sender<Msg>) -> Self {
        let window = layer::window(
            NAMESPACE,
            Layer::Background,
            KeyboardMode::None,
            Zone::Ignore,
        );
        layer::anchor(&window, &layer::ALL);
        layer::place_on(&window, monitor);
        window.add_css_class("halfling-wallpaper");
        window.set_title(Some("halfling wallpaper"));
        window.set_accessible_role(gtk::AccessibleRole::Presentation);
        // Clicks and touches go to niri.
        window.connect_realize(|window| {
            if let Some(surface) = window.surface() {
                surface.set_input_region(Some(&cairo::Region::create()));
            }
        });
        let stack = gtk::Stack::new();
        stack.set_hhomogeneous(false);
        stack.set_vhomogeneous(false);
        let blurred = gtk::Picture::new();
        blurred.set_content_fit(gtk::ContentFit::Fill);
        blurred.set_can_shrink(true);
        blurred.set_accessible_role(gtk::AccessibleRole::Presentation);
        blurred.set_opacity(0.0);
        // Costs nothing outside the overview.
        blurred.set_visible(false);
        let both = gtk::Overlay::new();
        both.set_child(Some(&stack));
        both.add_overlay(&blurred);
        window.set_child(Some(&both));
        let faded = blurred.downgrade();
        let blur = adw::TimedAnimation::new(
            &window,
            0.0,
            0.0,
            BLUR,
            adw::CallbackAnimationTarget::new(move |opacity| {
                if let Some(blurred) = faded.upgrade() {
                    blurred.set_opacity(opacity);
                    blurred.set_visible(opacity > 0.0);
                }
            }),
        );
        window.set_application(Some(&relm4::main_application()));
        // A new mode or scale asks for a new drawing.
        let mut signals = Vec::new();
        for property in ["geometry", "scale"] {
            let input = input.clone();
            signals.push(monitor.connect_notify_local(Some(property), move |_, _| {
                let _ = input.send(Msg::Wallpaper(Box::new(WallpaperMsg::Sync)));
            }));
        }
        Self {
            monitor: monitor.clone(),
            window,
            stack,
            blurred,
            blur,
            wanted,
            shown: None,
            stale: false,
            changes: Rc::default(),
            signals,
        }
    }

    /// Blurs what is shown, or no longer, from wherever that is at.
    fn set_blur(&self, on: bool, animate: bool) {
        let to = if on { 1.0 } else { 0.0 };
        if self.blur.value_to() == to {
            return;
        }
        // One that runs would go on from its own start.
        self.blur.pause();
        self.blur.set_value_from(self.blurred.opacity());
        self.blur.set_value_to(to);
        self.blur.reset();
        // It leaves the fade out by itself where animations are off.
        self.blur.play();
        if !animate {
            self.blur.skip();
        }
    }

    /// Puts `texture` up, fading from what was there if `animate`, and lets
    /// the old picture go afterward.
    fn show(&mut self, key: Key, texture: &gdk::Texture, animate: bool) {
        let picture = gtk::Picture::for_paintable(texture);
        picture.set_content_fit(gtk::ContentFit::Fill);
        picture.set_can_shrink(true);
        picture.set_accessible_role(gtk::AccessibleRole::Presentation);
        let fade = animate
            && self.shown.is_some()
            && gtk::Settings::default().is_none_or(|s| s.is_gtk_enable_animations());
        self.stack.set_transition_type(if fade {
            gtk::StackTransitionType::Crossfade
        } else {
            gtk::StackTransitionType::None
        });
        self.stack
            .set_transition_duration(if fade { FADE.as_millis() as u32 } else { 0 });
        self.stack.add_child(&picture);
        self.stack.set_visible_child(&picture);
        self.shown = Some(key);
        self.stale = false;
        let change = self.changes.get() + 1;
        self.changes.set(change);
        let (stack, changes) = (self.stack.downgrade(), self.changes.clone());
        let clear = move || {
            let Some(stack) = stack.upgrade() else { return };
            if changes.get() != change {
                return;
            }
            let shown = stack.visible_child();
            let mut child = stack.first_child();
            while let Some(widget) = child {
                child = widget.next_sibling();
                if shown.as_ref() != Some(&widget) {
                    stack.remove(&widget);
                }
            }
        };
        if fade {
            glib::timeout_add_local_once(FADE + Duration::from_millis(100), clear);
        } else {
            clear();
        }
        if !self.window.is_visible() {
            self.window.present();
        }
    }

    fn close(mut self) {
        for signal in self.signals.drain(..) {
            self.monitor.disconnect(signal);
        }
        self.window.destroy();
    }
}

/// A picture that could not be shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub path: PathBuf,
    pub why: Unusable,
}

/// For which screens, and from what on each output.
type Published = (bool, Vec<Shown>);
/// An output, and the picture on it with the file as it was.
type Shown = (String, Option<(Key, Option<Stamp>)>);

pub struct Desktop {
    input: relm4::Sender<Msg>,
    worker: Worker,
    /// Those given up on, until they end.
    stuck: Vec<Worker>,
    wanted: worker::Wanted,
    surfaces: Vec<Surface>,
    drawn: HashMap<Key, Rendered>,
    /// What could not be drawn, and the file as it was then.
    failed: HashMap<Key, (Unusable, Option<Stamp>)>,
    pending: HashSet<Key>,
    checking: bool,
    animate: bool,
    publish: bool,
    use_on_lock: bool,
    /// Whether niri shows the overview.
    overview: bool,
    /// Whether the wallpaper is one picture behind it all there.
    behind_overview: bool,
    /// What the copies were last made from.
    published: Option<Published>,
    /// Monitors whose name is waited for.
    unnamed: Vec<gdk::Monitor>,
    /// The files already complained about.
    said: HashSet<(PathBuf, Option<Stamp>)>,
}

fn pixels(monitor: &gdk::Monitor) -> (u32, u32) {
    let geometry = monitor.geometry();
    let side = |logical: i32| (f64::from(logical) * monitor.scale()).round().max(1.0) as u32;
    (side(geometry.width()), side(geometry.height()))
}

fn key(choice: Choice, size: (u32, u32), scale: f64, wanted: &Wanted) -> Key {
    if let Some(seed) = choice.generated {
        let spec = generated::Spec::new(size, scale, seed, wanted.accent);
        return Key {
            path: None,
            fit: Default::default(),
            color: BACKGROUND,
            size,
            generated: Some(spec.beside_bar(wanted.reserved)),
        };
    }
    let plain = choice.picture.is_none();
    Key {
        // For a color alone neither matters.
        size: if plain { (1, 1) } else { size },
        fit: if plain {
            Default::default()
        } else {
            choice.fit
        },
        color: choice.color,
        path: choice.picture,
        generated: None,
    }
}

fn start(input: &relm4::Sender<Msg>, wanted: &worker::Wanted) -> Worker {
    let done = input.clone();
    worker::start(wanted.clone(), move |result| {
        done.send(Msg::Wallpaper(Box::new(WallpaperMsg::Done(result))))
            .is_ok()
    })
}

impl Desktop {
    pub fn new(input: &relm4::Sender<Msg>) -> Self {
        let wanted = worker::Wanted::default();
        Self {
            input: input.clone(),
            worker: start(input, &wanted),
            stuck: Vec::new(),
            wanted,
            surfaces: Vec::new(),
            drawn: HashMap::new(),
            failed: HashMap::new(),
            pending: HashSet::new(),
            checking: false,
            animate: true,
            publish: false,
            use_on_lock: false,
            overview: false,
            behind_overview: false,
            published: None,
            unnamed: Vec::new(),
            said: HashSet::new(),
        }
    }

    /// Makes the surfaces and what they show match `wanted`.
    pub fn sync(&mut self, wanted: &Wanted) {
        self.animate = wanted.animate;
        self.publish = wanted.publish;
        self.use_on_lock = wanted.config.enabled && wanted.config.use_on_lock;
        self.behind_overview = wanted.config.in_overview_backdrop;
        let mut monitors: Vec<gdk::Monitor> = match gdk::Display::default() {
            Some(display) if wanted.config.enabled => display
                .monitors()
                .iter::<gdk::Monitor>()
                .filter_map(Result::ok)
                .collect(),
            _ => Vec::new(),
        };
        // An output's own settings go by its name, which comes a moment later.
        self.unnamed.retain(|monitor| monitors.contains(monitor));
        for monitor in &monitors {
            if monitor.connector().is_none() && !self.unnamed.contains(monitor) {
                let input = self.input.clone();
                monitor.connect_connector_notify(move |_| {
                    let _ = input.send(Msg::Wallpaper(Box::new(WallpaperMsg::Sync)));
                });
                self.unnamed.push(monitor.clone());
            }
        }
        monitors.retain(|monitor| monitor.connector().is_some());
        // With no display, or none that has a name yet, the copies stay: the lock
        // screen reads them when a display comes back.
        self.publish &= !(wanted.config.enabled && monitors.is_empty());
        let mut kept = Vec::new();
        for surface in self.surfaces.drain(..) {
            if monitors.contains(&surface.monitor) {
                kept.push(surface);
            } else {
                surface.close();
            }
        }
        self.surfaces = kept;
        for monitor in monitors {
            let connector = monitor.connector();
            let choice = wanted
                .config
                .choice(connector.as_deref(), wanted.dark, wanted.dirs);
            let key = key(choice, pixels(&monitor), monitor.scale(), wanted);
            match self.surfaces.iter_mut().find(|s| s.monitor == monitor) {
                Some(surface) => surface.wanted = key,
                None => {
                    let surface = Surface::new(&monitor, key, &self.input);
                    self.surfaces.push(surface);
                }
            }
        }
        self.blur();
        self.update();
    }

    /// The overview was opened or closed: behind it the wallpaper is blurred.
    pub fn set_overview(&mut self, open: bool) {
        if self.overview != open {
            self.overview = open;
            self.blur();
        }
    }

    /// Where each workspace has the wallpaper to itself, it stays as it is:
    /// those are small pictures of the desktop.
    fn blur(&self) {
        for surface in &self.surfaces {
            let fade = self.animate && surface.shown.is_some();
            surface.set_blur(self.overview && self.behind_overview, fade);
        }
    }

    /// Draws what is missing and shows what is there.
    fn update(&mut self) {
        let wanted: HashSet<&Key> = self.surfaces.iter().map(|s| &s.wanted).collect();
        self.drawn.retain(|key, _| wanted.contains(key));
        self.failed.retain(|key, _| wanted.contains(key));
        // What is asked for and no longer wanted is not drawn at all.
        self.wanted.set(wanted.iter().map(|key| (*key).clone()));
        let missing: Vec<Key> = wanted
            .into_iter()
            .filter(|key| {
                !self.drawn.contains_key(key)
                    && !self.failed.contains_key(key)
                    && !self.pending.contains(key)
            })
            .cloned()
            .collect();
        for key in missing {
            self.pending.insert(key.clone());
            // The thread lives as long as this end of the channel.
            self.worker.send(Job::Render(key));
        }
        for surface in &mut self.surfaces {
            // A file that cannot be shown leaves the color.
            let target = if self.failed.contains_key(&surface.wanted) {
                Key {
                    path: None,
                    size: (1, 1),
                    fit: Default::default(),
                    color: surface.wanted.color,
                    generated: None,
                }
            } else {
                surface.wanted.clone()
            };
            if surface.shown.as_ref() == Some(&target) && !surface.stale {
                continue;
            }
            let drawing = target.path.is_some() || target.generated.is_some();
            let texture = match self.drawn.get(&target) {
                Some(drawn) => drawn.texture.clone(),
                None if !drawing => Canvas::plain(1, 1, target.color).texture(),
                None => continue,
            };
            let blurred = self.drawn.get(&target).and_then(|d| d.blurred.as_ref());
            surface.blurred.set_paintable(blurred);
            surface.show(target, &texture, self.animate);
        }
        self.publish_copies();
    }

    /// What came back from the thread. A failure that has not been told of yet
    /// is returned.
    pub fn done(&mut self, done: Done) -> Option<Failure> {
        match done {
            Done::Skipped(key) => {
                self.pending.remove(&key);
                // It may be wanted again by now.
                self.update();
                None
            }
            Done::Rendered(key, result) => {
                self.pending.remove(&key);
                let failure = match *result {
                    Ok(rendered) => {
                        if let Some(path) = &key.path {
                            self.said.retain(|(said, _)| said != path);
                        }
                        // A file rewritten under the same name is drawn again.
                        for surface in &mut self.surfaces {
                            if surface.shown.as_ref() == Some(&key) {
                                surface.stale = true;
                            }
                        }
                        self.published = None;
                        // It may have been given up on.
                        self.failed.remove(&key);
                        self.drawn.insert(key, rendered);
                        None
                    }
                    Err((why, stamp)) => self.fail(key, why, stamp),
                };
                self.update();
                failure
            }
            Done::Changed(paths) => {
                self.checking = false;
                if !paths.is_empty() {
                    let kept =
                        |key: &Key| key.path.as_ref().is_none_or(|path| !paths.contains(path));
                    // The old picture stays up until the new one is drawn.
                    self.drawn.retain(|key, _| kept(key));
                    self.failed.retain(|key, _| kept(key));
                    self.update();
                }
                None
            }
        }
    }

    /// Notes that `key` cannot be shown. The failure is returned if it has not
    /// been told of yet.
    fn fail(&mut self, key: Key, why: Unusable, stamp: Option<Stamp>) -> Option<Failure> {
        let path = key.path.clone();
        let wanted = self.surfaces.iter().any(|s| s.wanted == key);
        self.published = None;
        self.failed.insert(key, (why.clone(), stamp));
        // Not of a preview that has been passed over.
        path.filter(|_| wanted)
            .filter(|path| self.said.insert((path.clone(), stamp)))
            .map(|path| Failure { path, why })
    }

    /// Goes on with another thread when the one there is takes too long.
    fn replace_worker(&mut self) -> Option<Failure> {
        self.stuck.retain(|worker| !worker.finished());
        if self.stuck.len() >= MOST_STUCK {
            return None;
        }
        let overdue = self.worker.overdue()?;
        let old = std::mem::replace(&mut self.worker, start(&self.input, &self.wanted));
        old.give_up();
        self.stuck.push(old);
        // What was waiting is asked for again.
        self.pending.clear();
        self.published = None;
        let failure = match overdue {
            Overdue::Render(key, stamp) => {
                self.checking = false;
                self.fail(key, Unusable::TooSlow, stamp)
            }
            // A check stays open: the next one would wait as long.
            Overdue::Other => {
                log::warn!("a file of the wallpaper's does not answer");
                None
            }
        };
        self.update();
        failure
    }

    /// Once a second: looks whether a file in use has changed, gone or come
    /// back, and whether the drawing gets anywhere.
    pub fn check(&mut self) -> Option<Failure> {
        let failure = self.replace_worker();
        self.check_files();
        failure
    }

    fn check_files(&mut self) {
        if self.checking {
            return;
        }
        let drawn = self
            .drawn
            .iter()
            .map(|(key, drawn)| (&key.path, drawn.stamp));
        let failed = self
            .failed
            .iter()
            .map(|(key, (_, stamp))| (&key.path, *stamp));
        let files: HashSet<(PathBuf, Option<Stamp>)> = drawn
            .chain(failed)
            .filter_map(|(path, stamp)| Some((path.clone()?, stamp)))
            .collect();
        if !files.is_empty() {
            self.checking = self.worker.send(Job::Check(files.into_iter().collect()));
        }
    }

    /// Why `connector`'s picture is not on screen.
    pub fn problem(&self, connector: &str) -> Option<String> {
        let surface = self
            .surfaces
            .iter()
            .find(|s| s.monitor.connector().as_deref() == Some(connector))?;
        let (why, _) = self.failed.get(&surface.wanted)?;
        Some(why.to_string())
    }

    /// Leaves the lock screen its copies, once every output has
    /// what it is to show.
    fn publish_copies(&mut self) {
        let settled = self
            .surfaces
            .iter()
            .all(|s| self.drawn.contains_key(&s.wanted) || self.failed.contains_key(&s.wanted));
        if !self.publish || !settled {
            return;
        }
        let outputs: Vec<Shown> = self
            .surfaces
            .iter()
            .filter_map(|s| {
                let connector = s.monitor.connector()?.to_string();
                // A color or a failure has nothing to copy.
                let drawn = self
                    .drawn
                    .get(&s.wanted)
                    .filter(|_| s.wanted.path.is_some() || s.wanted.generated.is_some());
                Some((connector, drawn.map(|d| (s.wanted.clone(), d.stamp))))
            })
            .collect();
        let shown = (self.use_on_lock, outputs);
        if self.published.as_ref() == Some(&shown) {
            return;
        }
        // Only a picture is copied: the screen draws the generated one.
        let soft = |entry: &Option<(Key, Option<Stamp>)>| -> Option<Canvas> {
            let (key, _) = entry.as_ref().filter(|(key, _)| key.path.is_some())?;
            Some(self.drawn.get(key)?.soft.clone())
        };
        let outputs = &shown.1;
        let first = outputs.first().and_then(|(_, entry)| soft(entry));
        let lock_dir = backdrop::lock_directory(
            std::env::var_os("XDG_CACHE_HOME").as_deref(),
            std::env::var_os("HOME").as_deref(),
        );
        let lock = lock_dir.map(|dir| {
            let mut files: Vec<(String, Option<Canvas>)> = outputs
                .iter()
                .filter_map(|(connector, entry)| {
                    let canvas = soft(entry).filter(|_| self.use_on_lock);
                    Some((backdrop::lock_file(connector)?, canvas))
                })
                .collect();
            let all = first.clone().filter(|_| self.use_on_lock);
            files.push((backdrop::LOCK_FILE.into(), all));
            (dir, files)
        });
        self.worker.send(Job::Publish(Copies { lock }));
        self.published = Some(shown);
    }
}
