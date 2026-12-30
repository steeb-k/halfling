//! halfling as a BlueZ pairing agent: every question BlueZ can put while two
//! devices pair, turned into a request for a person.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use glib::Variant;
use glib::variant::{ObjectPath, ToVariant};

use crate::Secret;

pub(crate) const PATH: &str = "/dev/halfling/agent";
pub(crate) const INTERFACE_NAME: &str = "org.bluez.Agent1";
pub(crate) const INTERFACE: &str = r#"<node>
  <interface name="org.bluez.Agent1">
    <method name="Release"/>
    <method name="RequestPinCode">
      <arg type="o" direction="in"/>
      <arg type="s" direction="out"/>
    </method>
    <method name="DisplayPinCode">
      <arg type="o" direction="in"/>
      <arg type="s" direction="in"/>
    </method>
    <method name="RequestPasskey">
      <arg type="o" direction="in"/>
      <arg type="u" direction="out"/>
    </method>
    <method name="DisplayPasskey">
      <arg type="o" direction="in"/>
      <arg type="u" direction="in"/>
      <arg type="q" direction="in"/>
    </method>
    <method name="RequestConfirmation">
      <arg type="o" direction="in"/>
      <arg type="u" direction="in"/>
    </method>
    <method name="RequestAuthorization">
      <arg type="o" direction="in"/>
    </method>
    <method name="AuthorizeService">
      <arg type="o" direction="in"/>
      <arg type="s" direction="in"/>
    </method>
    <method name="Cancel"/>
  </interface>
</node>"#;

const REJECTED: &str = "org.bluez.Error.Rejected";
const CANCELED: &str = "org.bluez.Error.Canceled";

/// What BlueZ wants of a person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    /// Does the device show the same number?
    Confirm(u32),
    /// May it pair? There is nothing to compare.
    Authorize,
    /// May it use a service?
    Service(String),
    /// The device's PIN, to be typed here.
    PinCode,
    /// The device's six digits, to be typed here.
    Passkey,
    /// A PIN to be typed on the device.
    ShowPin(String),
    /// Digits to be typed on the device, and how many have been.
    ShowPasskey(u32, u16),
}

impl Ask {
    /// Whether it is only to be read, BlueZ not waiting for an answer.
    pub fn is_display(&self) -> bool {
        matches!(self, Self::ShowPin(_) | Self::ShowPasskey(..))
    }

