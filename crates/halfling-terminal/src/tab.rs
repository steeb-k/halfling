//! One tab: a VTE terminal and what runs in it.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::{gdk, gio, glib, pango};
use halfling_config::{Accent, CursorShape, Terminal as Config};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use vte::prelude::*;

use crate::child::{self, Account};
use crate::hold::Held;
use crate::line::keeping_utf8;
use crate::logic;
use crate::theme::{self, rgba};

/// A command that fails sooner than this leaves its tab, so that what it said
/// can be read.
const TOO_SOON: Duration = Duration::from_secs(2);

/// Output this recent counts as still coming. VTE looks for it ten times a
/// second while hidden.
const PRINTING: Duration = Duration::from_millis(300);

/// PCRE2's flags: VTE insists on multiline.
const CASELESS: u32 = 0x0000_0008;
const MULTILINE: u32 = 0x0000_0400;
const UTF: u32 = 0x0008_0000;

const LINK: &str = r#"(?:(?:https?|ftp)://|mailto:)[^\s"'<>]*[^\s"'<>.,;:!?()\[\]{}]"#;

/// Starts a program only the reading of which is wanted: no shell, its own
/// environment, nothing inherited.
const SPAWN_NO_PARENT_ENVIRONMENT: u32 = 1 << 25;

/// What systemd gives the session's services, before any wrapper adds to it.
fn session_environment() -> Option<Vec<String>> {
    let answer = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)
        .and_then(|bus| {
            bus.call_sync(
                Some("org.freedesktop.systemd1"),
                "/org/freedesktop/systemd1",
                "org.freedesktop.DBus.Properties",
                "Get",
                Some(&("org.freedesktop.systemd1.Manager", "Environment").to_variant()),
                None,
                gio::DBusCallFlags::NO_AUTO_START,
                500,
                gio::Cancellable::NONE,
            )
        })
        .inspect_err(|error| log::debug!("no session environment: {error}"))
        .ok()?;
    answer.child_value(0).as_variant()?.get()
}

pub struct Tab {
    pub terminal: vte::Terminal,
    /// What goes in the tab's page.
    pub widget: gtk::ScrolledWindow,
    pub child: Cell<Option<i32>>,
    /// Its program is over, or never started.
    pub dead: Cell<bool>,
    pub given_name: RefCell<Option<String>>,
    started: Cell<Instant>,
    /// Something has been printed.
    pub spoke: Cell<bool>,
    printed: Cell<Option<Instant>>,
    link_tag: Cell<i32>,
    copy_on_select: Cell<bool>,
    /// The selection changed since it was last copied.
    selection_changed: Cell<bool>,
    copied: RefCell<Option<Box<dyn Fn()>>>,
}

