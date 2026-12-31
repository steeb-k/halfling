//! What the shell does for the wallpaper: what each output shows, the browser
//! and `halflingctl wallpaper`.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use halfling_config::capture::Dirs;
use halfling_config::edit;
use halfling_config::wallpaper::{
    DEFAULT_DIRECTORIES, Fit, GENERATED, NO_PICTURE, Pick, Selection, packaged_directory,
    parse_color, reserved, string_array,
};
use halfling_ipc::Response;
use halfling_ipc::wallpaper::{WallpaperAction, WallpaperShown, WallpaperStatus, WallpaperStep};
use halfling_screen::picture::{self, Unusable};
use halfling_services::notifications::{Post, Slot};
use halfling_services::wallpaper::{Places, Step, folder_pictures, step};
use relm4::adw;

use super::{Msg, Shell};
use crate::panels::Panel;
use crate::wallpaper::browser::{Browser, BrowserMsg, Opening};
use crate::wallpaper::{Desktop, Done, Failure, Wanted};

/// `set` waits no longer than this for a picture to be looked at.
const LONGEST_LOOK: Duration = Duration::from_secs(10);

#[derive(Debug)]
pub enum WallpaperMsg {
    /// Something the screens go by has changed.
    Sync,
    /// Back from the thread that draws.
    Done(Done),
    Browser(BrowserMsg),
    /// The folder chooser is closed.
    Folder(Option<PathBuf>),
    /// A picture for `set` or `next` has been looked at, or why it cannot be
    /// used.
    Chosen(Result<Selection, String>, mpsc::Sender<Response>, bool),
}

pub(super) struct State {
    pub desktop: Desktop,
    pub browser: Browser,
    /// What the browser shows without having kept it.
    preview: Option<Selection>,
}

impl State {
    pub fn new(input: &relm4::Sender<Msg>) -> Self {
        Self {
            desktop: Desktop::new(input),
            browser: Browser::new(input),
            preview: None,
        }
    }
}

fn message(input: &relm4::Sender<Msg>, message: WallpaperMsg) {
    // Fails only during shutdown.
    let _ = input.send(Msg::Wallpaper(Box::new(message)));
}

/// Light and dark have pictures of their own.
pub(super) fn watch_style(input: &relm4::Sender<Msg>) {
    let input = input.clone();
    adw::StyleManager::default().connect_dark_notify(move |_| message(&input, WallpaperMsg::Sync));
}

fn monitors() -> Vec<gdk::Monitor> {
    gdk::Display::default()
        .map(|display| {
            display
                .monitors()
                .iter::<gdk::Monitor>()
                .filter_map(Result::ok)
                .collect()
        })
        .unwrap_or_default()
}

fn connectors() -> Vec<String> {
    let mut connectors: Vec<String> = monitors()
        .iter()
        .filter_map(|monitor| monitor.connector().map(Into::into))
        .collect();
    connectors.sort();
    connectors
}

/// The XDG data directories, and the one the packaged pictures are in.
fn data_directories(packaged: Option<&Path>) -> Vec<PathBuf> {
    let listed = std::env::var_os("XDG_DATA_DIRS")
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let mut data: Vec<PathBuf> = std::env::split_paths(&listed).collect();
    let own = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/share")));
    data.extend(own);
    // `share/backgrounds/halfling`.
    data.extend(
        packaged
            .and_then(Path::parent)
            .and_then(Path::parent)
            .map(Path::to_owned),
    );
    data
}

/// Blocks: an error unless `path` can be shown.
fn usable(path: &Path) -> Result<(), String> {
    picture::render(path, Fit::Fill, (8, 8), [0; 3], 1.0)
        .map(drop)
        .map_err(|error| format!("{}: {error}", path.display()))
}

/// Where the browser looks for `wallpaper.directories`.
fn places(directories: &[String]) -> Places {
    let dirs = Dirs::from_env();
    Places::new(
        directories,
        DEFAULT_DIRECTORIES,
        dirs.pictures.as_deref(),
        &data_directories(packaged_directory().as_deref()),
        |folder| dirs.expand(folder),
    )
}

fn error(message: impl Into<String>) -> Response {
    Response::Error {
        message: message.into(),
    }
}