    pub fn takes_text(&self) -> bool {
        matches!(self, Self::PinCode | Self::Passkey)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingRequest {
    pub id: u64,
    /// The device's object.
    pub device: String,
    pub ask: Ask,
}

/// What a person said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    Yes,
    No,
    Typed(Secret),
}

pub(crate) type Reply = Box<dyn FnOnce(Result<Variant, &'static str>)>;

struct Waiting {
    request: PairingRequest,
    /// `None` for what is only shown.
    reply: Option<Reply>,
}

pub(crate) struct Agent {
    waiting: RefCell<Vec<Waiting>>,
    last: Cell<u64>,
    can_ask: Box<dyn Fn() -> bool>,
    changed: Box<dyn Fn()>,
}

fn nothing() -> Variant {
    Variant::tuple_from_iter(std::iter::empty::<Variant>())
}

impl Agent {
    pub fn new(can_ask: impl Fn() -> bool + 'static, changed: impl Fn() + 'static) -> Rc<Self> {
        Rc::new(Self {
            waiting: RefCell::default(),
            last: Cell::new(0),
            can_ask: Box::new(can_ask),
            changed: Box::new(changed),
        })
    }

    pub fn requests(&self) -> Vec<PairingRequest> {
        self.waiting
            .borrow()
            .iter()
            .map(|w| w.request.clone())
            .collect()
    }

    /// One call on the exported object.
    pub fn call(&self, method: &str, arguments: &Variant, reply: Reply) {
        let device = (arguments.n_children() > 0)
            .then(|| arguments.child_value(0))
            .and_then(|path| path.str().map(str::to_owned))
            .unwrap_or_default();
        let second = (arguments.n_children() > 1).then(|| arguments.child_value(1));
        let number = second.as_ref().and_then(Variant::get::<u32>);
        let text = second.as_ref().and_then(|v| v.str().map(str::to_owned));
        let ask = match method {
            "Release" | "Cancel" => {
                self.clear(None);
                return reply(Ok(nothing()));
            }
            "RequestPinCode" => Ask::PinCode,
            "RequestPasskey" => Ask::Passkey,
            "RequestConfirmation" => match number {
                Some(passkey) => Ask::Confirm(passkey),
                None => return reply(Err(REJECTED)),
            },
            "RequestAuthorization" => Ask::Authorize,
            "AuthorizeService" => Ask::Service(text.unwrap_or_default()),
            "DisplayPinCode" => Ask::ShowPin(text.unwrap_or_default()),
            "DisplayPasskey" => Ask::ShowPasskey(
                number.unwrap_or_default(),
                (arguments.n_children() > 2)
                    .then(|| arguments.child_value(2))
                    .and_then(|v| v.get::<u16>())
                    .unwrap_or_default(),
            ),
            _ => return reply(Err(REJECTED)),
        };
        if !(self.can_ask)() {
            return reply(Err(REJECTED));
        }
        // One question of a device at a time: a newer one replaces the older,
        // as with each digit typed.
        let same = self
            .waiting
            .borrow()
            .iter()
            .find(|w| w.request.device == device)
            .map(|w| w.request.id);
        self.clear(Some(&device));
        let id = same.filter(|_| ask.is_display()).unwrap_or_else(|| {
            self.last.set(self.last.get() + 1);
            self.last.get()
        });
        let reply = if ask.is_display() {
            reply(Ok(nothing()));
            None
        } else {
            Some(reply)
        };
        self.waiting.borrow_mut().push(Waiting {
            request: PairingRequest { id, device, ask },
            reply,
        });
        (self.changed)();
    }

    /// Drops what waits for this device, or for all of them.
    pub fn clear(&self, device: Option<&str>) {
        let gone: Vec<Waiting> = {
            let mut waiting = self.waiting.borrow_mut();
            let (gone, kept) = std::mem::take(&mut *waiting)
                .into_iter()
                .partition(|w| device.is_none_or(|d| w.request.device == d));
            *waiting = kept;
            gone
        };
        if gone.is_empty() {
            return;
        }
        for one in gone {
            if let Some(reply) = one.reply {
                reply(Err(CANCELED));
            }
        }
        (self.changed)();
    }

    /// Answers a request. An unfit answer, such as letters for a passkey,
    /// leaves it waiting.
    pub fn answer(&self, id: u64, answer: Answer) -> Result<(), String> {
        let at = self
            .waiting
            .borrow()
            .iter()
            .position(|w| w.request.id == id)
            .ok_or("That request is over")?;
        let value = match (&self.waiting.borrow()[at].request.ask, &answer) {
            (_, Answer::No) => Err(REJECTED),
            (Ask::PinCode, Answer::Typed(pin)) => {
                if !(1..=16).contains(&pin.expose().len()) {
                    return Err("A PIN has 1 to 16 characters".into());
                }
                Ok(Variant::tuple_from_iter([pin.expose().to_variant()]))
            }
            (Ask::Passkey, Answer::Typed(digits)) => {
                let number: u32 = digits
                    .expose()
                    .trim()
                    .parse()
                    .ok()
                    .filter(|&n| n <= 999_999)
                    .ok_or("A passkey is a number of up to six digits")?;
                Ok(Variant::tuple_from_iter([number.to_variant()]))
            }
            (ask, Answer::Yes) if !ask.takes_text() => Ok(nothing()),
            _ => return Err("That is not an answer to this".into()),
        };
        let one = self.waiting.borrow_mut().remove(at);
        if let Some(reply) = one.reply {
            reply(value);
        }
        (self.changed)();
        Ok(())
    }
}

/// The arguments of `AgentManager1.RegisterAgent`.
pub(crate) fn registration() -> Option<Variant> {
    Some(Variant::tuple_from_iter([
        ObjectPath::try_from(PATH.to_owned()).ok()?.to_variant(),
        "KeyboardDisplay".to_variant(),
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;

    type Outcome = Rc<RefCell<Option<Result<Variant, &'static str>>>>;

    fn call(agent: &Agent, method: &str, arguments: &str) -> Outcome {
        let outcome = Outcome::default();
        let sink = outcome.clone();
        agent.call(
            method,
            &Variant::parse(None, arguments).unwrap(),
            Box::new(move |result| {
                sink.replace(Some(result));
            }),
        );
        outcome
    }

    const DEVICE: &str = "(objectpath '/dev_1',)";

    fn typed(text: &str) -> Answer {
        Answer::Typed(Secret::new(text))
    }

    #[test]
    fn every_question_and_its_answer() {
        let agent = Agent::new(|| true, || {});
        let id = |agent: &Agent| agent.requests()[0].id;

        let outcome = call(&agent, "RequestPinCode", DEVICE);
        assert!(agent.answer(id(&agent), Answer::Yes).is_err());
        assert!(agent.answer(id(&agent), typed("")).is_err());
        agent.answer(id(&agent), typed("0000")).unwrap();
        assert_eq!(
            outcome
                .borrow()
                .as_ref()
                .unwrap()
                .as_ref()
                .unwrap()
                .print(false),
            "('0000',)"
        );

        let outcome = call(&agent, "RequestPasskey", DEVICE);
        assert!(agent.answer(id(&agent), typed("12a")).is_err());
        assert!(agent.answer(id(&agent), typed("1000000")).is_err());
        agent.answer(id(&agent), typed("001234")).unwrap();
        assert_eq!(
            outcome
                .borrow()
                .as_ref()
                .unwrap()
                .as_ref()
                .unwrap()
                .print(false),
            "(1234,)"
        );

        for (method, arguments, ask) in [
            (
                "RequestConfirmation",
                "(objectpath '/dev_1', uint32 42)",
                Ask::Confirm(42),
            ),
            ("RequestAuthorization", DEVICE, Ask::Authorize),
            (
                "AuthorizeService",
                "(objectpath '/dev_1', 'uuid')",
                Ask::Service("uuid".into()),
            ),
        ] {
            for (answer, accepted) in [(Answer::Yes, true), (Answer::No, false)] {
                let outcome = call(&agent, method, arguments);
                assert_eq!(agent.requests()[0].ask, ask);
                agent.answer(id(&agent), answer).unwrap();
                assert_eq!(outcome.borrow().as_ref().unwrap().is_ok(), accepted);
                assert!(agent.requests().is_empty());
            }
        }
    }

    #[test]
    fn shown_codes_follow_the_typing_until_canceled() {
        let agent = Agent::new(|| true, || {});
        let shown = call(
            &agent,
            "DisplayPasskey",
            "(objectpath '/dev_1', uint32 7, uint16 0)",
        );
        assert!(shown.borrow().as_ref().unwrap().is_ok());
        let first = agent.requests()[0].id;
        call(
            &agent,
            "DisplayPasskey",
            "(objectpath '/dev_1', uint32 7, uint16 2)",
        );
        let requests = agent.requests();
        assert_eq!(
            (requests.len(), requests[0].id, &requests[0].ask),
            (1, first, &Ask::ShowPasskey(7, 2))
        );
        call(&agent, "Cancel", "()");
        assert!(agent.requests().is_empty());

        call(&agent, "DisplayPinCode", "(objectpath '/dev_1', '1234')");
        assert_eq!(agent.requests()[0].ask, Ask::ShowPin("1234".into()));
        agent.clear(Some("/dev_1"));
        assert!(agent.requests().is_empty());
    }

    #[test]
    fn cancellation_and_nobody_to_ask() {
        let agent = Agent::new(|| true, || {});
        let outcome = call(&agent, "RequestPinCode", DEVICE);
        call(&agent, "Cancel", "()");
        assert_eq!(*outcome.borrow(), Some(Err(CANCELED)));
        assert!(agent.answer(1, Answer::Yes).is_err());

        let agent = Agent::new(|| false, || {});
        let outcome = call(&agent, "RequestAuthorization", DEVICE);
        assert_eq!(*outcome.borrow(), Some(Err(REJECTED)));
        assert!(agent.requests().is_empty());
    }
}
