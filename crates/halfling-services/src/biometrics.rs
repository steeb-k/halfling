//! Enrolling and removing fingerprints with fprintd and faces with Gaze. Both
//! daemons keep the templates and ask polkit themselves; none passes through
//! here, and nothing about a finger or a face is logged.
//!
//! Each job has a connection of its own to the system bus, which is closed
//! after it: that gives up the reader or the camera however the job ends.
//! Both daemons let one program at a time claim them, so nothing is enrolled
//! while the lock screen verifies, and it cannot verify during an enrollment,
//! which is therefore canceled as soon as the session locks.

use std::cell::RefCell;
use std::rc::Rc;

use glib::Variant;
use glib::variant::{ObjectPath, ToVariant};

use crate::Failure;
use crate::bus::Bus;

const FPRINT: &str = "net.reactivated.Fprint";
const MANAGER_PATH: &str = "/net/reactivated/Fprint/Manager";
const MANAGER: &str = "net.reactivated.Fprint.Manager";
const DEVICE: &str = "net.reactivated.Fprint.Device";
const GAZE: &str = "com.gundulabs.Gaze";
const GAZE_PATH: &str = "/com/gundulabs/Gaze";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

/// fprintd's names for the fingers, and ours.
pub const FINGERS: [(&str, &str); 10] = [
    ("right-index-finger", "Right index finger"),
    ("right-thumb", "Right thumb"),
    ("right-middle-finger", "Right middle finger"),
    ("right-ring-finger", "Right ring finger"),
    ("right-little-finger", "Right little finger"),
    ("left-index-finger", "Left index finger"),
    ("left-thumb", "Left thumb"),
    ("left-middle-finger", "Left middle finger"),
    ("left-ring-finger", "Left ring finger"),
    ("left-little-finger", "Left little finger"),
];

pub fn finger_label(name: &str) -> &str {
    FINGERS
        .iter()
        .find(|(finger, _)| *finger == name)
        .map_or(name, |(_, label)| label)
}

/// How an enrollment ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Completed,
    Failed(String),
    Canceled,
}

/// How far an enrollment is, and what to do next.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Progress {
    pub done: u32,
    /// Where the daemon says how many steps there are.
    pub total: Option<u32>,
    pub hint: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Progress(Progress),
    /// A JPEG of what the camera sees, to be shown and dropped.
    Frame(Variant),
    Done(Outcome),
}

/// What is enrolled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Finger { device: String, finger: String },
    Face { user: String, name: String },
}

/// What one of fprintd's `EnrollStatus` results means.
fn finger_status(progress: &mut Progress, swipe: bool, result: &str) -> Option<Outcome> {
    let again = if swipe {
        "Swipe the finger again"
    } else {
        "Lift the finger and touch again"
    };
    let failed = |why: &str| Some(Outcome::Failed(why.to_owned()));
    progress.hint = match result {
        "enroll-completed" => return Some(Outcome::Completed),
        "enroll-failed" => return failed("The finger was not enrolled"),
        "enroll-data-full" => return failed("The reader has no room for another finger"),
        "enroll-duplicate" => return failed("This finger is already enrolled"),
        "enroll-disconnected" => return failed("The reader was disconnected"),
        "enroll-unknown-error" => return failed("The reader reported an error"),
        "enroll-stage-passed" => {
            progress.done += 1;
            again.to_owned()
        }
        "enroll-retry-scan" => format!("That did not read. {again}"),
        "enroll-swipe-too-short" => "The swipe was too short. Swipe again".to_owned(),
        "enroll-finger-not-centered" => "Center the finger on the reader".to_owned(),
        "enroll-remove-and-retry" => "Lift the finger, then try again".to_owned(),
        _ => return None,
    };
    None
}

/// What Gaze's prompts ask for.
fn face_prompt(prompt: &str) -> Option<&'static str> {
    Some(match prompt {
        "look-straight" => "Look at the camera",
        "look-up" => "Tilt your face slightly up",
        "look-down" => "Tilt your face slightly down",
        "look-left" => "Turn your face slightly left",
        "look-right" => "Turn your face slightly right",
        "captured" => "Captured",
        _ => return None,
    })
}

