//! What the locker and the shell want of logind: its requests to lock and
//! unlock, and word of the machine going to sleep.

use std::os::fd::OwnedFd;

use gio::prelude::*;
use glib::variant::ToVariant;

const NAME: &str = "org.freedesktop.login1";
const PATH: &str = "/org/freedesktop/login1";
const MANAGER: &str = "org.freedesktop.login1.Manager";
const SESSION: &str = "org.freedesktop.login1.Session";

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
    let on_signal = std::rc::Rc::new(on_signal);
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
            connection.call(
                Some(NAME),
                signal.object_path,
                "org.freedesktop.DBus.Properties",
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
                        on_signal();
                    }
                },
            );
        },
    )
}

/// Asks logind to wait with the next sleep until the descriptor is closed (or
/// its own patience, 5 s by default, ends).
pub fn delay_sleep(
    bus: &gio::DBusConnection,
    who: &str,
    why: &str,
    done: impl FnOnce(Option<OwnedFd>) + 'static,
) {
    bus.call_with_unix_fd_list(
        Some(NAME),
        PATH,
        MANAGER,
        "Inhibit",
        Some(&("sleep", who, why, "delay").to_variant()),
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
                    log::warn!("logind will not delay sleep: {error}");
                    None
                }
            };
            done(fd);
        },
    );
}
