//! What media players play, over MPRIS on the session bus.
//!
//! Any program can call itself a player. What they say is shortened and made
//! plain before it is shown, and a cover is only taken from a local file.
//! Nothing is fetched.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;

use gio::prelude::*;
use glib::Variant;

use crate::store::Store;
use crate::{Subscription, plain};

const NAMESPACE: &str = "org.mpris.MediaPlayer2";
const PATH: &str = "/org/mpris/MediaPlayer2";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
const DBUS: &str = "org.freedesktop.DBus";
/// More players than this are not looked at.
const MOST_PLAYERS: usize = 16;
/// The longest text kept, in characters.
const MOST_TEXT: usize = 200;
/// Of these, which only repeat what other players say, none is shown.
const ECHOES: [&str; 2] = ["playerctld", "plasma-browser-integration"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Player {
    /// Its name on the bus.
    pub name: String,
    /// What it calls itself.
    pub identity: String,
    pub desktop_entry: Option<String>,
    pub title: String,
    pub artist: String,
    /// A local file, not looked at yet.
    pub cover: Option<PathBuf>,
    pub playing: bool,
    pub can_toggle: bool,
    pub can_go_next: bool,
    pub can_go_previous: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    /// Those with something to play.
    pub players: Vec<Player>,
    /// Which of them is shown and controlled.
    pub current: usize,
}

impl State {
    pub fn current(&self) -> Option<&Player> {
        self.players.get(self.current)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    PlayPause,
    Next,
    Previous,
}

impl Control {
    fn method(self) -> &'static str {
        match self {
            Self::PlayPause => "PlayPause",
            Self::Next => "Next",
            Self::Previous => "Previous",
        }
    }
}

/// One player, by its name on the bus.
#[derive(Default)]
struct Entry {
    /// `None` until their properties have been read.
    player: Option<gio::DBusProxy>,
    root: Option<gio::DBusProxy>,
    playing: bool,
    /// When it last began to play; higher is later.
    began: u64,
}

struct Inner {
    store: Store<State>,
    players: RefCell<BTreeMap<String, Entry>>,
    /// The one the user went to, until another begins to play.
    picked: RefCell<Option<String>>,
    begun: Cell<u64>,
    signal: RefCell<Option<gio::SignalSubscription>>,
}

#[derive(Clone)]
pub struct Media(Rc<Inner>);

/// Which of the players is shown: the one picked, else the one that plays, else
/// the one that did last. Each is whether it plays, and when it began.
fn choose(players: &[(bool, u64)], picked: Option<usize>) -> usize {
    picked.unwrap_or_else(|| {
        (0..players.len())
            .rev()
            .max_by_key(|&at| players[at])
            .unwrap_or_default()
    })
}

fn text(value: &str) -> String {
    let short: String = value.trim().chars().take(MOST_TEXT).collect();
    plain(&short)
}

/// The file that `mpris:artUrl` names, if it is one of this computer's.
fn local_file(url: &str) -> Option<PathBuf> {
    if url.len() > 4096 || !url.starts_with("file://") {
        return None;
    }
    let (path, host) = glib::filename_from_uri(url).ok()?;
    host.is_none_or(|host| host.is_empty() || host == "localhost")
        .then_some(path)
}

/// The title, the artists and the cover in `Metadata`.
fn metadata(value: Option<Variant>) -> (String, String, Option<PathBuf>) {
    let Some(value) = value.filter(|value| value.type_() == glib::VariantTy::VARDICT) else {
        return Default::default();
    };
    let dict = glib::VariantDict::new(Some(&value));
    let get = |key| dict.lookup_value(key, None);
    let string = |key| get(key).and_then(|value| value.str().map(str::to_owned));
    let artists = get("xesam:artist")
        .and_then(|value| {
            value
                .get::<Vec<String>>()
                .or_else(|| Some(vec![value.str()?.to_owned()]))
        })
        .unwrap_or_default();
    let artists: Vec<_> = artists
        .into_iter()
        .take(MOST_PLAYERS)
        .filter(|artist| !artist.trim().is_empty())
        .collect();
    (
        text(&string("xesam:title").unwrap_or_default()),
        text(&artists.join(", ")),
        string("mpris:artUrl").and_then(|url| local_file(&url)),
    )
}

fn property(proxy: &gio::DBusProxy, name: &str) -> Option<String> {
    proxy.cached_property(name)?.str().map(str::to_owned)
}

fn plays(proxy: &gio::DBusProxy) -> bool {
    property(proxy, "PlaybackStatus").as_deref() == Some("Playing")
}

/// What a player says now, if it has anything to play.
fn read_player(name: &str, entry: &Entry) -> Option<Player> {
    let proxy = entry.player.as_ref()?;
    let status = property(proxy, "PlaybackStatus")?;
    let (title, artist, cover) = metadata(proxy.cached_property("Metadata"));
    // A player that was only started.
    if title.is_empty() && status == "Stopped" {
        return None;
    }
    let can = |name| {
        proxy
            .cached_property(name)
            .and_then(|value| value.get::<bool>())
            == Some(true)
    };
    let root = |name| entry.root.as_ref().and_then(|root| property(root, name));
    // `org.mpris.MediaPlayer2.name.instance123`.
    let short = name.get(NAMESPACE.len() + 1..).unwrap_or_default();
    let short = short.split('.').next().unwrap_or_default();
    let identity = root("Identity").map(|identity| text(&identity));
    let control = can("CanControl");
    Some(Player {
        name: name.to_owned(),
        identity: identity
            .filter(|identity| !identity.is_empty())
            .unwrap_or_else(|| text(short)),
        desktop_entry: root("DesktopEntry")
            .filter(|entry| !entry.is_empty() && entry.len() <= MOST_TEXT && !entry.contains('/')),
        title,
        artist,
        cover,
        playing: status == "Playing",
        can_toggle: control && (can("CanPlay") || can("CanPause")),
        can_go_next: control && can("CanGoNext"),
        can_go_previous: control && can("CanGoPrevious"),
    })
}

impl Inner {
    fn read(&self) -> State {
        let known = self.players.borrow();
        let (mut players, mut order) = (Vec::new(), Vec::new());
        for (name, entry) in known.iter() {
            if let Some(player) = read_player(name, entry) {
                order.push((player.playing, entry.began));
                players.push(player);
            }
        }
        let picked = self.picked.borrow();
        let picked = picked
            .as_ref()
            .and_then(|name| players.iter().position(|player| player.name == *name));
        State {
            current: choose(&order, picked),
            players,
        }
    }

    /// Notes who began to play.
    fn changed(&self, name: &str) {
        let mut players = self.players.borrow_mut();
        let Some(entry) = players.get_mut(name) else {
            return;
        };
        let now = entry.player.as_ref().is_some_and(plays);
        if now && !entry.playing {
            self.begun.set(self.begun.get() + 1);
            entry.began = self.begun.get();
            if self.picked.borrow().as_deref() != Some(name) {
                self.picked.replace(None);
            }
        }
        entry.playing = now;
    }
}

/// Reads a player's two interfaces. They follow its changes from then on.
fn add(inner: &Rc<Inner>, bus: &gio::DBusConnection, name: &str) {
    let Some(short) = name
        .strip_prefix(NAMESPACE)
        .and_then(|rest| rest.strip_prefix('.'))
    else {
        return;
    };
    if ECHOES.contains(&short.split('.').next().unwrap_or_default()) {
        return;
    }
    {
        let mut players = inner.players.borrow_mut();
        if players.contains_key(name) || players.len() >= MOST_PLAYERS {
            return;
        }
        players.insert(name.to_owned(), Entry::default());
    }
    for interface in [NAMESPACE, PLAYER] {
        let (weak, name) = (Rc::downgrade(inner), name.to_owned());
        gio::DBusProxy::new(
            bus,
            gio::DBusProxyFlags::DO_NOT_AUTO_START
                | gio::DBusProxyFlags::GET_INVALIDATED_PROPERTIES,
            None,
            Some(&name.clone()),
            PATH,
            interface,
            gio::Cancellable::NONE,
            move |proxy| {
                let Some(inner) = weak.upgrade() else { return };
                let proxy = match proxy {
                    Ok(proxy) => proxy,
                    Err(error) => {
                        log::debug!("a media player does not answer: {error}");
                        return;
                    }
                };
                let (to, of) = (Rc::downgrade(&inner), name.clone());
                proxy.connect_local("g-properties-changed", false, move |_| {
                    if let Some(inner) = to.upgrade() {
                        inner.changed(&of);
                        inner.store.invalidate();
                    }
                    None
                });
                // It may be gone by now.
                if let Some(entry) = inner.players.borrow_mut().get_mut(&name) {
                    if interface == PLAYER {
                        entry.player = Some(proxy);
                    } else {
                        entry.root = Some(proxy);
                    }
                }
                inner.changed(&name);
                inner.store.invalidate();
            },
        );
    }
}

/// Listens for players that come and go, then asks which are there.
fn watch(inner: &Rc<Inner>, bus: &gio::DBusConnection) {
    let weak = Rc::downgrade(inner);
    let signal = bus.subscribe_to_signal(
        Some(DBUS),
        Some(DBUS),
        Some("NameOwnerChanged"),
        Some("/org/freedesktop/DBus"),
        Some(NAMESPACE),
        gio::DBusSignalFlags::MATCH_ARG0_NAMESPACE,
        move |signal| {
            let Some(inner) = weak.upgrade() else { return };
            let Some((name, _, owner)) = signal.parameters.get::<(String, String, String)>() else {
                return;
            };
            // One that restarted is read anew.
            inner.players.borrow_mut().remove(&name);
            if !owner.is_empty() {
                add(&inner, signal.connection, &name);
            }
            inner.store.invalidate();
        },
    );
    inner.signal.replace(Some(signal));
    let (weak, to) = (Rc::downgrade(inner), bus.clone());
    bus.call(
        Some(DBUS),
        "/org/freedesktop/DBus",
        DBUS,
        "ListNames",
        None,
        None,
        gio::DBusCallFlags::NONE,
        -1,
        gio::Cancellable::NONE,
        move |names| {
            let Some(inner) = weak.upgrade() else { return };
            let names = names.ok().and_then(|names| names.get::<(Vec<String>,)>());
            for name in names.map(|(names,)| names).unwrap_or_default() {
                add(&inner, &to, &name);
            }
        },
    );
}

impl Media {
    pub(crate) fn new() -> Self {
        let inner = Rc::new(Inner {
            store: Store::new(),
            players: RefCell::default(),
            picked: RefCell::default(),
            begun: Cell::new(0),
            signal: RefCell::default(),
        });
        let weak = Rc::downgrade(&inner);
        inner
            .store
            .set_reader(move || weak.upgrade().map(|inner| inner.read()).unwrap_or_default());
        let weak = Rc::downgrade(&inner);
        gio::bus_get(
            gio::BusType::Session,
            gio::Cancellable::NONE,
            move |bus| match (weak.upgrade(), bus) {
                (Some(inner), Ok(bus)) => watch(&inner, &bus),
                (_, Err(error)) => log::warn!("no media players: {error}"),
                _ => {}
            },
        );
        Self(inner)
    }

    pub fn state(&self) -> State {
        self.0.store.get()
    }

    pub fn subscribe(&self, callback: impl Fn(&State) + 'static) -> Subscription {
        self.0.store.subscribe(callback)
    }

    /// Asks the player shown for something. What comes of it is in its next
    /// state.
    pub fn control(&self, control: Control) {
        let state = self.state();
        let Some(player) = state.current() else {
            return;
        };
        // Paused here, it is not to make way for another that plays.
        self.0.picked.replace(Some(player.name.clone()));
        let players = self.0.players.borrow();
        let Some(proxy) = players.get(&player.name).and_then(|e| e.player.as_ref()) else {
            return;
        };
        proxy.call(
            control.method(),
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            -1,
            gio::Cancellable::NONE,
            move |result| {
                if let Err(error) = result {
                    log::warn!("the media player refused {control:?}: {error}");
                }
            },
        );
    }

    /// Goes on to the next player.
    pub fn next_player(&self) {
        let state = self.state();
        let next = (state.current + 1) % state.players.len().max(1);
        if let Some(player) = state.players.get(next) {
            self.0.picked.replace(Some(player.name.clone()));
            self.0.store.refresh();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_player_that_plays_is_shown() {
        // None, or one.
        assert_eq!(choose(&[], None), 0);
        assert_eq!(choose(&[(false, 0)], None), 0);
        // The one that plays, and of two the later.
        assert_eq!(choose(&[(false, 5), (true, 2)], None), 1);
        assert_eq!(choose(&[(true, 3), (true, 2)], None), 0);
        // All paused: the last to have played; the first if none has.
        assert_eq!(choose(&[(false, 1), (false, 4)], None), 1);
        assert_eq!(choose(&[(false, 0), (false, 0)], None), 0);
        // What the user went to stays.
        assert_eq!(choose(&[(true, 9), (false, 0)], Some(1)), 1);
    }

    #[test]
    fn covers_are_local_files() {
        assert_eq!(
            local_file("file:///tmp/a%20b.png"),
            Some(PathBuf::from("/tmp/a b.png"))
        );
        assert_eq!(
            local_file("file://localhost/tmp/a.png"),
            Some(PathBuf::from("/tmp/a.png"))
        );
        for url in [
            "https://example.org/a.png",
            "file://elsewhere/a.png",
            "data:image/png;base64,AAAA",
            "/tmp/a.png",
            "file://",
            "",
        ] {
            assert_eq!(local_file(url), None, "{url}");
        }
        assert_eq!(local_file(&format!("file:///{}", "a".repeat(5000))), None);
    }

    #[test]
    fn what_a_player_says_is_shortened_and_made_plain() {
        let value = |text: &str| Some(Variant::parse(None, text).unwrap());
        let (title, artist, cover) = metadata(value(
            "@a{sv} {'xesam:title': <' A\\nB '>, 'xesam:artist': <['One', '', 'Two']>, \
             'mpris:artUrl': <'https://example.org/c.png'>}",
        ));
        assert_eq!(
            (title.as_str(), artist.as_str()),
            ("A\u{fffd}B", "One, Two")
        );
        assert_eq!(cover, None);
        // Some send one artist as plain text; others nothing of use.
        let (_, artist, _) = metadata(value("@a{sv} {'xesam:artist': <'One'>}"));
        assert_eq!(artist, "One");
        assert_eq!(
            metadata(value("@a{sv} {'xesam:title': <5>}")),
            Default::default()
        );
        assert_eq!(metadata(value("'nonsense'")), Default::default());
        assert_eq!(metadata(None), Default::default());
        assert_eq!(text(&"x".repeat(5000)).len(), MOST_TEXT);
    }
}