/// What Gaze says of the picture, where that is something to act on.
fn framing_hint(status: &str) -> Option<&'static str> {
    Some(match status {
        "no-face" => "No face in view",
        "too-dark" => "More light is needed",
        "clipped" => "Your face is cut off: move back",
        "not-centered" => "Center your face",
        "too-far" => "Come closer",
        "too-close" => "Move back",
        _ => return None,
    })
}

/// A refusal in words for the person.
fn explain(daemon: &str, failure: &Failure) -> String {
    match failure.name.rsplit('.').next().unwrap_or_default() {
        "ServiceUnknown" | "NameHasNoOwner" => format!("{daemon} is not installed or not running"),
        "NoSuchDevice" => "No fingerprint reader was found".into(),
        "AlreadyInUse" => {
            "The reader is in use, by the lock screen or another program. Try again".into()
        }
        "PermissionDenied" | "AccessDenied" | "NotAuthorized" => "Permission was not given".into(),
        "NoReply" | "TimedOut" => format!("{daemon} did not answer"),
        _ if failure.message.contains("already claimed") => {
            "The camera is in use, by the lock screen or another program. Try again".into()
        }
        _ => format!("{daemon}: {}", failure.message),
    }
}

struct State {
    over: bool,
    /// How Gaze last asked the face to be held.
    pose: &'static str,
    swipe: bool,
    progress: Progress,
}

/// Shown until the daemon has started.
const ASKING: &str = "Waiting for permission…";

/// One enrollment over one connection.
struct Job {
    bus: Rc<dyn Bus>,
    target: Target,
    state: RefCell<State>,
    tell: Box<dyn Fn(Event)>,
    /// Closes the connection, once nothing more is to be sent.
    close: Rc<dyn Fn()>,
}

impl Job {
    fn new(
        bus: Rc<dyn Bus>,
        target: Target,
        tell: impl Fn(Event) + 'static,
        close: impl Fn() + 'static,
    ) -> Rc<Self> {
        Rc::new(Self {
            bus,
            target,
            state: RefCell::new(State {
                over: false,
                pose: "Look at the camera",
                swipe: false,
                progress: Progress::default(),
            }),
            tell: Box::new(tell),
            close: Rc::new(close),
        })
    }

    /// The object and interface that enroll.
    fn at(&self) -> (&str, &str, &'static str) {
        match &self.target {
            Target::Finger { device, .. } => (device, DEVICE, "fprintd"),
            Target::Face { .. } => (GAZE_PATH, GAZE, "Gaze"),
        }
    }

    fn over(&self) -> bool {
        self.state.borrow().over
    }

    fn say(&self, hint: &str) {
        let progress = {
            let mut state = self.state.borrow_mut();
            state.progress.hint = hint.to_owned();
            state.progress.clone()
        };
        (self.tell)(Event::Progress(progress));
    }

    /// Calls the daemon, and goes on with `then` unless this is over or it
    /// refused.
    fn then(
        self: &Rc<Self>,
        method: &str,
        arguments: Option<Variant>,
        then: impl FnOnce(&Rc<Self>, Variant) + 'static,
    ) {
        let (path, interface, daemon) = self.at();
        let job = self.clone();
        self.bus.call(
            path,
            interface,
            method,
            arguments,
            Box::new(move |result| {
                if job.over() {
                    return;
                }
                match result {
                    Ok(reply) => then(&job, reply),
                    Err(failure) => job.finish(Outcome::Failed(explain(daemon, &failure))),
                }
            }),
        );
    }

    fn start(self: &Rc<Self>) {
        self.say("Starting…");
        let user = match &self.target {
            Target::Finger { .. } => String::new(),
            Target::Face { user, .. } => user.clone(),
        };
        self.then("Claim", Some((user,).to_variant()), |job, _| {
            if matches!(job.target, Target::Finger { .. }) {
                job.describe_reader();
            } else {
                job.begin();
            }
        });
    }

    /// How many times the finger is wanted, and how: known once claimed.
    fn describe_reader(self: &Rc<Self>) {
        let (path, ..) = self.at();
        let job = self.clone();
        self.bus.call(
            path,
            PROPERTIES,
            "GetAll",
            Some((DEVICE,).to_variant()),
            Box::new(move |result| {
                if job.over() {
                    return;
                }
                if let Ok(reply) = result
                    && reply.n_children() == 1
                {
                    let all = glib::VariantDict::new(Some(&reply.child_value(0)));
                    let mut state = job.state.borrow_mut();
                    state.progress.total = all
                        .lookup::<i32>("num-enroll-stages")
                        .ok()
                        .flatten()
                        .and_then(|stages| u32::try_from(stages).ok())
                        .filter(|stages| *stages > 0);
                    state.swipe = all
                        .lookup::<String>("scan-type")
                        .ok()
                        .flatten()
                        .is_some_and(|kind| kind == "swipe");
                }
                job.begin();
            }),
        );
    }

