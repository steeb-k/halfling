//! Whether fingerprint and face unlock can work, asked without claiming the
//! reader or the camera. Answers arrive on the main loop.

use std::cell::RefCell;
use std::rc::Rc;

use gio::prelude::CancellableExt;
use glib::Variant;
use glib::variant::{ObjectPath, ToVariant};
use halfling_auth::account::{self, State};

use crate::pam_service;

pub const FPRINT: &str = "net.reactivated.Fprint";
const FPRINT_MANAGER: &str = "/net/reactivated/Fprint/Manager";
pub const GAZE: &str = "com.gundulabs.Gaze";
const GAZE_PATH: &str = "/com/gundulabs/Gaze";

/// Milliseconds. Long enough for either daemon to be started by the bus.
const PATIENCE: i32 = 10_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Availability {
    Available,
    /// Why not, for the settings page. Never shown on the lock screen.
    Unavailable(Cause, String),
}

/// What the lock screen makes of an [`Availability::Unavailable`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    /// The daemon runs and has no such hardware.
    NoDevice,
    /// Not set up or not enrolled.
    Off,
    /// The daemon could not be asked, as while it restarts. This says nothing
    /// about the hardware.
    Unclear,
}

impl Availability {
    pub fn is_available(&self) -> bool {
        matches!(self, Self::Available)
    }

    fn no(cause: Cause, why: impl Into<String>) -> Self {
        Self::Unavailable(cause, why.into())
    }
}

type Done = Box<dyn FnOnce(Availability)>;

fn call(
    bus: &gio::DBusConnection,
    name: &str,
    path: &str,
    interface: &str,
    method: &str,
    parameters: Option<&Variant>,
    done: impl FnOnce(Result<Variant, glib::Error>) + 'static,
) {
    bus.call(
        Some(name),
        path,
        interface,
        method,
        parameters,
        None,
        gio::DBusCallFlags::NONE,
        PATIENCE,
        gio::Cancellable::NONE,
        done,
    );
}

fn with_bus(done: Done, then: impl FnOnce(gio::DBusConnection, Done) + 'static) {
    gio::bus_get(
        gio::BusType::System,
        gio::Cancellable::NONE,
        move |bus| match bus {
            Ok(bus) => then(bus, done),
            Err(_) => done(Availability::no(
                Cause::Unclear,
                "The system bus cannot be reached",
            )),
        },
    );
}

/// Like [`with_bus`], on a connection that is closed after the answer. fprintd
/// takes whoever has asked about prints for a client until they leave the bus,
/// and does not end while it has one.
fn with_own_bus(done: Done, then: impl FnOnce(gio::DBusConnection, Done) + 'static) {
    let unreachable = || Availability::no(Cause::Unclear, "The system bus cannot be reached");
    let address = gio::dbus_address_get_for_bus_sync(gio::BusType::System, gio::Cancellable::NONE);
    let Ok(address) = address else {
        return done(unreachable());
    };
    gio::DBusConnection::for_address(
        &address,
        gio::DBusConnectionFlags::AUTHENTICATION_CLIENT
            | gio::DBusConnectionFlags::MESSAGE_BUS_CONNECTION,
        None,
        gio::Cancellable::NONE,
        move |bus| match bus {
            Ok(bus) => {
                let own = bus.clone();
                then(
                    bus,
                    Box::new(move |found| {
                        own.close(gio::Cancellable::NONE, |_| {});
                        done(found);
                    }),
                );
            }
            Err(_) => done(unreachable()),
        },
    );
}

/// What a failed call says about a daemon.
fn explain(error: &glib::Error, daemon: &str) -> Availability {
    let name = gio::DBusError::remote_error(error).unwrap_or_default();
    let (cause, why) = because(&name, daemon);
    Availability::no(cause, why)
}

/// `name` is the D-Bus error.
fn because(name: &str, daemon: &str) -> (Cause, String) {
    match name.rsplit('.').next().unwrap_or_default() {
        "ServiceUnknown" | "NameHasNoOwner" => (
            Cause::Unclear,
            format!("{daemon} is not installed or not running"),
        ),
        "NoSuchDevice" => (Cause::NoDevice, "No fingerprint reader".into()),
        "NoEnrolledPrints" => (Cause::Off, "No fingerprints are enrolled".into()),
        "PermissionDenied" | "AccessDenied" => {
            (Cause::Off, format!("{daemon} refused the question"))
        }
        _ => (Cause::Unclear, format!("{daemon} did not answer")),
    }
}