impl Shell {
    /// Brings the screens in line with the config and any preview.
    pub(super) fn sync_wallpaper(&mut self) {
        let mut config = self.config.wallpaper.clone();
        if let Some(preview) = &self.wallpaper.preview {
            preview.apply_to(&mut config);
        }
        self.wallpaper.desktop.sync(&Wanted {
            config: &config,
            dark: adw::StyleManager::default().is_dark(),
            dirs: &Dirs::from_env(),
            accent: self.config.appearance.accent,
            reserved: reserved(&self.config.bar, self.bar_visible()),
            animate: !self.session_lock.is_locked(),
            publish: self.wallpaper.preview.is_none(),
        });
    }

    /// Closes the browser, and takes back what it was previewing.
    pub(super) fn close_wallpapers(&mut self) {
        self.wallpaper.browser.hide();
        if self.wallpaper.preview.take().is_some() {
            self.sync_wallpaper();
        }
    }

    fn show_wallpapers(&mut self) {
        if self.session_lock.is_locked() || self.wallpaper.browser.visible() {
            return;
        }
        self.close_others(Panel::Wallpapers);
        let config = self.config.wallpaper.clone();
        let dirs = Dirs::from_env();
        let places = places(&config.directories);
        self.wallpaper.browser.show(Opening {
            config,
            dark: adw::StyleManager::default().is_dark(),
            outputs: connectors(),
            places,
            dirs,
            accent: self.config.appearance.accent,
        });
        // Critical popups stay above it.
        self.popups.raise();
    }

    pub(super) fn wallpaper_asked(&mut self, asked: WallpaperMsg) {
        match asked {
            WallpaperMsg::Sync => self.sync_wallpaper(),
            WallpaperMsg::Done(done) => {
                if let Some(failure) = self.wallpaper.desktop.done(done) {
                    self.wallpaper_failed(&failure);
                }
            }
            WallpaperMsg::Browser(asked) => self.browser_asked(asked),
            WallpaperMsg::Folder(folder) => {
                if let Some(folder) = folder {
                    self.add_wallpaper_folder(&folder);
                }
                self.show_wallpapers();
            }
            WallpaperMsg::Chosen(chosen, reply, tell) => {
                let response = chosen
                    .and_then(|selection| {
                        let path = match &selection.pick {
                            Some(Pick::Both(path) | Pick::Dark(path)) => path.clone(),
                            _ => String::new(),
                        };
                        self.keep_wallpaper(&selection)?;
                        Ok(if tell {
                            Response::WallpaperSet { path }
                        } else {
                            Response::Ok
                        })
                    })
                    .unwrap_or_else(error);
                // The client may have given up.
                let _ = reply.send(response);
            }
        }
    }

    fn browser_asked(&mut self, asked: BrowserMsg) {
        // A second click may still arrive once it has closed.
        if !self.wallpaper.browser.visible() {
            return;
        }
        match asked {
            BrowserMsg::Preview(selection) => {
                self.wallpaper.preview = Some(selection).filter(|s| !s.is_empty());
                self.sync_wallpaper();
            }
            BrowserMsg::Apply(selection) => {
                self.wallpaper.browser.hide();
                self.wallpaper.preview = None;
                if let Err(message) = self.keep_wallpaper(&selection) {
                    log::warn!("{message}");
                    self.wallpaper_notice("Wallpaper Was Not Changed", message);
                }
                self.sync_wallpaper();
            }
            BrowserMsg::Cancel | BrowserMsg::FocusLost => self.close_wallpapers(),
            BrowserMsg::AddFolder => {
                // The browser is on the overlay layer, above any window.
                self.close_wallpapers();
                let input = self.input.clone();
                let dialog = gtk::FileDialog::builder()
                    .title("Add a Folder of Wallpapers")
                    .modal(false)
                    .build();
                dialog.select_folder(
                    None::<&gtk::Window>,
                    gio::Cancellable::NONE,
                    move |chosen| {
                        let folder = chosen.ok().and_then(|file| file.path());
                        message(&input, WallpaperMsg::Folder(folder));
                    },
                );
            }
            BrowserMsg::RemoveFolder(entry) => {
                let removed = edit::remove_wallpaper_folder(&self.paths, &entry)
                    .map_err(|error| error.to_string())
                    .and_then(|_| self.reload(false));
                if let Err(message) = removed {
                    log::warn!("{message}");
                    self.wallpaper_notice("Folder Was Not Removed", message);
                }
                self.refresh_wallpaper_folders();
            }
            BrowserMsg::AddStandardFolders => {
                self.add_wallpaper_folder(Path::new(DEFAULT_DIRECTORIES));
                self.refresh_wallpaper_folders();
            }
            BrowserMsg::OpenFolder(folder) => {
                let folder = folder.or_else(|| self.wallpaper.browser.folder());
                self.close_wallpapers();
                if let Some(folder) = folder {
                    self.open_in_files(&folder);
                }
            }
        }
    }

