//! This computer's location, from GeoClue over D-Bus, for the weather. Only
//! when the user has turned "Automatic location" on.
//!
//! What to show, when to ask the weather again and what to fall back on are
//! decided by the plain functions at the top, which know nothing of D-Bus or
//! of time; the client below only feeds them events.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use glib::Variant;
use glib::variant::ToVariant;
use halfling_config::Weather as Config;
pub use halfling_ipc::state::AutoLocation;

use crate::store::Store;
use crate::weather::Place;
use crate::{Subscription, plain};

/// How far the computer has to move before the weather is asked for again.
const MOVED_KM: f64 = 5.0;
/// What GeoClue is told is the smallest move worth a signal, in meters.
const THRESHOLD_M: u32 = 5000;
/// How long to wait for a first answer before giving up and trying later.
const PATIENCE: Duration = Duration::from_secs(90);
const FIRST_RETRY: Duration = Duration::from_secs(30);
const LAST_RETRY: Duration = Duration::from_secs(30 * 60);
/// What the panel calls a place that has no name.
pub const UNNAMED: &str = "Current location";
const MOST_TEXT: usize = 80;

/// Where GeoClue says the computer is, to about a city.
#[derive(Debug, Clone, PartialEq)]
pub struct Fix {
    pub latitude: f64,
    pub longitude: f64,
    /// What GeoClue calls the place; often nothing.
    pub name: String,
}

/// What asking for the location has come to.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Auto {
    #[default]
    Off,
    Finding,
    Found(Fix),
    Unavailable,
}

/// What happens to it.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// The user turned the switch on or off.
    Wanted(bool),
    Fix(Fix),
    /// GeoClue is missing, refuses, or does not answer.
    Failed,
}

/// To two decimals, about a kilometer: all the weather needs, and all that is
/// ever sent to the provider or kept.
fn rounded(fix: Fix) -> Fix {
    let round = |degrees: f64| (degrees * 100.0).round() / 100.0;
    Fix {
        latitude: round(fix.latitude),
        longitude: round(fix.longitude),
        name: fix.name,
    }
}

/// The distance between two fixes over the ground, in kilometers.
fn kilometers(a: &Fix, b: &Fix) -> f64 {
    let (lat_a, lat_b) = (a.latitude.to_radians(), b.latitude.to_radians());
    let delta_lat = lat_b - lat_a;
    let delta_lon = (b.longitude - a.longitude).to_radians();
    let h = (delta_lat / 2.0).sin().powi(2)
        + lat_a.cos() * lat_b.cos() * (delta_lon / 2.0).sin().powi(2);
    2.0 * 6371.0 * h.sqrt().min(1.0).asin()
}

/// Whether a new fix is far enough from the one in use to ask the weather
/// again.
pub fn moved(old: &Fix, new: &Fix) -> bool {
    kilometers(old, new) > MOVED_KM
}

/// The next state. A fix that is not far from the last is dropped, so the
/// weather is not asked for again and again as the estimate wobbles.
pub fn settle(state: &Auto, event: Event) -> Auto {
    match (state, event) {
        (_, Event::Wanted(false)) => Auto::Off,
        (Auto::Off, Event::Wanted(true)) => Auto::Finding,
        (state, Event::Wanted(true)) => state.clone(),
        // An answer that comes after it was turned off.
        (Auto::Off, _) => Auto::Off,
        (Auto::Found(old), Event::Fix(new)) => {
            let new = rounded(new);
            if moved(old, &new) {
                Auto::Found(new)
            } else {
                state.clone()
            }
        }
        (_, Event::Fix(new)) => Auto::Found(rounded(new)),
        // What is known stays known, though the client is gone.
        (Auto::Found(_), Event::Failed) => state.clone(),
        (_, Event::Failed) => Auto::Unavailable,
    }
}

impl Auto {
    /// What the settings are told: a name at most.
    pub fn report(&self) -> AutoLocation {
        match self {
            Self::Off => AutoLocation::Off,
            Self::Finding => AutoLocation::Finding,
            Self::Found(fix) => AutoLocation::Found {
                name: fix.name.clone(),
            },
            Self::Unavailable => AutoLocation::Unavailable,
        }
    }
}

