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
    DEFAULT_DIRECTORIES, Fit, GENERATED, NO_PICTURE, Selection, packaged_directory, parse_color,
    reserved, string_array,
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
    /// An app has set the picture of the desktop's background setting, for
    /// example through the Wallpaper portal.
    Portal,
}

pub(super) struct State {
    pub desktop: Desktop,
    pub browser: Browser,
    /// What the browser shows without having kept it.
    preview: Option<Selection>,
    /// Watches the background setting other programs write; kept alive here.
    pub portal: Option<gio::Settings>,
    /// The picture last taken from it, to not take it twice.
    portal_taken: Option<String>,
}

impl State {
    pub fn new(input: &relm4::Sender<Msg>) -> Self {
        Self {
            desktop: Desktop::new(input),
            browser: Browser::new(input),
            preview: None,
            portal: None,
            portal_taken: None,
        }
    }
}

fn message(input: &relm4::Sender<Msg>, message: WallpaperMsg) {
    // Fails only during shutdown.
    let _ = input.send(Msg::Wallpaper(Box::new(message)));
}

/// The backdrop and the wallpaper halfling draws go with the style.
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

/// The desktop's background setting, which the Wallpaper portal writes when a
/// program says "Set as Background".
const BACKGROUND: &str = "org.gnome.desktop.background";

/// Follows changes of the background setting, if the desktop has it. What it
/// holds at the start is not looked at, so that an old choice made elsewhere
/// does not replace the one made here.
pub(super) fn watch_portal(input: &relm4::Sender<Msg>) -> Option<gio::Settings> {
    let schema = gio::SettingsSchemaSource::default()?.lookup(BACKGROUND, true)?;
    if !schema.has_key("picture-uri") {
        return None;
    }
    let settings = gio::Settings::new_full(&schema, None::<&gio::SettingsBackend>, None);
    for key in ["picture-uri", "picture-uri-dark"] {
        if schema.has_key(key) {
            let input = input.clone();
            settings.connect_changed(Some(key), move |_, _| message(&input, WallpaperMsg::Portal));
        }
    }
    Some(settings)
}

/// What to do about the background setting: the picture to show, as the
/// setting's text and as a path, or nothing. The light picture counts, and the
/// dark one only when there is no light one. Not a picture that was taken
/// already, not one that is not a file on this computer, and not the one that
/// is shown.
fn portal_choice(
    light: &str,
    dark: &str,
    taken: Option<&str>,
    shown: Option<&Path>,
) -> Option<(String, PathBuf)> {
    let uri = if light.is_empty() { dark } else { light };
    if uri.is_empty() || taken == Some(uri) {
        return None;
    }
    let (path, host) = glib::filename_from_uri(uri).ok()?;
    if host.is_some_and(|host| !host.is_empty() && host != "localhost") || !path.is_absolute() {
        return None;
    }
    (shown != Some(path.as_path())).then(|| (uri.to_owned(), path))
}

/// Whether a picture is in a place that is emptied: a cache, the runtime
/// directory or a temporary directory. Keeping it means copying it.
fn is_temporary(path: &Path, cache: Option<&Path>, runtime: Option<&Path>) -> bool {
    [
        cache,
        runtime,
        Some(Path::new("/tmp")),
        Some(Path::new("/var/tmp")),
    ]
    .into_iter()
    .flatten()
    .any(|place| path.starts_with(place))
}

/// Blocks: the picture to keep, as it is or copied to halfling's own data
/// directory, after seeing that it can be shown.
fn keep_portal_picture(path: PathBuf) -> Result<String, String> {
    usable(&path)?;
    let under = |name: &str, fallback: &str| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(fallback)))
    };
    let cache = under("XDG_CACHE_HOME", ".cache");
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    let kept = if is_temporary(&path, cache.as_deref(), runtime.as_deref()) {
        let folder = under("XDG_DATA_HOME", ".local/share")
            .ok_or("there is nowhere to keep the picture")?
            .join("halfling/wallpapers");
        std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |time| time.as_secs());
        let name = path.file_name().ok_or("the picture has no name")?;
        let target = folder.join(format!("{stamp}-{}", name.to_string_lossy()));
        std::fs::copy(&path, &target).map_err(|error| format!("{}: {error}", path.display()))?;
        target
    } else {
        path
    };
    kept.to_str()
        .map(str::to_owned)
        .ok_or_else(|| "that picture's name cannot be written down".into())
}