    /// Writes a choice to the user's config and applies it.
    fn keep_wallpaper(&mut self, selection: &Selection) -> Result<(), String> {
        if selection.is_empty() {
            return Ok(());
        }
        let edits = selection.edits(&self.config.wallpaper);
        edit::apply(&self.paths, &edits).map_err(|error| error.to_string())?;
        // The watcher would get there too, a moment later.
        self.reload(false)
    }

    fn refresh_wallpaper_folders(&mut self) {
        let directories = self.config.wallpaper.directories.clone();
        let places = places(&directories);
        self.wallpaper.browser.set_folders(directories, places);
    }

    fn add_wallpaper_folder(&mut self, folder: &Path) {
        let Some(folder) = folder.to_str() else {
            log::warn!("{}: not a name the config can hold", folder.display());
            return;
        };
        let mut directories = self.config.wallpaper.directories.clone();
        if directories.iter().any(|known| known == folder) {
            return;
        }
        directories.push(folder.to_owned());
        let done = edit::set(
            &self.paths,
            "wallpaper.directories",
            &string_array(&directories),
        )
        .map_err(|error| error.to_string())
        .and_then(|_| self.reload(false));
        if let Err(message) = done {
            log::warn!("{message}");
            self.wallpaper_notice("Folder Was Not Added", message);
        }
    }

    /// Once a second.
    pub(super) fn check_wallpaper(&mut self) {
        if let Some(failure) = self.wallpaper.desktop.check() {
            self.wallpaper_failed(&failure);
        }
    }

    fn wallpaper_notice(&self, summary: &str, body: String) {
        self.services.notifications.post(
            Slot::Wallpaper,
            Post {
                app_name: "Wallpaper",
                icon: "dialog-warning-symbolic",
                summary: summary.into(),
                body,
                ..Post::default()
            },
            |_| {},
        );
    }

    fn wallpaper_failed(&self, failure: &Failure) {
        let body = format!("{}: {}", failure.path.display(), failure.why);
        log::warn!("cannot show the wallpaper: {body}");
        self.wallpaper_notice("Wallpaper Cannot Be Shown", body);
    }

    fn wallpaper_status(&self) -> WallpaperStatus {
        let config = &self.config.wallpaper;
        let dark = adw::StyleManager::default().is_dark();
        let dirs = Dirs::from_env();
        let outputs = connectors()
            .into_iter()
            .map(|output| {
                let choice = config.choice(Some(&output), dark, &dirs);
                let generated = choice.generated.map(|_| GENERATED.to_owned());
                WallpaperShown {
                    path: generated.or(choice.picture.map(|path| path.display().to_string())),
                    fit: choice.fit.name().into(),
                    color: {
                        let [r, g, b] = choice.color;
                        format!("#{r:02x}{g:02x}{b:02x}")
                    },
                    problem: self.wallpaper.desktop.problem(&output),
                    output,
                }
            })
            .collect();
        WallpaperStatus {
            enabled: config.enabled,
            dark,
            outputs,
        }
    }

    /// The requests answered at once.
    pub(super) fn wallpaper_request(&mut self, action: WallpaperAction) -> Response {
        match action {
            WallpaperAction::Browse => {
                if self.wallpaper.browser.visible() {
                    self.close_wallpapers();
                } else {
                    self.show_wallpapers();
                }
                Response::Ok
            }
            WallpaperAction::Get => Response::Wallpaper(self.wallpaper_status()),
            WallpaperAction::Color(color) => {
                if parse_color(&color).is_none() {
                    return error(format!("`{color}` is not a color like #1e1e2e"));
                }
                let selection = Selection {
                    pick: Some(Pick::Both(NO_PICTURE.into())),
                    color: Some(color),
                    ..Selection::default()
                };
                match self.keep_wallpaper(&selection) {
                    Ok(()) => Response::Ok,
                    Err(message) => error(message),
                }
            }
            // Answered when the picture has been read, in `update`.
            WallpaperAction::Set { .. } | WallpaperAction::Step { .. } => {
                error("a wallpaper cannot be set here")
            }
        }
    }