impl Tab {
    pub fn new(config: &Config) -> Rc<Self> {
        let terminal = vte::Terminal::new();
        terminal.set_hexpand(true);
        terminal.set_vexpand(true);
        // The scrolled window scrolls, smoothly and kinetically.
        terminal.set_enable_fallback_scrolling(false);
        terminal.set_scroll_unit_is_pixels(true);
        terminal.set_scroll_on_output(false);
        terminal.set_scroll_on_keystroke(true);
        terminal.set_mouse_autohide(true);
        terminal.set_allow_hyperlink(true);
        terminal.update_property(&[gtk::accessible::Property::Label("Terminal")]);
        let widget = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&terminal)
            .build();
        let tab = Rc::new(Self {
            terminal,
            widget,
            child: Cell::default(),
            dead: Cell::default(),
            given_name: RefCell::default(),
            started: Cell::new(Instant::now()),
            spoke: Cell::default(),
            printed: Cell::default(),
            link_tag: Cell::new(-1),
            copy_on_select: Cell::new(false),
            selection_changed: Cell::new(false),
            copied: RefCell::default(),
        });
        tab.follow_selection();
        match vte::Regex::for_match(LINK, CASELESS | MULTILINE | UTF) {
            Ok(regex) => {
                let tag = tab.terminal.match_add_regex(&regex, 0);
                tab.terminal.match_set_cursor_name(tag, "pointer");
                tab.link_tag.set(tag);
            }
            Err(error) => log::warn!("links are not found: {error}"),
        }
        let weak = Rc::downgrade(&tab);
        tab.terminal.connect_contents_changed(move |terminal| {
            if let Some(tab) = weak.upgrade() {
                // VTE says so once for the empty screen as well.
                if terminal.cursor_position() != (0, 0) {
                    tab.spoke.set(true);
                }
                tab.printed.set(Some(Instant::now()));
            }
        });
        // The text of an OSC 8 link can say anything; this says where it goes.
        // The menu says it too, and must not be covered.
        tab.terminal.connect_hyperlink_hover_uri_notify(|terminal| {
            let menu = std::iter::successors(terminal.first_child(), |w| w.next_sibling())
                .any(|child| child.is::<gtk::Popover>() && child.is_visible());
            let link = terminal.hyperlink_hover_uri().filter(|_| !menu);
            terminal.set_tooltip_text(link.map(|link| logic::clean(&link)).as_deref());
        });
        tab.configure(config);
        tab
    }

    /// Copies a selection to the clipboard when the button that made it is let
    /// go, so that dragging does not copy at every motion.
    ///
    /// Not a click gesture: VTE claims the press that starts a selection, which
    /// denies every other gesture on the terminal, and a denied gesture hears
    /// of no release. A legacy controller sees the raw event whatever the
    /// gestures decide; the check waits until VTE has handled the release too.
    fn follow_selection(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.terminal.connect_selection_changed(move |_| {
            if let Some(tab) = weak.upgrade() {
                tab.selection_changed.set(true);
            }
        });
        let release = gtk::EventControllerLegacy::new();
        release.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        release.connect_event(move |_, event| {
            let primary = event.event_type() == gdk::EventType::ButtonRelease
                && event
                    .downcast_ref::<gdk::ButtonEvent>()
                    .is_some_and(|button| button.button() == gdk::BUTTON_PRIMARY);
            if primary {
                let weak = weak.clone();
                glib::idle_add_local_once(move || {
                    let Some(tab) = weak.upgrade() else { return };
                    let changed = tab.selection_changed.replace(false);
                    if logic::copies_selection(
                        tab.copy_on_select.get(),
                        changed,
                        tab.terminal.has_selection(),
                    ) {
                        tab.copy();
                    }
                });
            }
            glib::Propagation::Proceed
        });
        self.terminal.add_controller(release);
    }

    /// Copies the selection as text. Whether there was one: an empty selection
    /// copies nothing and leaves the clipboard as it was.
    pub fn copy(&self) -> bool {
        if !self.terminal.has_selection() {
            return false;
        }
        self.terminal.copy_clipboard_format(vte::Format::Text);
        if let Some(copied) = &*self.copied.borrow() {
            copied();
        }
        true
    }

    /// Has it told when it copies, by hand or on selecting.
    pub fn on_copied(&self, copied: impl Fn() + 'static) {
        self.copied.replace(Some(Box::new(copied)));
    }

    /// Makes a program that is printing wait, for as long as the result lives.
    /// One that is quiet is left alone: the user may have stopped it.
    pub fn hold(&self) -> Option<Held> {
        self.printed
            .get()
            .filter(|at| at.elapsed() < PRINTING)
            .and_then(|_| Held::new(self.terminal.pty()?.fd()))
    }

    pub fn configure(&self, config: &Config) {
        let terminal = &self.terminal;
        let mut font = pango::FontDescription::new();
        font.set_family(&logic::font_families(&config.font));
        font.set_size(config.font_size as i32 * pango::SCALE);
        terminal.set_font(Some(&font));
        terminal.set_cursor_shape(match config.cursor_shape {
            CursorShape::Block => vte::CursorShape::Block,
            CursorShape::Ibeam => vte::CursorShape::Ibeam,
            CursorShape::Underline => vte::CursorShape::Underline,
        });
        terminal.set_cursor_blink_mode(if config.cursor_blink {
            vte::CursorBlinkMode::On
        } else {
            vte::CursorBlinkMode::Off
        });
        terminal.set_bold_is_bright(config.bold_is_bright);
        self.copy_on_select.set(config.copy_on_select);
        terminal.set_scrollback_lines(if config.scrollback_unlimited {
            -1
        } else {
            config.scrollback.into()
        });
    }

    /// `opacity` is that of the background alone, in percent.
    pub fn color(&self, config: &Config, accent: Accent, dark: bool, opacity: u32) {
        let palette = theme::palette(config, dark);
        let foreground = rgba(palette.foreground);
        let mut background = rgba(palette.background);
        background.set_alpha(opacity as f32 / 100.0);
        let colors = palette.colors.map(rgba);
        let colors: Vec<&gdk::RGBA> = colors.iter().collect();
        self.terminal
            .set_colors(Some(&foreground), Some(&background), &colors);
        let mark = accent.mark_color(dark);
        let (accent, over) = (rgba(&accent.hex()), rgba(accent.foreground()));
        // A thin cursor needs a darker shade of a light accent to be seen.
        let thin = config.cursor_shape != CursorShape::Block;
        // A theme's own cursor is drawn as its maker chose, over the background.
        let (cursor, cursor_text) = match palette.cursor {
            Some(own) => (rgba(own), rgba(palette.background)),
            None if thin => {
                let [r, g, b] = mark;
                (rgba(&format!("#{r:02x}{g:02x}{b:02x}")), over)
            }
            None => (accent, over),
        };
        self.terminal.set_color_cursor(Some(&cursor));
        self.terminal
            .set_color_cursor_foreground(Some(&cursor_text));
        self.terminal.set_color_highlight(Some(&accent));
        self.terminal.set_color_highlight_foreground(Some(&over));
    }

    /// Runs the configured command, or fish, or the login shell, in `directory`.
    pub fn start(self: &Rc<Self>, command: &[String], account: &Account, directory: &Path) {
        let fish = child::find_fish(std::env::var_os("PATH").as_deref(), child::runnable);
        let launch = child::launch(command, fish.as_deref(), account, child::runnable);
        if let Some(notice) = &launch.notice {
            self.say(notice);
        }
        let shell = match launch.argv.first() {
            Some(program) if command.is_empty() => program.clone(),
            _ => child::launch(&[], fish.as_deref(), account, child::runnable)
                .argv
                .remove(0),
        };
        let environment = child::environment(
            std::env::vars_os(),
            session_environment().as_deref(),
            account,
            &shell,
            option_env!("GDK_PIXBUF_MODULE_FILE"),
        );
        let argv: Vec<&str> = launch.argv.iter().map(String::as_str).collect();
        let environment: Vec<&str> = environment.iter().map(String::as_str).collect();
        self.started.set(Instant::now());
        let weak = Rc::downgrade(self);
        let program = argv[0].to_owned();
        // VTE turns on UTF-8 input on a line it is given. Left to itself it takes
        // the line after the program has started, and a shell that was quicker
        // turns it off again.
        let pty = match vte::Pty::new_sync(vte::PtyFlags::DEFAULT, gio::Cancellable::NONE) {
            Ok(pty) => pty,
            Err(error) => {
                self.dead.set(true);
                self.say(&format!("{program} could not be started: {error}"));
                return;
            }
        };
        self.terminal.set_pty(Some(&pty));
        pty.spawn_async(
            directory.to_str(),
            &argv,
            &environment,
            glib::SpawnFlags::SEARCH_PATH
                | glib::SpawnFlags::from_bits_retain(SPAWN_NO_PARENT_ENVIRONMENT),
            || {},
            -1,
            gio::Cancellable::NONE,
            move |result| {
                let Some(tab) = weak.upgrade() else { return };
                match result {
                    Ok(pid) => {
                        tab.child.set(Some(pid.0));
                        tab.terminal.watch_child(pid);
                    }
                    Err(error) => {
                        tab.dead.set(true);
                        tab.terminal.set_pty(None::<&vte::Pty>);
                        tab.say(&format!("{program} could not be started: {error}"));
                    }
                }
            },
        );
    }

    /// halfling's own words, on the screen; the program is not told.
    pub fn say(&self, text: &str) {
        let line = format!("\r\n[{}]\r\n", logic::clean(text));
        self.terminal.feed(line.as_bytes());
    }

    /// Whether the tab is to stay after its program ended with `status`.
    pub fn ended(&self, status: i32) -> bool {
        self.child.set(None);
        self.dead.set(true);
        let stays = status != 0 && self.started.get().elapsed() < TOO_SOON;
        if stays {
            self.say("The command failed at once. Close the tab with Ctrl+Shift+W.");
        }
        stays
    }

    /// The process group in the foreground of the terminal.
    pub fn foreground(&self) -> Option<i32> {
        let pty = self.terminal.pty()?;
        let group = rustix::termios::tcgetpgrp(pty.fd()).ok()?;
        Some(group.as_raw_nonzero().get())
    }

    pub fn busy(&self) -> bool {
        !self.dead.get() && logic::ask_before_close(self.child.get(), self.foreground())
    }

    /// Where the shell says it is, if it says (OSC 7).
    pub fn reported_directory(&self) -> Option<PathBuf> {
        let uri = self.terminal.current_directory_uri()?;
        logic::local_path(&uri, &glib::host_name())
    }

    /// Where the tab's process is seen to be, for a shell that does not say.
    pub fn process_directory(&self) -> Option<PathBuf> {
        std::fs::read_link(format!("/proc/{}/cwd", self.child.get()?)).ok()
    }

    pub fn title(&self, home: &Path) -> String {
        let reported = self.terminal.window_title();
        let directory = self
            .reported_directory()
            .or_else(|| self.process_directory());
        logic::tab_title(
            self.given_name.borrow().as_deref(),
            reported.as_deref(),
            directory.as_deref(),
            home,
        )
    }

    /// The link under a point of the terminal: an OSC 8 one, or an address in
    /// the text.
    pub fn link_at(&self, x: f64, y: f64) -> Option<String> {
        if let Some(link) = self.terminal.check_hyperlink_at(x, y) {
            return Some(link.into());
        }
        let (found, tag) = self.terminal.check_match_at(x, y);
        (tag == self.link_tag.get())
            .then(|| found.map(Into::into))
            .flatten()
    }

    /// Sets what the find bar looks for, and goes to the next one up.
    pub fn search(&self, text: &str) {
        let regex = (!text.is_empty())
            .then(|| {
                let pattern = glib::Regex::escape_string(text);
                vte::Regex::for_search(&pattern, CASELESS | MULTILINE | UTF).ok()
            })
            .flatten();
        self.terminal.search_set_regex(regex.as_ref(), 0);
        self.terminal.search_set_wrap_around(true);
        if regex.is_some() {
            self.terminal.search_find_previous();
        }
    }

    /// Whether the program has asked for bracketed paste. VTE does not say, but
    /// pasting nothing makes it send the two brackets if so. Another line, with
    /// nothing at its end, is plugged in for that, so that the program sees
    /// none of it. (Not no line at all: VTE 0.84 crashes on that.)
    ///
    /// To be called right after a frame: changing lines drops output that VTE has
    /// read and not yet shown, and then there is none.
    pub fn bracketed_paste(&self) -> bool {
        let Some(pty) = self.terminal.pty() else {
            return false;
        };
        // An earlier paste still on its way would be cut short: ask instead.
        let line = pty.fd();
        let mut line = [PollFd::new(&line, PollFlags::OUT)];
        let now = Timespec::default();
        if !matches!(poll(&mut line, Some(&now)), Ok(1..)) {
            return false;
        }
        let sent = Rc::new(Cell::new(false));
        let seen = sent.clone();
        let Ok(nowhere) = vte::Pty::new_sync(vte::PtyFlags::DEFAULT, gio::Cancellable::NONE) else {
            return false;
        };
        keeping_utf8(pty.fd(), || {
            self.terminal.set_pty(Some(&nowhere));
            let handler = self.terminal.connect_commit(move |_, _, length| {
                if length > 0 {
                    seen.set(true);
                }
            });
            self.terminal.paste_text("");
            self.terminal.disconnect(handler);
            self.terminal.set_pty(Some(&pty));
        });
        sent.get()
    }
}