    fn begin(self: &Rc<Self>) {
        let (argument, first) = match &self.target {
            Target::Finger { finger, .. } => (
                finger.clone(),
                if self.state.borrow().swipe {
                    "Swipe the finger across the reader"
                } else {
                    "Touch the reader with the finger"
                },
            ),
            Target::Face { name, .. } => (name.clone(), "Look at the camera"),
        };
        // polkit may ask for the password first.
        self.say(ASKING);
        self.then(
            "EnrollStart",
            Some((argument,).to_variant()),
            move |job, _| {
                // Unless the daemon has already said more.
                let waiting = job.state.borrow().progress.hint == ASKING;
                if waiting {
                    job.say(first);
                }
            },
        );
    }

    /// A signal from the daemon: its name and arguments.
    fn signal(self: &Rc<Self>, name: &str, arguments: &Variant) {
        if self.over() {
            return;
        }
        match (&self.target, name) {
            (Target::Finger { .. }, "EnrollStatus") => {
                let Some((result, done)) = arguments.get::<(String, bool)>() else {
                    return;
                };
                let (ended, progress) = {
                    let mut state = self.state.borrow_mut();
                    let swipe = state.swipe;
                    let ended = finger_status(&mut state.progress, swipe, &result);
                    (ended, state.progress.clone())
                };
                match ended {
                    Some(outcome) => self.finish(outcome),
                    None if done => {
                        self.finish(Outcome::Failed("The finger was not enrolled".into()))
                    }
                    None => (self.tell)(Event::Progress(progress)),
                }
            }
            (Target::Face { .. }, "EnrollStatus") => {
                let Some((_, step, steps, done, prompt, _)) =
                    arguments.get::<(String, u32, u32, bool, String, f64)>()
                else {
                    return;
                };
                if done {
                    return self.finish(match prompt.as_str() {
                        "completed" => Outcome::Completed,
                        "cancelled" => Outcome::Canceled,
                        "camera-failed" => Outcome::Failed("The camera failed".into()),
                        "db-failed" => Outcome::Failed("Gaze could not save the face".into()),
                        _ => Outcome::Failed("The face was not enrolled".into()),
                    });
                }
                {
                    let mut state = self.state.borrow_mut();
                    state.progress.done = step;
                    state.progress.total = (steps > 0).then_some(steps);
                }
                if let Some(hint) = face_prompt(&prompt) {
                    if prompt != "captured" {
                        self.state.borrow_mut().pose = hint;
                    }
                    self.say(hint);
                }
            }
            (Target::Face { .. }, "FaceStatus") => {
                // One comes with every picture. A good one says nothing of
                // the pose, which is then still to be taken.
                let hint =
                    arguments
                        .get::<(String,)>()
                        .and_then(|(status,)| match status.as_str() {
                            "ready" | "usable" => Some(self.state.borrow().pose),
                            status => framing_hint(status),
                        });
                if let Some(hint) = hint
                    && self.state.borrow().progress.hint != hint
                {
                    self.say(hint);
                }
            }
            (Target::Face { .. }, "PreviewFrame") if arguments.n_children() == 1 => {
                (self.tell)(Event::Frame(arguments.child_value(0)));
            }
            _ => {}
        }
    }

    /// Ends it: stops, gives the device up and closes the connection.
    fn finish(self: &Rc<Self>, outcome: Outcome) {
        if std::mem::replace(&mut self.state.borrow_mut().over, true) {
            return;
        }
        let (path, interface, _) = self.at();
        // The daemon takes them in this order. Either may be refused, where
        // it never got so far; closing gives up whatever is left.
        self.bus
            .call(path, interface, "EnrollStop", None, Box::new(|_| {}));
        let close = self.close.clone();
        self.bus
            .call(path, interface, "Release", None, Box::new(move |_| close()));
        (self.tell)(Event::Done(outcome));
    }
}

