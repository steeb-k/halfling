//! The decisions, apart from the widgets that act on them. No display.

use std::path::{Path, PathBuf};

use gtk::{gdk, glib};
use halfling_config::{Position, Terminal, TerminalAnimation};
use std::time::{Duration, Instant};

use halfling_ipc::terminal::{HOLD_SECONDS, TerminalRequest};

use crate::anim::Style;

/// Whether a finished selection is copied to the clipboard: the setting is on,
/// the selection changed since the last copy, and something is still selected.
/// An empty selection never qualifies, so it cannot clear the clipboard.
pub fn copies_selection(enabled: bool, changed: bool, has_selection: bool) -> bool {
    enabled && changed && has_selection
}

/// The most tabs a request over the socket can add up to.
pub const MOST_TABS: usize = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Do {
    Nothing,
    Open {
        new_tab: bool,
    },
    Close,
    /// Shown, but the keyboard is elsewhere: take it.
    Refocus {
        new_tab: bool,
    },
    Preview,
    Quit,
    /// Start or renew the hold.
    Hold,
    Release,
    Refuse(&'static str),
    Unavailable(&'static str),
}

/// What a request comes to.
pub fn decide(
    request: TerminalRequest,
    enabled: bool,
    locked: bool,
    opening: bool,
    focused: bool,
) -> Do {
    use TerminalRequest as R;
    if locked && !request.allowed_locked() {
        return Do::Refuse("the session is locked");
    }
    if !enabled && !request.allowed_locked() {
        return Do::Unavailable("the dropdown terminal is turned off in Settings");
    }
    match request {
        R::Toggle if opening => Do::Close,
        R::Toggle => Do::Open { new_tab: false },
        R::Show if !opening => Do::Open { new_tab: false },
        R::Show if !focused => Do::Refocus { new_tab: false },
        R::Show => Do::Nothing,
        R::NewTab if !opening => Do::Open { new_tab: true },
        R::NewTab if !focused => Do::Refocus { new_tab: true },
        R::NewTab => Do::Open { new_tab: true },
        R::Hide => Do::Close,
        R::Preview => Do::Preview,
        R::Quit => Do::Quit,
        R::Hold => Do::Hold,
        R::Release => Do::Release,
    }
}

/// While the screen is captured the capture panel has the keyboard, and the
/// terminal must not take that for the user going elsewhere. The shell says so
/// and keeps saying it; what it said runs out, so a shell that dies or forgets
/// to say it is over cannot leave the terminal stuck.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Hold(Option<Instant>);

impl Hold {
    pub fn hold(&mut self, now: Instant) {
        self.0 = Some(now + Duration::from_secs(HOLD_SECONDS));
    }

    pub fn release(&mut self) {
        self.0 = None;
    }

    pub fn holds(&self, now: Instant) -> bool {
        self.0.is_some_and(|until| now < until)
    }
}

/// Whether losing the keyboard closes the terminal: it is asked for, it is
/// really lost, and nothing is holding it still.
/// The font families the terminal asks for: the chosen one, then Adwaita Mono
/// for what that has not. The Nerd Font symbols that prompts end and separate
/// their segments with are only about three quarters as tall as a row of IBM
/// Plex Mono; Adwaita Mono's fill it but for about a pixel at the top. It has
/// no icons, so those still come from the symbols font.
pub fn font_families(chosen: &str) -> String {
    format!("{chosen}, {FALLBACK_FONT}")
}

pub const FALLBACK_FONT: &str = "Adwaita Mono";

pub fn hides_on_focus_loss(setting: bool, active: bool, held: bool) -> bool {
    setting && !active && !held
}

/// The animation to use. Reduced motion turns a slide into a fade.
pub fn style(config: &Terminal, animations: bool) -> Style {
    match config.animation {
        TerminalAnimation::None => Style::None,
        TerminalAnimation::Slide if animations => Style::Slide {
            stiffness: config.stiffness.into(),
        },
        _ => Style::Fade,
    }
}

/// Whether to ask before pasting: only where lines would be run one by one.
/// The terminal turns other control characters into pictures of themselves.
pub fn ask_before_paste(text: &str, confirm: bool, bracketed: bool) -> bool {
    confirm && !bracketed && text.contains(['\n', '\r'])
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shortcut {
    Copy,
    Paste,
    NewTab,
    CloseTab,
    NextTab,
    PreviousTab,
    Find,
    ZoomIn,
    ZoomOut,
    ZoomReset,
}

/// The keys the terminal keeps for itself. Everything else, `Ctrl+Shift+R`
/// included, is the program's; `Shift+Page_Up` and `Down` are left to VTE,
/// which scrolls back with them.
pub fn shortcut(key: gdk::Key, ctrl: bool, shift: bool, alt: bool, logo: bool) -> Option<Shortcut> {
    use Shortcut as S;
    use gdk::Key as K;
    if alt || logo {
        return None;
    }
    let insert = matches!(key, K::Insert | K::KP_Insert);
    if insert && shift {
        return Some(S::Paste);
    }
    if !ctrl {
        return None;
    }
    let key = key.to_lower();
    match key {
        K::plus | K::equal | K::KP_Add => Some(S::ZoomIn),
        K::minus | K::KP_Subtract if !shift => Some(S::ZoomOut),
        K::_0 | K::KP_0 if !shift => Some(S::ZoomReset),
        K::Page_Down | K::KP_Page_Down if !shift => Some(S::NextTab),
        K::Page_Up | K::KP_Page_Up if !shift => Some(S::PreviousTab),
        K::c if shift => Some(S::Copy),
        K::v if shift => Some(S::Paste),
        K::t if shift => Some(S::NewTab),
        K::w if shift => Some(S::CloseTab),
        K::f if shift => Some(S::Find),
        _ => None,
    }
}

/// Closing asks first if something other than what the tab started is in the
/// foreground.
pub fn ask_before_close(child: Option<i32>, foreground: Option<i32>) -> bool {
    matches!((child, foreground), (Some(child), Some(front)) if child != front)
}

/// The tab after or before `index`, going round.
pub fn neighbor(index: i32, count: i32, forward: bool) -> i32 {
    if count <= 0 {
        return 0;
    }
    (index + if forward { 1 } else { -1 }).rem_euclid(count)
}

/// Titles come from whatever runs in the terminal: no controls, nothing that
/// reorders text, and not without end.
pub fn clean(text: &str) -> String {
    text.chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(120)
        .collect()
}

/// What a tab is called: the name given to it, what its program says, or
/// where it is.
pub fn tab_title(
    given: Option<&str>,
    reported: Option<&str>,
    directory: Option<&Path>,
    home: &Path,
) -> String {
    let named = [given, reported]
        .into_iter()
        .flatten()
        .map(clean)
        .find(|name| !name.trim().is_empty());
    named.unwrap_or_else(|| match directory {
        Some(dir) if dir == home => "~".into(),
        Some(dir) => dir
            .file_name()
            .map_or_else(|| "/".into(), |name| clean(&name.to_string_lossy())),
        None => "Terminal".into(),
    })
}

/// The directory an OSC 7 address names, if it is on this machine. A remote
/// shell reports its own.
pub fn local_path(uri: &str, hostname: &str) -> Option<PathBuf> {
    let (path, host) = glib::filename_from_uri(uri).ok()?;
    let local = match host.as_deref() {
        None | Some("") | Some("localhost") => true,
        Some(host) => host.eq_ignore_ascii_case(hostname),
    };
    (local && path.is_absolute()).then_some(path)
}

/// Where a new tab starts: where the current one says it is, else where its
/// shell is seen to be, else home.
pub fn start_directory(
    reported: Option<PathBuf>,
    process: Option<PathBuf>,
    home: &Path,
) -> PathBuf {
    reported
        .into_iter()
        .chain(process)
        .find(|dir| dir.is_dir())
        .unwrap_or_else(|| home.to_owned())
}

/// Whether a link a program printed may be opened. Output is not to be trusted
/// to choose what handles it, nor to have a program or a launcher started.
pub fn openable(link: &str) -> bool {
    if link.chars().any(|c| c.is_control() || c == ' ') {
        return false;
    }
    if link
        .get(..5)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("file:"))
    {
        return local_path(link, &glib::host_name()).is_some_and(|path| only_read(&path));
    }
    let Some((scheme, rest)) = link.split_once(':') else {
        return false;
    };
    ["http", "https", "ftp", "mailto"]
        .iter()
        .any(|known| scheme.eq_ignore_ascii_case(known))
        && !rest.is_empty()
}

/// A folder, or a file that opening does not run.
fn only_read(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    let launcher = path
        .extension()
        .is_some_and(|end| end.eq_ignore_ascii_case("desktop"));
    path.metadata().is_ok_and(|found| {
        found.is_dir() || found.is_file() && !launcher && found.permissions().mode() & 0o111 == 0
    })
}

/// The bar, as far as it bears on the room there is.
#[derive(Debug, Clone, Copy)]
pub struct Bar {
    pub position: Position,
    pub size: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Geometry {
    /// `None` takes all the width there is.
    pub width: Option<i32>,
    pub height: i32,
}

/// The surface's size on a display of `monitor` logical pixels.
pub fn geometry(monitor: (i32, i32), config: &Terminal, bar: Bar) -> Geometry {
    let taken = |along_height: bool| {
        let beside = !config.over_bar && bar.position.is_vertical() != along_height;
        if beside { bar.size } else { 0 }
    };
    let part = |whole: i32, percent: u32| (i64::from(whole) * i64::from(percent) / 100) as i32;
    let room = (monitor.1 - taken(true)).max(1);
    let height = part(monitor.1, config.height).max(120).min(room);
    let width = (config.width < 100).then(|| {
        let room = (monitor.0 - taken(false)).max(1);
        part(room, config.width).max(320).min(room)
    });
    Geometry { width, height }
}

#[cfg(test)]
mod tests {
    use gdk::Key as K;

    use super::*;

    #[test]
    fn a_selection_is_copied_only_when_asked_changed_and_not_empty() {
        assert!(copies_selection(true, true, true));
        assert!(!copies_selection(false, true, true));
        assert!(!copies_selection(true, false, true));
        assert!(!copies_selection(true, true, false));
    }

    #[test]
    fn a_hold_runs_out_and_can_be_ended() {
        let start = Instant::now();
        let mut hold = Hold::default();
        assert!(!hold.holds(start));
        hold.hold(start);
        assert!(hold.holds(start + Duration::from_secs(HOLD_SECONDS - 1)));
        // The shell went away and said nothing more.
        assert!(!hold.holds(start + Duration::from_secs(HOLD_SECONDS)));
        // Said again, it goes on.
        hold.hold(start + Duration::from_secs(4));
        assert!(hold.holds(start + Duration::from_secs(HOLD_SECONDS + 1)));
        hold.release();
        assert!(!hold.holds(start + Duration::from_secs(5)));
    }

    #[test]
    fn a_held_terminal_does_not_hide() {
        assert!(hides_on_focus_loss(true, false, false));
        assert!(!hides_on_focus_loss(true, false, true));
        assert!(!hides_on_focus_loss(true, true, false));
        assert!(!hides_on_focus_loss(false, false, false));
    }

    #[test]
    fn holding_is_allowed_unless_locked() {
        use TerminalRequest as R;
        assert_eq!(decide(R::Hold, true, false, true, false), Do::Hold);
        assert_eq!(decide(R::Release, true, true, true, false), Do::Release);
        assert!(matches!(
            decide(R::Hold, true, true, true, false),
            Do::Refuse(_)
        ));
    }

    #[test]
    fn requests_while_locked_or_off_are_refused() {
        use TerminalRequest as R;
        for request in [R::Toggle, R::Show, R::NewTab, R::Preview] {
            assert!(matches!(
                decide(request, true, true, false, false),
                Do::Refuse(_)
            ));
            assert!(matches!(
                decide(request, false, false, false, false),
                Do::Unavailable(_)
            ));
        }
        assert_eq!(decide(R::Hide, true, true, true, false), Do::Close);
        assert_eq!(decide(R::Quit, false, true, false, false), Do::Quit);
    }

    #[test]
    fn the_chosen_font_comes_first() {
        assert_eq!(
            font_families("IBM Plex Mono"),
            "IBM Plex Mono, Adwaita Mono"
        );
        let described = gtk::pango::FontDescription::from_string(&format!(
            "{} 11",
            font_families("JetBrains Mono")
        ));
        assert_eq!(
            described.family().as_deref(),
            Some("JetBrains Mono,Adwaita Mono")
        );
    }

    #[test]
    fn toggle_show_and_new_tab() {
        use TerminalRequest as R;
        let on = |request, opening, focused| decide(request, true, false, opening, focused);
        assert_eq!(on(R::Toggle, false, false), Do::Open { new_tab: false });
        assert_eq!(on(R::Toggle, true, false), Do::Close);
        assert_eq!(on(R::Show, true, true), Do::Nothing);
        assert_eq!(on(R::Show, true, false), Do::Refocus { new_tab: false });
        assert_eq!(on(R::NewTab, false, false), Do::Open { new_tab: true });
        assert_eq!(on(R::NewTab, true, true), Do::Open { new_tab: true });
        assert_eq!(on(R::NewTab, true, false), Do::Refocus { new_tab: true });
    }

    #[test]
    fn reduced_motion_fades() {
        let mut config = Terminal::default();
        assert_eq!(style(&config, true), Style::Slide { stiffness: 800.0 });
        assert_eq!(style(&config, false), Style::Fade);
        config.animation = TerminalAnimation::Fade;
        assert_eq!(style(&config, true), Style::Fade);
        config.animation = TerminalAnimation::None;
        assert_eq!(style(&config, false), Style::None);
    }

    #[test]
    fn pasting_asks_only_where_lines_would_run() {
        assert!(ask_before_paste("a\nb", true, false));
        assert!(ask_before_paste("rm -rf x\n", true, false));
        assert!(ask_before_paste("a\rb", true, false));
        assert!(!ask_before_paste("a\nb", true, true));
        assert!(!ask_before_paste("a\nb", false, false));
        assert!(!ask_before_paste("a\tb\x1b", true, false));
    }

    #[test]
    fn the_terminal_keeps_only_its_own_keys() {
        let ctrl_shift = |key| shortcut(key, true, true, false, false);
        assert_eq!(ctrl_shift(K::C), Some(Shortcut::Copy));
        assert_eq!(ctrl_shift(K::V), Some(Shortcut::Paste));
        assert_eq!(ctrl_shift(K::T), Some(Shortcut::NewTab));
        assert_eq!(ctrl_shift(K::W), Some(Shortcut::CloseTab));
        assert_eq!(ctrl_shift(K::F), Some(Shortcut::Find));
        assert_eq!(ctrl_shift(K::plus), Some(Shortcut::ZoomIn));
        assert_eq!(ctrl_shift(K::R), None);
        assert_eq!(ctrl_shift(K::underscore), None);
        let ctrl = |key| shortcut(key, true, false, false, false);
        assert_eq!(ctrl(K::Page_Down), Some(Shortcut::NextTab));
        assert_eq!(ctrl(K::Page_Up), Some(Shortcut::PreviousTab));
        assert_eq!(ctrl(K::equal), Some(Shortcut::ZoomIn));
        assert_eq!(ctrl(K::minus), Some(Shortcut::ZoomOut));
        assert_eq!(ctrl(K::_0), Some(Shortcut::ZoomReset));
        for key in [K::c, K::v, K::w, K::t, K::r, K::d] {
            assert_eq!(ctrl(key), None, "{key:?}");
        }
        assert_eq!(shortcut(K::Page_Up, false, true, false, false), None);
        assert_eq!(shortcut(K::c, true, true, true, false), None);
        assert_eq!(shortcut(K::t, true, true, false, true), None);
        assert_eq!(
            shortcut(K::Insert, false, true, false, false),
            Some(Shortcut::Paste)
        );
    }

    #[test]
    fn tabs_ask_go_round_and_are_named() {
        assert!(ask_before_close(Some(10), Some(11)));
        assert!(!ask_before_close(Some(10), Some(10)));
        assert!(!ask_before_close(None, Some(11)));
        assert!(!ask_before_close(Some(10), None));
        assert_eq!(neighbor(2, 3, true), 0);
        assert_eq!(neighbor(0, 3, false), 2);
        assert_eq!(neighbor(0, 1, true), 0);
        assert_eq!(neighbor(0, 0, true), 0);

        let home = Path::new("/home/x");
        assert_eq!(tab_title(Some("mine"), Some("vim"), None, home), "mine");
        assert_eq!(
            tab_title(Some(" "), Some("vim\x1b\u{202e}"), None, home),
            "vim"
        );
        assert_eq!(tab_title(None, None, Some(home), home), "~");
        assert_eq!(tab_title(None, None, Some(Path::new("/a/b")), home), "b");
        assert_eq!(tab_title(None, None, None, home), "Terminal");
        assert_eq!(clean(&"x".repeat(1000)).len(), 120);
    }

    #[test]
    fn a_new_tab_starts_where_the_current_one_is() {
        assert_eq!(
            local_path("file://box/tmp/a%20b", "box"),
            Some("/tmp/a b".into())
        );
        assert_eq!(local_path("file:///tmp", "box"), Some("/tmp".into()));
        assert_eq!(local_path("file://elsewhere/tmp", "box"), None);
        assert_eq!(local_path("http://box/tmp", "box"), None);

        let home = Path::new("/");
        let tmp = std::env::temp_dir();
        assert_eq!(start_directory(Some(tmp.clone()), None, home), tmp);
        assert_eq!(
            start_directory(Some("/no/such".into()), Some(tmp.clone()), home),
            tmp
        );
        assert_eq!(start_directory(Some("/no/such".into()), None, home), home);
    }

    #[test]
    fn only_ordinary_links_open() {
        for good in [
            "https://a.example/x?y=1",
            "HTTP://a",
            "mailto:a@b.c",
            "file:///etc",
        ] {
            assert!(openable(good), "{good}");
        }
        for bad in [
            "javascript:alert(1)",
            "ssh://host",
            "vnc://host",
            "https:",
            "no-scheme",
            "https://a b",
            "https://a\n",
        ] {
            assert!(!openable(bad), "{bad}");
        }
    }

    #[test]
    fn a_local_link_never_starts_anything() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = std::env::temp_dir().join(format!("halfling-links-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (name, mode, opens) in [
            ("notes.txt", 0o644, true),
            ("run.sh", 0o755, false),
            ("App.desktop", 0o644, false),
            ("App.DESKTOP", 0o644, false),
        ] {
            let path = dir.join(name);
            std::fs::write(&path, "").unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
            for link in [
                format!("file://{}", path.display()),
                format!("FILE://localhost{}", path.display()),
            ] {
                assert_eq!(openable(&link), opens, "{link}");
            }
            assert!(!openable(&format!("file://elsewhere{}", path.display())));
        }
        assert!(!openable("file:///dev/null"));
        assert!(!openable("file:///no/such/file"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_size_fits_the_display_and_the_bar() {
        let mut config = Terminal::default();
        let bar = |position| Bar { position, size: 32 };
        let top = geometry((640, 400), &config, bar(Position::Top));
        assert_eq!((top.width, top.height), (None, 200));
        config.height = 100;
        assert_eq!(
            geometry((640, 400), &config, bar(Position::Top)).height,
            368
        );
        assert_eq!(
            geometry((640, 400), &config, bar(Position::Left)).height,
            400
        );
        config.over_bar = true;
        assert_eq!(
            geometry((640, 400), &config, bar(Position::Top)).height,
            400
        );
        config.over_bar = false;
        config.width = 50;
        assert_eq!(
            geometry((640, 400), &config, bar(Position::Right)).width,
            Some(320)
        );
        config.width = 80;
        assert_eq!(
            geometry((1600, 900), &config, bar(Position::Left)).width,
            Some(1254)
        );
        config.height = 20;
        assert_eq!(
            geometry((640, 400), &config, bar(Position::Top)).height,
            120
        );
    }
}