/// A biometric way in, as a person would name what it reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reads {
    Finger,
    Face,
}

/// What to do about a PAM service that cannot say yes, on NixOS and elsewhere.
fn not_allowed(reads: Reads, nixos: bool) -> String {
    let (what, option, service) = match reads {
        Reads::Finger => ("finger", "fingerprint", pam_service::FINGERPRINT),
        Reads::Face => ("face", "face", pam_service::FACE),
    };
    let fix = if nixos {
        format!("Set programs.halfling.biometrics.{option}.enable = true and rebuild.")
    } else {
        format!("Install /etc/pam.d/{service} (see /usr/share/doc/halfling/README.md).")
    };
    format!("halfling's lock screen is not allowed to use your {what} yet. {fix}")
}

fn no_pam(reads: Reads) -> Availability {
    let nixos = std::path::Path::new("/etc/NIXOS").exists();
    Availability::no(Cause::Off, not_allowed(reads, nixos))
}

/// What a locked password, or not knowing, makes of a factor.
fn for_account(account: State) -> Availability {
    match account {
        State::Open => Availability::Available,
        State::Locked => Availability::no(Cause::Off, "This account's password is locked"),
        State::Unknown => {
            Availability::no(Cause::Off, "Whether the password is locked cannot be told")
        }
    }
}

/// Passes `found` on, unless it is good news about an account whose password is
/// locked, which `passwd -S` is asked about.
fn unless_locked(user: String, done: impl FnOnce(Availability) + 'static) -> Done {
    Box::new(move |found| {
        if !found.is_available() {
            return done(found);
        }
        let Some(command) = account::status_command(&user) else {
            return done(for_account(State::Unknown));
        };
        let launcher = gio::SubprocessLauncher::new(
            gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE,
        );
        launcher.setenv("LC_ALL", "C", true);
        let Ok(passwd) = launcher.spawn(&command.map(std::ffi::OsStr::new)) else {
            return done(for_account(State::Unknown));
        };
        let asked = passwd.clone();
        // The next probe comes whether or not this one ends.
        let patience = gio::Cancellable::new();
        let late = Rc::new(RefCell::new(None));
        late.replace(Some(glib::timeout_add_local_once(account::PATIENCE, {
            let (passwd, patience, late) = (passwd.clone(), patience.clone(), late.clone());
            move || {
                late.take();
                passwd.force_exit();
                patience.cancel();
            }
        })));
        passwd.communicate_utf8_async(None, Some(&patience), move |output| {
            if let Some(late) = late.take() {
                late.remove();
            }
            let state = match output {
                Ok((Some(output), _)) if asked.is_successful() => {
                    account::status_state(&user, &output)
                }
                _ => State::Unknown,
            };
            done(for_account(state));
        });
    })
}

/// A reader is there, `user` has a print enrolled and PAM is set up for it.
pub fn fingerprint(user: String, done: impl FnOnce(Availability) + 'static) {
    if !pam_service::usable(pam_service::FINGERPRINT) {
        return done(no_pam(Reads::Finger));
    }
    with_own_bus(unless_locked(user.clone(), done), move |bus, done| {
        let connection = bus.clone();
        call(
            &bus,
            FPRINT,
            FPRINT_MANAGER,
            "net.reactivated.Fprint.Manager",
            "GetDefaultDevice",
            None,
            move |reply| {
                let reply = match reply {
                    Ok(reply) => reply,
                    Err(error) => return done(explain(&error, "fprintd")),
                };
                let Some(device) = reply
                    .try_child_value(0)
                    .and_then(|child| child.get::<ObjectPath>())
                else {
                    return done(Availability::no(
                        Cause::Unclear,
                        "fprintd gave an unexpected answer",
                    ));
                };
                call(
                    &connection,
                    FPRINT,
                    device.as_str(),
                    "net.reactivated.Fprint.Device",
                    "ListEnrolledFingers",
                    Some(&(user,).to_variant()),
                    move |reply| {
                        done(match reply {
                            Ok(reply)
                                if reply
                                    .try_child_value(0)
                                    .is_some_and(|fingers| fingers.n_children() > 0) =>
                            {
                                Availability::Available
                            }
                            Ok(_) => Availability::no(Cause::Off, "No fingerprints are enrolled"),
                            Err(error) => explain(&error, "fprintd"),
                        })
                    },
                );
            },
        );
    });
}