/// The place the weather is for: none if it is off; the computer's, if that is
/// asked for and known; else the one chosen.
pub fn place(weather: &Config, auto: &Auto) -> Option<Place> {
    if !weather.enabled {
        return None;
    }
    if weather.automatic
        && let Auto::Found(fix) = auto
    {
        return Some(Place {
            name: if fix.name.is_empty() {
                UNNAMED.into()
            } else {
                fix.name.clone()
            },
            latitude: fix.latitude,
            longitude: fix.longitude,
        });
    }
    weather.place().map(|(latitude, longitude)| Place {
        // The region is for telling cities apart when choosing.
        name: weather.city.split(',').next().unwrap_or_default().into(),
        latitude,
        longitude,
    })
}

/// Whether GeoClue is to be asked at all.
pub fn wanted(weather: &Config) -> bool {
    weather.enabled && weather.automatic
}

/// How long to wait before asking GeoClue again, after this many failures in a
/// row: half a minute, doubling, to half an hour.
pub fn retry_after(failures: u32) -> Duration {
    let doubled = FIRST_RETRY.saturating_mul(1u32 << failures.saturating_sub(1).min(16));
    doubled.min(LAST_RETRY)
}

// The client.

const NAME: &str = "org.freedesktop.GeoClue2";
const MANAGER_PATH: &str = "/org/freedesktop/GeoClue2/Manager";
const MANAGER: &str = "org.freedesktop.GeoClue2.Manager";
const CLIENT: &str = "org.freedesktop.GeoClue2.Client";
const LOCATION: &str = "org.freedesktop.GeoClue2.Location";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
/// The name GeoClue looks up in its configuration to see whether this program
/// may ask. The NixOS module allows it there.
const DESKTOP_ID: &str = "halfling";
/// City level: GeoClue's accuracy level 4. Nothing finer is wanted.
const CITY: u32 = 4;

struct Session {
    connection: gio::DBusConnection,
    client: String,
    /// Unsubscribes when dropped.
    signal: Option<gio::SignalSubscription>,
}

struct Inner {
    store: Store<Auto>,
    wanted: Cell<bool>,
    /// Counts the starts, so that what belongs to an earlier one is dropped.
    turn: Cell<u64>,
    failures: Cell<u32>,
    session: RefCell<Option<Session>>,
    retry: RefCell<Option<glib::SourceId>>,
}

#[derive(Clone)]
pub struct Location(Rc<Inner>);

async fn call(
    connection: &gio::DBusConnection,
    path: &str,
    interface: &str,
    method: &str,
    parameters: Option<&Variant>,
) -> Result<Variant, glib::Error> {
    connection
        .call_future(
            Some(NAME),
            path,
            interface,
            method,
            parameters,
            None,
            gio::DBusCallFlags::NONE,
            10_000,
        )
        .await
}

async fn set(
    connection: &gio::DBusConnection,
    client: &str,
    property: &str,
    value: Variant,
) -> Result<(), glib::Error> {
    let parameters = (CLIENT, property, value).to_variant();
    call(connection, client, PROPERTIES, "Set", Some(&parameters)).await?;
    Ok(())
}

async fn read(connection: &gio::DBusConnection, location: &str) -> Option<Fix> {
    let parameters = (LOCATION,).to_variant();
    let answer = call(
        connection,
        location,
        PROPERTIES,
        "GetAll",
        Some(&parameters),
    )
    .await
    .ok()?;
    let (properties,): (std::collections::HashMap<String, Variant>,) = answer.get()?;
    let number = |name: &str| properties.get(name)?.get::<f64>();
    let text = |name: &str| properties.get(name)?.get::<String>();
    let description = text("Description").unwrap_or_default();
    Some(Fix {
        latitude: number("Latitude").filter(|d| (-90.0..=90.0).contains(d))?,
        longitude: number("Longitude").filter(|d| (-180.0..=180.0).contains(d))?,
        name: plain(
            &description
                .trim()
                .chars()
                .take(MOST_TEXT)
                .collect::<String>(),
        ),
    })
}

