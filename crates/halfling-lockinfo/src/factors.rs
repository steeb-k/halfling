//! Whether fingerprint and face unlock can work, asked without claiming the
//! reader or the camera. Answers arrive on the main loop.

use std::cell::RefCell;
use std::rc::Rc;

use glib::Variant;
use glib::variant::{ObjectPath, ToVariant};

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
    Unavailable(String),
}

impl Availability {
    pub fn is_available(&self) -> bool {
        matches!(self, Self::Available)
    }

    fn no(why: impl Into<String>) -> Self {
        Self::Unavailable(why.into())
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
            Err(_) => done(Availability::no("The system bus cannot be reached")),
        },
    );
}

/// What a failed call says about a daemon.
fn explain(error: &glib::Error, daemon: &str) -> Availability {
    let name = gio::DBusError::remote_error(error).unwrap_or_default();
    Availability::no(match name.rsplit('.').next().unwrap_or_default() {
        "ServiceUnknown" | "NameHasNoOwner" => format!("{daemon} is not installed or not running"),
        "NoSuchDevice" => "No fingerprint reader".into(),
        "NoEnrolledPrints" => "No fingerprints are enrolled".into(),
        "PermissionDenied" | "AccessDenied" => format!("{daemon} refused the question"),
        _ => format!("{daemon} did not answer"),
    })
}

/// A reader is there, `user` has a print enrolled and PAM is set up for it.
pub fn fingerprint(user: String, done: impl FnOnce(Availability) + 'static) {
    if !pam_service::usable(pam_service::FINGERPRINT) {
        return done(Availability::no("PAM is not set up for fingerprints"));
    }
    with_bus(Box::new(done), move |bus, done| {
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
                    return done(Availability::no("fprintd gave an unexpected answer"));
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
                            Ok(_) => Availability::no("No fingerprints are enrolled"),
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
        return done(Availability::no("PAM is not set up for face unlock"));
    }
    with_bus(Box::new(done), move |bus, done| {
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
                        Ok(_) => Some(Availability::no(no)),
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
        ask("IsCameraAvailable", None, "No camera for face unlock");
        ask(
            "HasEnrolledFaces",
            Some((user,).to_variant()),
            "No face is enrolled",
        );
    });
}