/// A connection of one's own to one daemon, on which polkit may ask.
struct Own {
    bus: gio::DBusConnection,
    name: &'static str,
}

impl Bus for Own {
    fn call(
        &self,
        path: &str,
        interface: &str,
        method: &str,
        arguments: Option<Variant>,
        done: crate::bus::Done,
    ) {
        self.bus.call(
            Some(self.name),
            path,
            interface,
            method,
            arguments.as_ref(),
            None,
            gio::DBusCallFlags::ALLOW_INTERACTIVE_AUTHORIZATION,
            // A password may be asked for.
            120_000,
            gio::Cancellable::NONE,
            move |result| done(result.map_err(Failure::from_error)),
        );
    }
}

fn open(name: &'static str, then: impl FnOnce(Result<Rc<Own>, String>) + 'static) {
    let address = gio::dbus_address_get_for_bus_sync(gio::BusType::System, gio::Cancellable::NONE);
    let Ok(address) = address else {
        return then(Err("The system bus cannot be reached".into()));
    };
    gio::DBusConnection::for_address(
        &address,
        gio::DBusConnectionFlags::AUTHENTICATION_CLIENT
            | gio::DBusConnectionFlags::MESSAGE_BUS_CONNECTION,
        None,
        gio::Cancellable::NONE,
        move |bus| {
            then(
                bus.map(|bus| Rc::new(Own { bus, name }))
                    .map_err(|_| "The system bus cannot be reached".into()),
            );
        },
    );
}

fn close(bus: &gio::DBusConnection) {
    bus.close(gio::Cancellable::NONE, |_| {});
}

#[derive(Default)]
struct Running {
    canceled: bool,
    job: Option<Rc<Job>>,
    signals: Vec<gio::SignalSubscription>,
}

/// An enrollment that is running. Dropping it cancels.
pub struct Enrollment(Rc<RefCell<Running>>);

impl Enrollment {
    pub fn cancel(&self) {
        let job = {
            let mut running = self.0.borrow_mut();
            running.canceled = true;
            running.job.clone()
        };
        if let Some(job) = job {
            job.finish(Outcome::Canceled);
        }
    }
}

impl Drop for Enrollment {
    fn drop(&mut self) {
        self.cancel();
        self.0.borrow_mut().signals.clear();
    }
}

/// Enrolls `target`, telling `tell` how it goes.
pub fn enroll(target: Target, tell: impl Fn(Event) + 'static) -> Enrollment {
    let running = Rc::new(RefCell::new(Running::default()));
    let held = Rc::downgrade(&running);
    let (name, interface) = match target {
        Target::Finger { .. } => (FPRINT, DEVICE),
        Target::Face { .. } => (GAZE, GAZE),
    };
    open(name, move |own| {
        let Some(running) = held.upgrade() else {
            if let Ok(own) = own {
                close(&own.bus);
            }
            return;
        };
        if running.borrow().canceled {
            if let Ok(own) = own {
                close(&own.bus);
            }
            return tell(Event::Done(Outcome::Canceled));
        }
        let own = match own {
            Ok(own) => own,
            Err(why) => return tell(Event::Done(Outcome::Failed(why))),
        };
        let bus = own.bus.clone();
        let job = Job::new(own.clone(), target, tell, move || close(&bus));
        let members: &[&str] = match job.target {
            Target::Finger { .. } => &["EnrollStatus"],
            Target::Face { .. } => &["EnrollStatus", "FaceStatus", "PreviewFrame"],
        };
        let path = job.at().0.to_owned();
        let signals = members
            .iter()
            .map(|&member| {
                let job = Rc::downgrade(&job);
                own.bus.subscribe_to_signal(
                    Some(name),
                    Some(interface),
                    Some(member),
                    Some(&path),
                    None,
                    gio::DBusSignalFlags::NONE,
                    move |signal| {
                        if let Some(job) = job.upgrade() {
                            job.signal(signal.signal_name, signal.parameters);
                        }
                    },
                )
            })
            .collect();
        {
            let mut running = running.borrow_mut();
            running.signals = signals;
            running.job = Some(job.clone());
        }
        job.start();
    });
    Enrollment(running)
}

/// The reader and what is enrolled on it for this user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reader {
    pub device: String,
    pub enrolled: Vec<String>,
}