/// Gaze reports a camera and a face enrolled for `user`, and PAM is set up.
pub fn face(user: String, done: impl FnOnce(Availability) + 'static) {
    if !pam_service::usable(pam_service::FACE) {
        return done(no_pam(Reads::Face));
    }
    with_bus(unless_locked(user.clone(), done), move |bus, done| {
        let answers: Rc<RefCell<(Option<Done>, u32)>> = Rc::new(RefCell::new((Some(done), 0)));
        let ask = |method: &str, parameters: Option<Variant>, no: &'static str| {
            let answers = answers.clone();
            call(
                &bus,
                GAZE,
                GAZE_PATH,
                GAZE,
                method,
                parameters.as_ref(),
                move |reply| {
                    let verdict = match reply {
                        Ok(reply)
                            if reply
                                .try_child_value(0)
                                .and_then(|child| child.get::<bool>())
                                == Some(true) =>
                        {
                            None
                        }
                        Ok(_) => Some(Availability::no(Cause::Off, no)),
                        Err(error) => Some(explain(&error, "Gaze")),
                    };
                    let mut answers = answers.borrow_mut();
                    answers.1 += 1;
                    let result = match verdict {
                        Some(no) => Some(no),
                        None => (answers.1 == 2).then_some(Availability::Available),
                    };
                    if let Some(result) = result
                        && let Some(done) = answers.0.take()
                    {
                        drop(answers);
                        done(result);
                    }
                },
            );
        };
        ask(
            "IsCameraAvailable",
            None,
            "The camera belongs to another session",
        );
        ask(
            "HasEnrolledFaces",
            Some((user,).to_variant()),
            "No face is enrolled",
        );
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_rule_is_answered_with_the_fix_for_the_system() {
        assert_eq!(
            not_allowed(Reads::Face, true),
            "halfling's lock screen is not allowed to use your face yet. \
             Set programs.halfling.biometrics.face.enable = true and rebuild."
        );
        assert_eq!(
            not_allowed(Reads::Finger, true),
            "halfling's lock screen is not allowed to use your finger yet. \
             Set programs.halfling.biometrics.fingerprint.enable = true and rebuild."
        );
        assert_eq!(
            not_allowed(Reads::Face, false),
            "halfling's lock screen is not allowed to use your face yet. \
             Install /etc/pam.d/halfling-lock-face (see /usr/share/doc/halfling/README.md)."
        );
        assert!(
            not_allowed(Reads::Finger, false).contains("/etc/pam.d/halfling-lock-fingerprint ")
        );
    }

    #[test]
    fn a_locked_or_unreadable_account_is_offered_nothing() {
        assert!(for_account(State::Open).is_available());
        for state in [State::Locked, State::Unknown] {
            let Availability::Unavailable(cause, _) = for_account(state) else {
                panic!("offered");
            };
            // Not `NoDevice`, which would start the count of misses over.
            assert_eq!(cause, Cause::Off);
        }
    }

    #[test]
    fn only_a_daemon_that_says_so_means_that_the_reader_is_gone() {
        let cause = |name| because(name, "fprintd").0;
        assert_eq!(
            cause("net.reactivated.Fprint.Error.NoSuchDevice"),
            Cause::NoDevice
        );
        assert_eq!(
            cause("net.reactivated.Fprint.Error.NoEnrolledPrints"),
            Cause::Off
        );
        // Restarting, crashed, hung, not there.
        for name in [
            "org.freedesktop.DBus.Error.NoReply",
            "org.freedesktop.DBus.Error.ServiceUnknown",
            "org.freedesktop.DBus.Error.UnknownObject",
            "",
        ] {
            assert_eq!(cause(name), Cause::Unclear, "{name}");
        }
    }
}