impl Shell {
    /// The background setting has changed: shows its picture on all displays,
    /// kept as any other choice.
    fn take_portal_picture(&mut self) {
        let Some(settings) = &self.wallpaper.portal else {
            return;
        };
        let read = |key: &str| {
            settings
                .settings_schema()
                .filter(|schema| schema.has_key(key))
                .map(|_| settings.string(key).to_string())
                .unwrap_or_default()
        };
        let shown = self
            .config
            .wallpaper
            .choice(
                connectors().first().map(String::as_str),
                adw::StyleManager::default().is_dark(),
                &Dirs::from_env(),
            )
            .picture;
        let Some((uri, path)) = portal_choice(
            &read("picture-uri"),
            &read("picture-uri-dark"),
            self.wallpaper.portal_taken.as_deref(),
            shown.as_deref(),
        ) else {
            return;
        };
        self.wallpaper.portal_taken = Some(uri);
        let input = self.input.clone();
        glib::spawn_future_local(async move {
            let kept = gio::spawn_blocking(move || keep_portal_picture(path)).await;
            let chosen = kept
                .unwrap_or_else(|_| Err("the picture could not be read".into()))
                .map(|path| Selection {
                    pick: Some(path),
                    ..Selection::default()
                });
            // Nobody waits for an answer.
            let (reply, _) = mpsc::channel();
            message(&input, WallpaperMsg::Chosen(chosen, reply, false));
        });
    }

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
            WallpaperMsg::Portal => self.take_portal_picture(),
            WallpaperMsg::Chosen(chosen, reply, tell) => {
                let response = chosen
                    .and_then(|selection| {
                        let path = selection.pick.clone().unwrap_or_default();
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
        WallpaperStatus { dark, outputs }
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
                    pick: Some(NO_PICTURE.into()),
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
            WallpaperAction::Set { path, output, fit } => {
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
                            pick: Some(path),
                            fit,
                            color: None,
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
                                pick: Some(path.to_owned()),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn choice(
        light: &str,
        dark: &str,
        taken: Option<&str>,
        shown: Option<&str>,
    ) -> Option<PathBuf> {
        portal_choice(light, dark, taken, shown.map(Path::new)).map(|(_, path)| path)
    }

    #[test]
    fn a_local_picture_is_taken() {
        assert_eq!(
            choice("file:///home/a/b%20c.png", "", None, None),
            Some(PathBuf::from("/home/a/b c.png"))
        );
    }

    #[test]
    fn the_dark_picture_counts_only_without_a_light_one() {
        assert_eq!(
            choice("", "file:///d.png", None, None),
            Some(PathBuf::from("/d.png"))
        );
        assert_eq!(
            choice("file:///l.png", "file:///d.png", None, None),
            Some(PathBuf::from("/l.png"))
        );
        assert_eq!(choice("", "", None, None), None);
    }

    #[test]
    fn what_is_not_a_local_picture_is_left() {
        for uri in [
            "https://example.org/a.png",
            "a.png",
            "file://host/a.png",
            "none",
        ] {
            assert_eq!(choice(uri, "", None, None), None, "{uri}");
        }
    }

    #[test]
    fn a_picture_is_taken_once_and_not_when_shown() {
        let uri = "file:///a.png";
        assert_eq!(choice(uri, "", Some(uri), None), None);
        assert_eq!(choice(uri, "", None, Some("/a.png")), None);
        assert!(choice(uri, "", Some("file:///b.png"), Some("/b.png")).is_some());
    }

    #[test]
    fn pictures_in_emptied_places_are_copied() {
        let cache = Some(Path::new("/home/a/.cache"));
        let runtime = Some(Path::new("/run/user/1000"));
        for path in [
            "/home/a/.cache/x.png",
            "/run/user/1000/doc/x.png",
            "/tmp/x.png",
        ] {
            assert!(is_temporary(Path::new(path), cache, runtime), "{path}");
        }
        for path in [
            "/home/a/.local/share/backgrounds/x.png",
            "/home/a/Pictures/x.png",
        ] {
            assert!(!is_temporary(Path::new(path), cache, runtime), "{path}");
        }
    }
}