fn apply(inner: &Rc<Inner>, event: Event) {
    let next = settle(&inner.store.get(), event);
    if let Auto::Found(_) = next {
        inner.failures.set(0);
    }
    inner.store.publish(next);
}

/// Something went wrong at this start: tries later, and again later than that
/// if it goes wrong again.
fn fail(inner: &Rc<Inner>, turn: u64, why: &str) {
    if inner.turn.get() != turn || !inner.wanted.get() {
        return;
    }
    log::info!("no automatic location: {why}");
    apply(inner, Event::Failed);
    close(inner);
    let failures = inner.failures.get().saturating_add(1);
    inner.failures.set(failures);
    let weak = Rc::downgrade(inner);
    let timer = glib::timeout_add_local_once(retry_after(failures), move || {
        let Some(inner) = weak.upgrade() else { return };
        inner.retry.take();
        if inner.wanted.get() && inner.turn.get() == turn {
            start(&inner);
        }
    });
    if let Some(old) = inner.retry.replace(Some(timer)) {
        old.remove();
    }
}

/// Lets the client go, if there is one.
fn close(inner: &Rc<Inner>) {
    let Some(session) = inner.session.take() else {
        return;
    };
    // Unsubscribes.
    drop(session.signal);
    glib::spawn_future_local(async move {
        // Best effort: GeoClue drops a client whose bus connection is gone too.
        let client = session.client.as_str();
        let _ = call(&session.connection, client, CLIENT, "Stop", None).await;
        if let Ok(path) = glib::variant::ObjectPath::try_from(client.to_owned()) {
            let parameters = (path,).to_variant();
            let _ = call(
                &session.connection,
                MANAGER_PATH,
                MANAGER,
                "DeleteClient",
                Some(&parameters),
            )
            .await;
        }
    });
}

fn start(inner: &Rc<Inner>) {
    let turn = inner.turn.get() + 1;
    inner.turn.set(turn);
    close(inner);
    let weak = Rc::downgrade(inner);
    glib::spawn_future_local(async move {
        let Some(inner) = weak.upgrade() else { return };
        if let Err(error) = connect(&inner, turn).await {
            fail(&inner, turn, &error.to_string());
        }
    });
}

/// Where a location lives, if GeoClue has one: `/` is none.
fn located(path: &str) -> Option<&str> {
    (path != "/" && !path.is_empty()).then_some(path)
}

async fn connect(inner: &Rc<Inner>, turn: u64) -> Result<(), glib::Error> {
    let connection = gio::bus_get_future(gio::BusType::System).await?;
    let answer = call(&connection, MANAGER_PATH, MANAGER, "GetClient", None).await?;
    let client = answer
        .try_child_value(0)
        .and_then(|path| path.str().map(str::to_owned))
        .ok_or_else(|| glib::Error::new(gio::IOErrorEnum::InvalidData, "no client path"))?;
    if inner.turn.get() != turn || !inner.wanted.get() {
        // Turned off meanwhile.
        inner.session.replace(Some(Session {
            connection,
            client,
            signal: None,
        }));
        close(inner);
        return Ok(());
    }
    // City level is all the weather needs; GeoClue is told so, and that a
    // move of less than a few kilometers is not worth a signal.
    set(&connection, &client, "DesktopId", DESKTOP_ID.to_variant()).await?;
    set(
        &connection,
        &client,
        "RequestedAccuracyLevel",
        CITY.to_variant(),
    )
    .await?;
    let _ = set(
        &connection,
        &client,
        "DistanceThreshold",
        THRESHOLD_M.to_variant(),
    )
    .await;
    let (weak, path) = (Rc::downgrade(inner), client.clone());
    let signal = connection.subscribe_to_signal(
        Some(NAME),
        Some(CLIENT),
        Some("LocationUpdated"),
        Some(&path),
        None,
        gio::DBusSignalFlags::NONE,
        move |signal| {
            let Some(inner) = weak.upgrade() else { return };
            let Some(new) = signal.parameters.try_child_value(1) else {
                return;
            };
            let Some(path) = new.str().and_then(located).map(str::to_owned) else {
                return;
            };
            let connection = signal.connection.clone();
            glib::spawn_future_local(async move {
                if let Some(fix) = read(&connection, &path).await
                    && inner.turn.get() == turn
                {
                    apply(&inner, Event::Fix(fix));
                }
            });
        },
    );
    inner.session.replace(Some(Session {
        connection: connection.clone(),
        client: client.clone(),
        signal: Some(signal),
    }));
    // This is the one place GeoClue is asked where the computer is, and it is
    // reached only while the user has the switch for an automatic location on:
    // `set_wanted(true)` is the only thing that starts it. The user chose to
    // have it. The answer leaves this program as two decimals of latitude and
    // longitude in a weather request, and nowhere else: it is neither logged
    // nor written to the config file.
    call(&connection, &client, CLIENT, "Start", None).await?;
    let current = current_location(&connection, &client).await;
    if let Some(fix) = current
        && inner.turn.get() == turn
    {
        apply(inner, Event::Fix(fix));
    }
    let weak = Rc::downgrade(inner);
    glib::timeout_add_local_once(PATIENCE, move || {
        if let Some(inner) = weak.upgrade()
            && inner.store.get() == Auto::Finding
        {
            fail(&inner, turn, "no answer in time");
        }
    });
    Ok(())
}