fn read_reader(bus: Rc<dyn Bus>, done: impl FnOnce(Result<Reader, String>) + 'static) {
    let again = bus.clone();
    bus.call(
        MANAGER_PATH,
        MANAGER,
        "GetDefaultDevice",
        None,
        Box::new(move |reply| {
            let device = match reply {
                Ok(reply) => reply
                    .try_child_value(0)
                    .and_then(|child| child.get::<ObjectPath>()),
                Err(failure) => return done(Err(explain("fprintd", &failure))),
            };
            let Some(device) = device else {
                return done(Err("fprintd gave an unexpected answer".into()));
            };
            let device = device.as_str().to_owned();
            let path = device.clone();
            again.call(
                &path,
                DEVICE,
                "ListEnrolledFingers",
                // Empty: whoever asks.
                Some(("",).to_variant()),
                Box::new(move |reply| {
                    done(match reply {
                        Ok(reply) => Ok(Reader {
                            device,
                            enrolled: reply
                                .try_child_value(0)
                                .and_then(|child| child.get::<Vec<String>>())
                                .unwrap_or_default(),
                        }),
                        Err(failure) if failure.name.ends_with("NoEnrolledPrints") => Ok(Reader {
                            device,
                            enrolled: Vec::new(),
                        }),
                        Err(failure) => Err(explain("fprintd", &failure)),
                    });
                }),
            );
        }),
    );
}

pub fn reader(done: impl FnOnce(Result<Reader, String>) + 'static) {
    open(FPRINT, move |own| match own {
        Ok(own) => {
            let bus = own.bus.clone();
            read_reader(own, move |found| {
                close(&bus);
                done(found);
            });
        }
        Err(why) => done(Err(why)),
    });
}

/// Claims the reader, removes one finger or all of this user's, and lets go.
fn delete_from(
    bus: Rc<dyn Bus>,
    device: String,
    finger: Option<String>,
    done: impl FnOnce(Result<(), String>) + 'static,
) {
    let (again, path) = (bus.clone(), device.clone());
    bus.call(
        &device,
        DEVICE,
        "Claim",
        Some(("",).to_variant()),
        Box::new(move |claimed| {
            if let Err(failure) = claimed {
                return done(Err(explain("fprintd", &failure)));
            }
            let (method, argument) = match finger {
                Some(finger) => ("DeleteEnrolledFinger", Some((finger,).to_variant())),
                None => ("DeleteEnrolledFingers2", None),
            };
            let (release, at) = (again.clone(), path.clone());
            again.call(
                &path,
                DEVICE,
                method,
                argument,
                Box::new(move |deleted| {
                    release.call(
                        &at,
                        DEVICE,
                        "Release",
                        None,
                        Box::new(move |_| {
                            done(
                                deleted
                                    .map(|_| ())
                                    .map_err(|failure| explain("fprintd", &failure)),
                            );
                        }),
                    );
                }),
            );
        }),
    );
}

/// Removes `finger`, or every finger of this user's.
pub fn delete_finger(
    device: String,
    finger: Option<String>,
    done: impl FnOnce(Result<(), String>) + 'static,
) {
    open(FPRINT, move |own| match own {
        Ok(own) => {
            let bus = own.bus.clone();
            delete_from(own, device, finger, move |result| {
                close(&bus);
                done(result);
            });
        }
        Err(why) => done(Err(why)),
    });
}

/// Gaze's camera and the faces it has of a user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Faces {
    /// It is this session's to use. Gaze does not say beforehand whether one is
    /// connected.
    pub camera: bool,
    pub names: Vec<String>,
}

