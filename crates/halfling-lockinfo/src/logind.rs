//! What the locker and the shell want of logind: its requests to lock and
//! unlock, and word of the machine going to sleep.

use std::os::fd::OwnedFd;
use std::rc::Rc;

use gio::prelude::*;
use glib::variant::ToVariant;

const NAME: &str = "org.freedesktop.login1";
const PATH: &str = "/org/freedesktop/login1";
const MANAGER: &str = "org.freedesktop.login1.Manager";
const SESSION: &str = "org.freedesktop.login1.Session";
const USER: &str = "org.freedesktop.login1.User";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

/// Calls `on_change` with true before the machine sleeps and false once it has
/// woken. Stops when the result is dropped.
#[must_use]
pub fn on_sleep(
    bus: &gio::DBusConnection,
    on_change: impl Fn(bool) + 'static,
) -> gio::SignalSubscription {
    bus.subscribe_to_signal(
        Some(NAME),
        Some(MANAGER),
        Some("PrepareForSleep"),
        Some(PATH),
        None,
        gio::DBusSignalFlags::NONE,
        move |signal| {
            if let Some((sleeping,)) = signal.parameters.get::<(bool,)>() {
                on_change(sleeping);
            }
        },
    )
}

/// Calls `on_signal` when logind sends `member` (`Lock` or `Unlock`) to a
/// session of the user `uid`. Only logind is listened to, and it sends these
/// only for requests it has authorized.
#[must_use]
pub fn on_session_signal(
    bus: &gio::DBusConnection,
    member: &str,
    uid: u32,
    on_signal: impl Fn() + 'static,
) -> gio::SignalSubscription {
    let on_signal = Rc::new(on_signal);
    let connection = bus.clone();
    bus.subscribe_to_signal(
        Some(NAME),
        Some(SESSION),
        Some(member),
        None,
        None,
        gio::DBusSignalFlags::NONE,
        move |signal| {
            let on_signal = on_signal.clone();
            if_owned(&connection, signal.object_path, uid, move || on_signal());
        },
    )
}

/// Calls `then` if the session at `path` is one of the user `uid`.
fn if_owned(bus: &gio::DBusConnection, path: &str, uid: u32, then: impl FnOnce() + 'static) {
    bus.call(
        Some(NAME),
        path,
        PROPERTIES,
        "Get",
        Some(&(SESSION, "User").to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        5000,
        gio::Cancellable::NONE,
        move |reply| {
            // `v` holding `(uo)`.
            let owner = reply.ok().and_then(|reply| {
                reply
                    .try_child_value(0)?
                    .as_variant()?
                    .try_child_value(0)?
                    .get::<u32>()
            });
            if owner == Some(uid) {
                then();
            }
        },
    );
}

/// Calls `on_locked` when a session of the user `uid` has been locked, whoever
/// locked it: niri tells logind once the lock is on screen.
#[must_use]
pub fn on_locked(
    bus: &gio::DBusConnection,
    uid: u32,
    on_locked: impl Fn() + 'static,
) -> gio::SignalSubscription {
    let on_locked = Rc::new(on_locked);
    let connection = bus.clone();
    bus.subscribe_to_signal(
        Some(NAME),
        Some(PROPERTIES),
        Some("PropertiesChanged"),
        None,
        Some(SESSION),
        gio::DBusSignalFlags::NONE,
        move |signal| {
            let locked = signal.parameters.try_child_value(1).and_then(|changed| {
                glib::VariantDict::new(Some(&changed))
                    .lookup::<bool>("LockedHint")
                    .ok()?
            });
            if locked == Some(true) {
                let on_locked = on_locked.clone();
                if_owned(&connection, signal.object_path, uid, move || on_locked());
            }
        },
    )
}

/// Whether logind has the graphical session of the user `uid` as locked, by
/// whatever locker. False if it cannot be asked. Blocks.
pub fn is_locked(uid: u32) -> bool {
    let get = |bus: &gio::DBusConnection, path: &str, interface: &str, name: &str| {
        bus.call_sync(
            Some(NAME),
            path,
            PROPERTIES,
            "Get",
            Some(&(interface, name).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            2000,
            gio::Cancellable::NONE,
        )
        .ok()?
        .try_child_value(0)?
        .as_variant()
    };
    let look = || {
        let bus = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE).ok()?;
        // `(so)`: the session's name and object.
        let session = get(&bus, &format!("{PATH}/user/_{uid}"), USER, "Display")?;
        let session = session.try_child_value(1)?;
        get(&bus, session.str()?, SESSION, "LockedHint")?.get::<bool>()
    };
    look().unwrap_or(false)
}

/// [`is_locked`] without blocking: `done` is told what logind says, or false
/// if it says nothing within 2 s.
pub fn locked_hint(bus: &gio::DBusConnection, uid: u32, done: impl FnOnce(bool) + 'static) {
    fn get(
        bus: &gio::DBusConnection,
        path: &str,
        interface: &str,
        name: &str,
        done: impl FnOnce(Option<glib::Variant>) + 'static,
    ) {
        bus.call(
            Some(NAME),
            path,
            PROPERTIES,
            "Get",
            Some(&(interface, name).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            2000,
            gio::Cancellable::NONE,
            move |reply| {
                done(
                    reply
                        .ok()
                        .and_then(|reply| reply.try_child_value(0)?.as_variant()),
                );
            },
        );
    }
    let connection = bus.clone();
    get(
        bus,
        &format!("{PATH}/user/_{uid}"),
        USER,
        "Display",
        move |display| {
            // `(so)`: the session's name and object.
            let path = display
                .and_then(|session| session.try_child_value(1))
                .and_then(|path| path.str().map(str::to_owned));
            let Some(path) = path else {
                return done(false);
            };
            get(&connection, &path, SESSION, "LockedHint", move |hint| {
                done(hint.and_then(|hint| hint.get::<bool>()) == Some(true));
            });
        },
    );
}

/// Asks logind to wait with the next sleep until the descriptor is closed (or
/// its own patience, 5 s by default, ends).
pub fn delay_sleep(
    bus: &gio::DBusConnection,
    who: &str,
    why: &str,
    done: impl FnOnce(Option<OwnedFd>) + 'static,
) {
    inhibit(bus, "sleep", who, why, "delay", done);
}

/// Has logind leave `what` (such as `handle-power-key`) alone for as long as
/// the descriptor handed to `done` is open. `None` if it will not.
pub fn block(
    bus: &gio::DBusConnection,
    what: &str,
    who: &str,
    why: &str,
    done: impl FnOnce(Option<OwnedFd>) + 'static,
) {
    inhibit(bus, what, who, why, "block", done);
}

fn inhibit(
    bus: &gio::DBusConnection,
    what: &str,
    who: &str,
    why: &str,
    mode: &str,
    done: impl FnOnce(Option<OwnedFd>) + 'static,
) {
    let what_is = what.to_owned();
    bus.call_with_unix_fd_list(
        Some(NAME),
        PATH,
        MANAGER,
        "Inhibit",
        Some(&(what, who, why, mode).to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        5000,
        None::<&gio::UnixFDList>,
        gio::Cancellable::NONE,
        move |reply| {
            let fd = match reply {
                Ok((_, Some(fds))) => fds.get(0).ok(),
                Ok((_, None)) => None,
                Err(error) => {
                    log::warn!("logind will not hold {what_is} back: {error}");
                    None
                }
            };
            done(fd);
        },
    );
}