/// The location the client already has, if it has one.
async fn current_location(connection: &gio::DBusConnection, client: &str) -> Option<Fix> {
    let parameters = (CLIENT, "Location").to_variant();
    let answer = call(connection, client, PROPERTIES, "Get", Some(&parameters))
        .await
        .ok()?;
    let inner: Variant = answer.try_child_value(0)?.as_variant()?;
    let path = inner.str()?.to_owned();
    read(connection, located(&path)?).await
}

impl Location {
    pub(crate) fn new() -> Self {
        Self(Rc::new(Inner {
            store: Store::new(),
            wanted: Cell::new(false),
            turn: Cell::new(0),
            failures: Cell::new(0),
            session: RefCell::default(),
            retry: RefCell::default(),
        }))
    }

    pub fn state(&self) -> Auto {
        self.0.store.get()
    }

    pub fn subscribe(&self, callback: impl Fn(&Auto) + 'static) -> Subscription {
        self.0.store.subscribe(callback)
    }

    /// Whether to ask GeoClue. Until this is true, it is never asked: nothing
    /// about the location is requested, and nothing is sent anywhere.
    pub fn set_wanted(&self, wanted: bool) {
        let inner = &self.0;
        if inner.wanted.replace(wanted) == wanted {
            return;
        }
        inner.failures.set(0);
        if let Some(timer) = inner.retry.take() {
            timer.remove();
        }
        apply(inner, Event::Wanted(wanted));
        if wanted {
            start(inner);
        } else {
            inner.turn.set(inner.turn.get() + 1);
            close(inner);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fix(latitude: f64, longitude: f64, name: &str) -> Fix {
        Fix {
            latitude,
            longitude,
            name: name.into(),
        }
    }

    fn on() -> Config {
        Config {
            automatic: true,
            city: "Denver, Colorado, United States".into(),
            latitude: Some(39.74),
            longitude: Some(-104.98),
            ..Config::default()
        }
    }

    #[test]
    fn a_fix_is_rounded_to_a_city() {
        let state = settle(
            &Auto::Finding,
            Event::Fix(fix(39.739_236, -104.990_251, "")),
        );
        assert_eq!(state, Auto::Found(fix(39.74, -104.99, "")));
    }

    #[test]
    fn the_weather_is_asked_again_only_when_the_computer_has_moved() {
        let home = Auto::Found(fix(39.74, -104.99, "Denver"));
        // Two kilometers away: the same.
        assert_eq!(settle(&home, Event::Fix(fix(39.76, -104.99, "x"))), home);
        // Far away: new.
        let far = settle(&home, Event::Fix(fix(40.02, -105.27, "Boulder")));
        assert_eq!(far, Auto::Found(fix(40.02, -105.27, "Boulder")));
        assert!(moved(&fix(0.0, 0.0, ""), &fix(0.0, 0.1, "")));
        assert!(!moved(&fix(0.0, 0.0, ""), &fix(0.0, 0.01, "")));
    }

    #[test]
    fn asking_starts_and_stops_with_the_switch() {
        assert_eq!(settle(&Auto::Off, Event::Wanted(true)), Auto::Finding);
        let found = Auto::Found(fix(1.0, 2.0, ""));
        assert_eq!(settle(&found, Event::Wanted(true)), found);
        assert_eq!(settle(&found, Event::Wanted(false)), Auto::Off);
        assert_eq!(settle(&Auto::Unavailable, Event::Wanted(false)), Auto::Off);
        // An answer that comes late is nothing.
        assert_eq!(settle(&Auto::Off, Event::Fix(fix(1.0, 2.0, ""))), Auto::Off);
        assert_eq!(settle(&Auto::Off, Event::Failed), Auto::Off);
    }

    #[test]
    fn a_failure_is_said_unless_there_is_a_place_already() {
        assert_eq!(settle(&Auto::Finding, Event::Failed), Auto::Unavailable);
        let found = Auto::Found(fix(1.0, 2.0, ""));
        assert_eq!(settle(&found, Event::Failed), found);
        // And it can recover.
        assert_eq!(
            settle(&Auto::Unavailable, Event::Fix(fix(1.0, 2.0, ""))),
            found
        );
    }

    #[test]
    fn retries_back_off_to_a_limit() {
        let seconds = |n| retry_after(n).as_secs();
        assert_eq!(seconds(1), 30);
        assert_eq!(seconds(2), 60);
        assert_eq!(seconds(3), 120);
        assert_eq!(seconds(10), 30 * 60);
        assert_eq!(seconds(1000), 30 * 60);
        assert!(retry_after(0) <= retry_after(1));
    }

    #[test]
    fn the_place_is_the_computers_only_when_asked_and_known() {
        let auto = Auto::Found(fix(48.14, 11.58, "Munich"));
        let named = |place: Option<Place>| place.map(|p| (p.name, p.latitude));
        // Not asked for: the chosen one.
        let manual = Config {
            automatic: false,
            ..on()
        };
        assert_eq!(named(place(&manual, &auto)), Some(("Denver".into(), 39.74)));
        // Asked for and known.
        assert_eq!(named(place(&on(), &auto)), Some(("Munich".into(), 48.14)));
        // Asked for and not known yet, or not to be had: the chosen one.
        for waiting in [Auto::Off, Auto::Finding, Auto::Unavailable] {
            assert_eq!(
                named(place(&on(), &waiting)),
                Some(("Denver".into(), 39.74))
            );
        }
        // No chosen one, and nothing to fall back on.
        let bare = Config {
            automatic: true,
            ..Config::default()
        };
        assert_eq!(place(&bare, &Auto::Unavailable), None);
        // A name GeoClue has none for.
        let nameless = Auto::Found(fix(48.14, 11.58, ""));
        assert_eq!(
            named(place(&bare, &nameless)),
            Some((UNNAMED.into(), 48.14))
        );
        // Turned off: nothing, whatever is known.
        let off = Config {
            enabled: false,
            ..on()
        };
        assert_eq!(place(&off, &auto), None);
        assert!(!wanted(&off));
        assert!(wanted(&on()));
        assert!(!wanted(&manual));
    }

    #[test]
    fn what_is_reported_has_no_coordinates() {
        assert_eq!(
            Auto::Found(fix(1.0, 2.0, "Here")).report(),
            AutoLocation::Found {
                name: "Here".into()
            }
        );
        assert_eq!(Auto::Finding.report(), AutoLocation::Finding);
        assert_eq!(Auto::Unavailable.report(), AutoLocation::Unavailable);
        assert_eq!(Auto::Off.report(), AutoLocation::Off);
    }

    #[test]
    fn a_location_path_of_none_is_none() {
        assert_eq!(located("/"), None);
        assert_eq!(located(""), None);
        assert_eq!(located("/org/x/Location/0"), Some("/org/x/Location/0"));
    }
}