    /// `set` and `next` read pictures first, on another thread.
    pub(super) fn wallpaper_later(
        &mut self,
        action: WallpaperAction,
        reply: mpsc::Sender<Response>,
    ) {
        let refuse = |reply: &mpsc::Sender<Response>, message: String| {
            let _ = reply.send(error(message));
        };
        let known = |output: &Option<String>| match output {
            Some(name) if !connectors().contains(name) => {
                Err(format!("there is no display `{name}`"))
            }
            _ => Ok(()),
        };
        let input = self.input.clone();
        match action {
            WallpaperAction::Set {
                path,
                output,
                fit,
                dark,
            } => {
                if let Err(message) = known(&output) {
                    return refuse(&reply, message);
                }
                let fit = match fit.as_deref().map(|name| (name, Fit::from_name(name))) {
                    None => None,
                    Some((_, Some(fit))) => Some(fit),
                    Some((name, None)) => {
                        return refuse(&reply, format!("`{name}` is not a fit"));
                    }
                };
                glib::spawn_future_local(async move {
                    let file = PathBuf::from(&path);
                    let looked = gio::spawn_blocking(move || usable(&file));
                    let chosen = glib::future_with_timeout(LONGEST_LOOK, looked)
                        .await
                        .map_err(|_| format!("{path}: {}", Unusable::TooSlow))
                        .and_then(|looked| {
                            looked.unwrap_or_else(|_| Err("the picture could not be read".into()))
                        })
                        .map(|()| Selection {
                            output,
                            pick: Some(if dark {
                                Pick::Dark(path)
                            } else {
                                Pick::Both(path)
                            }),
                            fit,
                            color: None,
                            seed: None,
                        });
                    message(&input, WallpaperMsg::Chosen(chosen, reply, false));
                });
            }
            WallpaperAction::Step {
                step: which,
                output,
            } => {
                if let Err(message) = known(&output) {
                    return refuse(&reply, message);
                }
                let shown = output.clone().or_else(|| connectors().into_iter().next());
                let current = self.config.wallpaper.choice(
                    shown.as_deref(),
                    adw::StyleManager::default().is_dark(),
                    &Dirs::from_env(),
                );
                let Some(current) = current.picture else {
                    return refuse(&reply, "there is no picture to go on from".into());
                };
                let which = match which {
                    WallpaperStep::Next => Step::Next,
                    WallpaperStep::Previous => Step::Previous,
                    WallpaperStep::Random => Step::Random(glib::random_int()),
                };
                let extensions = picture::extensions();
                glib::spawn_future_local(async move {
                    let looked = gio::spawn_blocking(move || {
                        let folder = current.parent().unwrap_or(Path::new("/"));
                        let mut pictures = folder_pictures(folder, &extensions);
                        // Past any that cannot be shown, each tried once at most.
                        let mut from = current.clone();
                        for _ in 0..pictures.len() {
                            let next = step(&pictures, Some(&from), which).cloned();
                            let Some(next) = next.filter(|next| *next != current) else {
                                break;
                            };
                            if usable(&next).is_ok() {
                                return Ok(next);
                            }
                            // A random pick is made again without the bad one;
                            // the others go on from it.
                            if matches!(which, Step::Random(_)) {
                                pictures.retain(|picture| *picture != next);
                            } else {
                                from = next;
                            }
                        }
                        Err(format!("there is no other picture in {}", folder.display()))
                    })
                    .await;
                    let chosen = looked
                        .unwrap_or_else(|_| Err("the folder could not be read".into()))
                        .and_then(|path| {
                            let path = path
                                .to_str()
                                .ok_or("that picture's name cannot be written down")?;
                            Ok(Selection {
                                output,
                                pick: Some(Pick::Both(path.to_owned())),
                                ..Selection::default()
                            })
                        });
                    message(&input, WallpaperMsg::Chosen(chosen, reply, true));
                });
            }
            _ => refuse(&reply, "not a request that waits".into()),
        }
    }
}
