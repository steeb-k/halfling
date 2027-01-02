//! Serves the inhibit portal on the session bus with a stand-in for logind, to
//! be looked at under a private bus:
//!
//! ```sh
//! dbus-run-session -- cargo run -p halfling-services --example inhibit_portal -- 20
//! ```
//!
//! It prints what is held whenever that changes, and ends after the number of
//! seconds given. With `--selftest` it asks itself, and closes what it asked.

use std::collections::HashMap;
use std::fs::File;
use std::os::fd::OwnedFd;
use std::rc::Rc;
use std::time::Duration;

use glib::variant::ToVariant;
use halfling_services::inhibit::{NAME, Portal, TakeBlock};

const PATH: &str = "/org/freedesktop/portal/desktop";
const INTERFACE: &str = "org.freedesktop.impl.portal.Inhibit";

fn call(method: &'static str, parameters: glib::Variant, done: impl Fn(String) + 'static) {
    let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).unwrap();
    let path = if method == "Close" {
        "/request/1"
    } else {
        PATH
    };
    let interface = if method == "Close" {
        "org.freedesktop.impl.portal.Request"
    } else {
        INTERFACE
    };
    bus.call(
        Some(NAME),
        path,
        interface,
        method,
        Some(&parameters),
        None,
        gio::DBusCallFlags::NONE,
        5000,
        gio::Cancellable::NONE,
        move |reply| {
            done(match reply {
                Ok(value) => format!("{method}: ok {value}"),
                Err(error) => format!("{method}: {error}"),
            })
        },
    );
}

fn main() {
    let mut seconds = 10;
    let mut selftest = false;
    for argument in std::env::args().skip(1) {
        match argument.parse() {
            Ok(number) => seconds = number,
            Err(_) => selftest = argument == "--selftest",
        }
    }
    let take: TakeBlock = Rc::new(|who, why, done: Box<dyn FnOnce(Option<OwnedFd>)>| {
        println!("logind would be asked to block sleep: {who:?}, {why:?}");
        // Closing this is what lets go of it.
        done(File::open("/dev/null").ok().map(OwnedFd::from));
    });
    let portal = Portal::new(take);
    let _subscription = portal.subscribe(|summary| {
        println!(
            "held: idle={} suspend={} logout={:?} all={}",
            summary.idle,
            summary.suspend,
            summary
                .logout
                .iter()
                .map(|entry| (&entry.app, &entry.reason))
                .collect::<Vec<_>>(),
            summary.all.len()
        );
    });
    let main_loop = glib::MainLoop::new(None, false);
    if selftest {
        let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).unwrap();
        #[allow(deprecated)]
        let _ = bus.signal_subscribe(
            None,
            Some(INTERFACE),
            Some("StateChanged"),
            None,
            None,
            gio::DBusSignalFlags::NONE,
            |_, _, _, _, _, parameters| println!("StateChanged {parameters}"),
        );
        let monitor = (
            glib::variant::ObjectPath::try_from("/request/2").unwrap(),
            glib::variant::ObjectPath::try_from("/session/1").unwrap(),
            "org.example.Editor",
            "",
        )
            .to_variant();
        glib::timeout_add_local_once(Duration::from_millis(150), move || {
            call("CreateMonitor", monitor, |text| println!("{text}"));
        });
        let locked = portal.clone();
        glib::timeout_add_local_once(Duration::from_millis(400), move || {
            locked.set_screensaver_active(true);
        });
        glib::timeout_add_local_once(Duration::from_millis(500), || {
            let options: HashMap<String, glib::Variant> =
                [("reason".to_owned(), "Unsaved changes".to_variant())].into();
            let parameters = (
                glib::variant::ObjectPath::try_from("/request/1").unwrap(),
                "org.example.Editor",
                "x11:1",
                13_u32,
                options,
            )
                .to_variant();
            call("Inhibit", parameters, |text| {
                println!("{text}");
                glib::timeout_add_local_once(Duration::from_millis(300), || {
                    call("Close", ().to_variant(), |text| println!("{text}"));
                });
            });
        });
    }
    let quit = main_loop.clone();
    glib::timeout_add_local_once(Duration::from_secs(seconds), move || quit.quit());
    main_loop.run();
}