fn read_faces(bus: Rc<dyn Bus>, user: String, done: impl FnOnce(Result<Faces, String>) + 'static) {
    let again = bus.clone();
    bus.call(
        GAZE_PATH,
        GAZE,
        "IsCameraAvailable",
        None,
        Box::new(move |reply| {
            let camera = match reply {
                Ok(reply) => reply.try_child_value(0).and_then(|c| c.get::<bool>()),
                Err(failure) => return done(Err(explain("Gaze", &failure))),
            };
            let camera = camera == Some(true);
            // Asked first: Gaze calls it an error to list the faces of
            // somebody who has none.
            let last = again.clone();
            let whose = user.clone();
            again.call(
                GAZE_PATH,
                GAZE,
                "HasEnrolledFaces",
                Some((user,).to_variant()),
                Box::new(move |reply| {
                    let any = match reply {
                        Ok(reply) => reply.try_child_value(0).and_then(|any| any.get::<bool>()),
                        Err(failure) => return done(Err(explain("Gaze", &failure))),
                    };
                    if any == Some(false) {
                        return done(Ok(Faces {
                            camera,
                            names: Vec::new(),
                        }));
                    }
                    last.call(
                        GAZE_PATH,
                        GAZE,
                        "ListFaces",
                        Some((whose,).to_variant()),
                        Box::new(move |reply| {
                            done(match reply {
                                Ok(reply) => Ok(Faces {
                                    camera,
                                    names: face_names(&reply),
                                }),
                                Err(failure) => Err(explain("Gaze", &failure)),
                            });
                        }),
                    );
                }),
            );
        }),
    );
}

fn face_names(reply: &Variant) -> Vec<String> {
    reply
        .try_child_value(0)
        .map(|list| {
            list.iter()
                .filter(|face| face.n_children() > 0)
                .filter_map(|face| face.child_value(0).get::<String>())
                .collect()
        })
        .unwrap_or_default()
}

pub fn faces(user: String, done: impl FnOnce(Result<Faces, String>) + 'static) {
    open(GAZE, move |own| match own {
        Ok(own) => {
            let bus = own.bus.clone();
            read_faces(own, user, move |found| {
                close(&bus);
                done(found);
            });
        }
        Err(why) => done(Err(why)),
    });
}

/// Removes the face `name`, or every face of `user`.
pub fn delete_face(
    user: String,
    name: Option<String>,
    done: impl FnOnce(Result<(), String>) + 'static,
) {
    open(GAZE, move |own| match own {
        Ok(own) => {
            let (method, arguments) = match name {
                Some(name) => ("DeleteFace", (user, name).to_variant()),
                None => ("DeleteFaces", (user,).to_variant()),
            };
            let bus = own.bus.clone();
            own.call(
                GAZE_PATH,
                GAZE,
                method,
                Some(arguments),
                Box::new(move |result| {
                    close(&bus);
                    done(
                        result
                            .map(|_| ())
                            .map_err(|failure| explain("Gaze", &failure)),
                    );
                }),
            );
        }
        Err(why) => done(Err(why)),
    });
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;
    use crate::bus::fake::{Fake, refused, unit};

    struct Setup {
        fake: Rc<Fake>,
        job: Rc<Job>,
        events: Rc<RefCell<Vec<Event>>>,
        closed: Rc<Cell<bool>>,
    }

    impl Setup {
        fn new(target: Target) -> Self {
            let fake = Rc::new(Fake::default());
            let events = Rc::new(RefCell::new(Vec::new()));
            let closed = Rc::new(Cell::new(false));
            let (seen, shut) = (events.clone(), closed.clone());
            let job = Job::new(
                fake.clone(),
                target,
                move |event| seen.borrow_mut().push(event),
                move || shut.set(true),
            );
            Self {
                fake,
                job,
                events,
                closed,
            }
        }

        fn finger() -> Self {
            Self::new(Target::Finger {
                device: "/d/0".into(),
                finger: "right-thumb".into(),
            })
        }

        fn scanning(kind: &str) -> Self {
            let s = Self::finger();
            s.job.start();
            s.fake.answer("Claim", unit());
            let all = glib::VariantDict::new(None);
            all.insert("num-enroll-stages", 5i32);
            all.insert("scan-type", kind);
            s.fake
                .answer("GetAll", Ok(Variant::tuple_from_iter([all.end()])));
            s.fake.answer("EnrollStart", unit());
            s
        }

        fn status(&self, result: &str, done: bool) {
            self.job
                .signal("EnrollStatus", &(result, done).to_variant());
        }

        fn outcome(&self) -> Option<Outcome> {
            match self.events.borrow().last() {
                Some(Event::Done(outcome)) => Some(outcome.clone()),
                _ => None,
            }
        }

        fn progress(&self) -> Progress {
            match self.events.borrow().last() {
                Some(Event::Progress(progress)) => progress.clone(),
                other => panic!("{other:?}"),
            }
        }

        fn wound_up(&self) {
            let methods = self.fake.methods();
            assert_eq!(&methods[methods.len() - 2..], ["EnrollStop", "Release"]);
            assert!(!self.closed.get());
            self.fake.answer("Release", unit());
            assert!(self.closed.get());
        }
    }

    #[test]
    fn every_result_of_fprintd_is_a_hint_or_an_end() {
        for (result, passed, hint) in [
            ("enroll-stage-passed", 1, "Lift the finger and touch again"),
            ("enroll-retry-scan", 0, "That did not read"),
            ("enroll-swipe-too-short", 0, "too short"),
            ("enroll-finger-not-centered", 0, "Center"),
            ("enroll-remove-and-retry", 0, "Lift the finger, then"),
        ] {
            let s = Setup::scanning("press");
            s.status(result, false);
            let progress = s.progress();
            assert_eq!((progress.done, progress.total), (passed, Some(5)));
            assert!(progress.hint.contains(hint), "{result}: {}", progress.hint);
        }
        let s = Setup::scanning("press");
        s.status("enroll-completed", true);
        assert_eq!(s.outcome(), Some(Outcome::Completed));
        s.wound_up();
        for result in [
            "enroll-failed",
            "enroll-data-full",
            "enroll-duplicate",
            "enroll-disconnected",
            "enroll-unknown-error",
            "enroll-something-new",
        ] {
            let s = Setup::scanning("press");
            s.status(result, true);
            assert!(matches!(s.outcome(), Some(Outcome::Failed(_))), "{result}");
            s.wound_up();
        }
        // One this does not know, that is no end, changes nothing.
        let s = Setup::scanning("swipe");
        assert!(s.progress().hint.starts_with("Swipe"));
        s.status("enroll-something-new", false);
        assert_eq!(s.outcome(), None);
    }

    #[test]
    fn canceling_stops_wherever_it_has_got_to() {
        // While claiming, while asking about the reader, and while scanning.
        for answered in [0, 1, 2] {
            let s = Setup::finger();
            s.job.start();
            if answered > 0 {
                s.fake.answer("Claim", unit());
            }
            if answered > 1 {
                s.fake.answer("GetAll", refused("x.Failed"));
            }
            s.job.finish(Outcome::Canceled);
            assert_eq!(s.outcome(), Some(Outcome::Canceled));
            s.wound_up();
            // What arrives later is not acted on.
            let sent = s.fake.methods();
            if answered == 0 {
                s.fake.answer("Claim", unit());
            }
            s.status("enroll-completed", true);
            s.job.finish(Outcome::Completed);
            assert_eq!(s.fake.methods(), sent);
            assert_eq!(s.outcome(), Some(Outcome::Canceled));
        }
    }

    #[test]
    fn a_busy_or_refused_reader_is_said() {
        for (name, words) in [
            ("net.reactivated.Fprint.Error.AlreadyInUse", "in use"),
            (
                "net.reactivated.Fprint.Error.PermissionDenied",
                "Permission",
            ),
            (
                "net.reactivated.Fprint.Error.NoSuchDevice",
                "No fingerprint",
            ),
            ("org.freedesktop.DBus.Error.ServiceUnknown", "not installed"),
        ] {
            let s = Setup::finger();
            s.job.start();
            s.fake.answer("Claim", refused(name));
            let Some(Outcome::Failed(why)) = s.outcome() else {
                panic!("{name}");
            };
            assert!(why.contains(words), "{name}: {why}");
        }
        // A refusal of EnrollStart itself.
        let s = Setup::finger();
        s.job.start();
        s.fake.answer("Claim", unit());
        s.fake.answer("GetAll", refused("x.Failed"));
        s.fake.answer("EnrollStart", refused("x.Error.Internal"));
        assert!(matches!(s.outcome(), Some(Outcome::Failed(_))));
        s.wound_up();
    }

    #[test]
    fn a_face_follows_gaze() {
        let s = Setup::new(Target::Face {
            user: "ada".into(),
            name: "glasses".into(),
        });
        s.job.start();
        assert_eq!(s.fake.arguments("Claim"), ("ada",).to_variant());
        s.fake.answer("Claim", unit());
        assert_eq!(s.fake.arguments("EnrollStart"), ("glasses",).to_variant());
        let status = |step: u32, done: bool, prompt: &str| {
            let arguments = ("glasses", step, 5u32, done, prompt, 0.0f64).to_variant();
            s.job.signal("EnrollStatus", &arguments);
        };
        status(2, false, "look-up");
        assert_eq!(s.progress().done, 2);
        assert!(s.progress().hint.contains("up"));
        s.job.signal("FaceStatus", &("too-dark",).to_variant());
        assert_eq!(s.progress().hint, "More light is needed");
        // Good again: the pose is still wanted.
        s.job.signal("FaceStatus", &("usable",).to_variant());
        assert!(s.progress().hint.contains("up"));
        s.job
            .signal("PreviewFrame", &(vec![0xff_u8, 0xd8],).to_variant());
        assert!(matches!(s.events.borrow().last(), Some(Event::Frame(_))));
        status(5, true, "completed");
        assert_eq!(s.outcome(), Some(Outcome::Completed));
        s.wound_up();

        for (prompt, outcome) in [
            ("cancelled", Some(Outcome::Canceled)),
            ("camera-failed", None),
            ("db-failed", None),
        ] {
            let s = Setup::new(Target::Face {
                user: "ada".into(),
                name: "x".into(),
            });
            s.job.start();
            s.fake.answer("Claim", unit());
            let arguments = ("x", 0u32, 5u32, true, prompt, -1.0f64).to_variant();
            s.job.signal("EnrollStatus", &arguments);
            match outcome {
                Some(outcome) => assert_eq!(s.outcome(), Some(outcome)),
                None => assert!(matches!(s.outcome(), Some(Outcome::Failed(_)))),
            }
        }
    }

    #[test]
    fn the_reader_is_listed_and_a_finger_removed_under_a_claim() {
        let fake = Rc::new(Fake::default());
        let found = Rc::new(RefCell::new(None));
        let kept = found.clone();
        read_reader(fake.clone(), move |reader| {
            *kept.borrow_mut() = Some(reader);
        });
        let device = ObjectPath::try_from("/d/0".to_owned()).unwrap();
        fake.answer("GetDefaultDevice", Ok((device,).to_variant()));
        fake.answer(
            "ListEnrolledFingers",
            refused("net.reactivated.Fprint.Error.NoEnrolledPrints"),
        );
        let reader = found.borrow_mut().take().unwrap().unwrap();
        assert!(reader.enrolled.is_empty());
        assert_eq!(reader.device, "/d/0");

        for (finger, method) in [
            (Some("left-thumb".to_owned()), "DeleteEnrolledFinger"),
            (None, "DeleteEnrolledFingers2"),
        ] {
            let fake = Rc::new(Fake::default());
            delete_from(fake.clone(), "/d/0".into(), finger, |result| {
                assert!(result.is_err());
            });
            fake.answer("Claim", unit());
            fake.answer(method, refused("x.PrintsNotDeleted"));
            fake.answer("Release", unit());
            assert_eq!(fake.methods(), ["Claim", method, "Release"]);
        }
    }

    #[test]
    fn nobody_enrolled_is_no_error() {
        let fake = Rc::new(Fake::default());
        let found = Rc::new(RefCell::new(None));
        let kept = found.clone();
        read_faces(fake.clone(), "ada".into(), move |faces| {
            *kept.borrow_mut() = Some(faces);
        });
        fake.answer("IsCameraAvailable", Ok((true,).to_variant()));
        fake.answer("HasEnrolledFaces", Ok((false,).to_variant()));
        let faces = found.borrow_mut().take().unwrap().unwrap();
        assert!(faces.camera && faces.names.is_empty());
        assert!(!fake.methods().contains(&"ListFaces".to_owned()));
    }

    #[test]
    fn faces_are_listed_by_name() {
        let fake = Rc::new(Fake::default());
        let found = Rc::new(RefCell::new(None));
        let kept = found.clone();
        read_faces(fake.clone(), "ada".into(), move |faces| {
            *kept.borrow_mut() = Some(faces);
        });
        fake.answer("IsCameraAvailable", Ok((true,).to_variant()));
        fake.answer("HasEnrolledFaces", Ok((true,).to_variant()));
        let list = vec![("default".to_owned(), 5u32, true, false)];
        fake.answer("ListFaces", Ok((list,).to_variant()));
        let faces = found.borrow_mut().take().unwrap().unwrap();
        assert_eq!(faces.names, ["default"]);
        assert!(faces.camera);
        assert_eq!(finger_label("left-thumb"), "Left thumb");
    }
}
