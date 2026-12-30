//! halfling as a NetworkManager secret agent: asked for a password, it has a
//! person type it and hands it over. It keeps none, and saves none: what
//! NetworkManager is to keep, it keeps itself.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use glib::Variant;
use glib::variant::{ObjectPath, ToVariant};

use super::profile::{EAP, Profile, SECURITY, WIFI, WIREGUARD};
use crate::Secret;

pub(crate) const PATH: &str = "/org/freedesktop/NetworkManager/SecretAgent";
pub(crate) const INTERFACE_NAME: &str = "org.freedesktop.NetworkManager.SecretAgent";
pub(crate) const INTERFACE: &str = r#"<node>
  <interface name="org.freedesktop.NetworkManager.SecretAgent">
    <method name="GetSecrets">
      <arg type="a{sa{sv}}" direction="in"/>
      <arg type="o" direction="in"/>
      <arg type="s" direction="in"/>
      <arg type="as" direction="in"/>
      <arg type="u" direction="in"/>
      <arg type="a{sa{sv}}" direction="out"/>
    </method>
    <method name="CancelGetSecrets">
      <arg type="o" direction="in"/>
      <arg type="s" direction="in"/>
    </method>
    <method name="SaveSecrets">
      <arg type="a{sa{sv}}" direction="in"/>
      <arg type="o" direction="in"/>
    </method>
    <method name="DeleteSecrets">
      <arg type="a{sa{sv}}" direction="in"/>
      <arg type="o" direction="in"/>
    </method>
  </interface>
</node>"#;

const NO_SECRETS: &str = "org.freedesktop.NetworkManager.SecretAgent.NoSecrets";
const CANCELED: &str = "org.freedesktop.NetworkManager.SecretAgent.UserCanceled";

// `NMSecretAgentGetSecretsFlags`.
const ALLOW_INTERACTION: u32 = 1;
const REQUEST_NEW: u32 = 2;

/// What NetworkManager wants to have typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretRequest {
    pub id: u64,
    /// The connection's name, which is the network's.
    pub name: String,
    pub kind: SecretKind,
    /// What was there has been refused.
    pub retry: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretKind {
    /// A Wi-Fi network's password.
    Wifi,
    /// The password that goes with this identity.
    Enterprise(String),
    /// A WireGuard private key.
    WireGuard,
}

/// How a request is answered: with the values or with an error.
pub(crate) type Reply = Box<dyn FnOnce(Result<Variant, &'static str>)>;

struct Waiting {
    request: SecretRequest,
    path: String,
    setting: String,
    reply: Reply,
}

pub(crate) struct Agent {
    waiting: RefCell<Vec<Waiting>>,
    last: Cell<u64>,
    /// Whether this process can ask a person just now.
    can_ask: Box<dyn Fn() -> bool>,
    changed: Box<dyn Fn()>,
}

/// `{setting: {key: <value>}}` in a tuple, as the answer is sent.
fn answer(setting: &str, key: &str, value: &str) -> Variant {
    let mut profile = Profile::default();
    profile.set(setting, key, value);
    Variant::tuple_from_iter([profile.to_variant()])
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

    pub fn requests(&self) -> Vec<SecretRequest> {
        self.waiting
            .borrow()
            .iter()
            .map(|w| w.request.clone())
            .collect()
    }

    /// One call on the exported object.
    pub fn call(&self, method: &str, arguments: &Variant, reply: Reply) {
        let empty = || Variant::tuple_from_iter(std::iter::empty::<Variant>());
        match method {
            "GetSecrets" => self.asked(arguments, reply),
            "CancelGetSecrets" => {
                if let Some((path, setting)) = arguments.get::<(ObjectPath, String)>() {
                    self.drop_requests(path.as_str(), &setting);
                }
                reply(Ok(empty()));
            }
            // Nothing is kept here, so there is nothing to do.
            "SaveSecrets" | "DeleteSecrets" => reply(Ok(empty())),
            _ => reply(Err(NO_SECRETS)),
        }
    }

    fn asked(&self, arguments: &Variant, reply: Reply) {
        if arguments.n_children() != 5 {
            return reply(Err(NO_SECRETS));
        }
        let profile = Profile::from_variant(&arguments.child_value(0));
        let path = arguments
            .child_value(1)
            .str()
            .unwrap_or_default()
            .to_owned();
        let setting = arguments
            .child_value(2)
            .str()
            .unwrap_or_default()
            .to_owned();
        let flags = arguments.child_value(4).get::<u32>().unwrap_or_default();
        if flags & (ALLOW_INTERACTION | REQUEST_NEW) == 0 || !(self.can_ask)() {
            return reply(Err(NO_SECRETS));
        }
        let management: String = profile.get(SECURITY, "key-mgmt").unwrap_or_default();
        let methods: Vec<String> = profile.get(EAP, "eap").unwrap_or_default();
        let hints: Vec<String> = arguments.child_value(3).get().unwrap_or_default();
        let kind = match setting.as_str() {
            // WEP's keys are others, and not what would be typed here.
            SECURITY if profile.kind() == WIFI && !matches!(&*management, "none" | "ieee8021x") => {
                SecretKind::Wifi
            }
            // A certificate's own password is not the account's.
            EAP if !methods.iter().any(|m| m == "tls") => SecretKind::Enterprise(crate::plain(
                &profile.get::<String>(EAP, "identity").unwrap_or_default(),
            )),
            // A key shared with one peer is not the private key.
            WIREGUARD if !hints.iter().any(|h| h.starts_with("peers.")) => SecretKind::WireGuard,
            // Other kinds of VPN have secrets of their own shapes.
            _ => return reply(Err(NO_SECRETS)),
        };
        self.drop_requests(&path, &setting);
        self.last.set(self.last.get() + 1);
        self.waiting.borrow_mut().push(Waiting {
            request: SecretRequest {
                id: self.last.get(),
                name: crate::plain(&profile.id()),
                kind,
                retry: flags & REQUEST_NEW != 0,
            },
            path,
            setting,
            reply,
        });
        (self.changed)();
    }

    fn drop_requests(&self, path: &str, setting: &str) {
        let dropped: Vec<Waiting> = {
            let mut waiting = self.waiting.borrow_mut();
            let (gone, kept) = std::mem::take(&mut *waiting)
                .into_iter()
                .partition(|w| w.path == path && w.setting == setting);
            *waiting = kept;
            gone
        };
        if !dropped.is_empty() {
            for one in dropped {
                (one.reply)(Err(CANCELED));
            }
            (self.changed)();
        }
    }

    /// What was typed, or `None` to decline. False if the request has gone.
    pub fn answer(&self, id: u64, typed: Option<Secret>) -> bool {
        let found = {
            let mut waiting = self.waiting.borrow_mut();
            let at = waiting.iter().position(|w| w.request.id == id);
            at.map(|at| waiting.remove(at))
        };
        let Some(one) = found else { return false };
        match typed {
            Some(secret) => {
                let key = match one.request.kind {
                    SecretKind::Wifi => "psk",
                    SecretKind::Enterprise(_) => "password",
                    SecretKind::WireGuard => "private-key",
                };
                (one.reply)(Ok(answer(&one.setting, key, secret.expose())));
            }
            None => (one.reply)(Err(CANCELED)),
        }
        (self.changed)();
        true
    }

    /// NetworkManager went away: nobody is waiting any more.
    pub fn forget(&self) {
        let dropped = self.waiting.take();
        if !dropped.is_empty() {
            (self.changed)();
        }
    }
}

/// The argument of `AgentManager.Register`.
pub(crate) fn registration(identifier: &str) -> Variant {
    (identifier,).to_variant()
}

#[cfg(test)]
mod tests {
    use super::*;

    type Outcome = Rc<RefCell<Option<Result<Variant, &'static str>>>>;

    fn reply() -> (Reply, Outcome) {
        let outcome = Outcome::default();
        let sink = outcome.clone();
        (
            Box::new(move |result| {
                sink.replace(Some(result));
            }),
            outcome,
        )
    }

    fn request(setting: &str, flags: u32, path: &str) -> Variant {
        let mut profile = Profile::default();
        profile.set("connection", "id", "home");
        profile.set("connection", "type", WIFI);
        profile.set(EAP, "identity", "me");
        Variant::tuple_from_iter([
            profile.to_variant(),
            ObjectPath::try_from(path.to_owned()).unwrap().to_variant(),
            setting.to_variant(),
            Vec::<String>::new().to_variant(),
            flags.to_variant(),
        ])
    }

    fn agent(can: bool) -> Rc<Agent> {
        Agent::new(move || can, || {})
    }

    #[test]
    fn a_password_typed_is_handed_over_once() {
        let agent = agent(true);
        let (send, outcome) = reply();
        agent.call("GetSecrets", &request(SECURITY, 3, "/s/1"), send);
        let [asked] = &agent.requests()[..] else {
            panic!("no request");
        };
        assert_eq!(
            (asked.name.as_str(), &asked.kind, asked.retry),
            ("home", &SecretKind::Wifi, true)
        );
        assert!(outcome.borrow().is_none());
        assert!(agent.answer(asked.id, Some(Secret::new("sesame123"))));
        let sent = outcome.borrow_mut().take().unwrap().unwrap();
        let sent = Profile::from_variant(&sent.child_value(0));
        assert_eq!(sent.get(SECURITY, "psk"), Some("sesame123".to_owned()));
        assert!(!agent.answer(asked.id, None));
        assert!(!format!("{asked:?} {sent:?}").contains("sesame"));
    }

    #[test]
    fn a_secret_of_another_shape_is_not_asked_for() {
        let ask = |setting: &str, change: &dyn Fn(&mut Profile), hints: &[&str]| {
            let mut profile = Profile::default();
            profile.set("connection", "type", WIFI);
            change(&mut profile);
            let agent = agent(true);
            let (send, _) = reply();
            let hints: Vec<String> = hints.iter().map(|h| (*h).to_owned()).collect();
            let arguments = Variant::tuple_from_iter([
                profile.to_variant(),
                ObjectPath::try_from("/s/1").unwrap().to_variant(),
                setting.to_variant(),
                hints.to_variant(),
                1u32.to_variant(),
            ]);
            agent.call("GetSecrets", &arguments, send);
            agent.requests().len()
        };
        assert_eq!(
            ask(SECURITY, &|p| p.set(SECURITY, "key-mgmt", "none"), &[]),
            0
        );
        assert_eq!(
            ask(SECURITY, &|p| p.set(SECURITY, "key-mgmt", "sae"), &[]),
            1
        );
        assert_eq!(ask(EAP, &|p| p.set(EAP, "eap", vec!["tls"]), &[]), 0);
        assert_eq!(ask(EAP, &|p| p.set(EAP, "eap", vec!["peap"]), &[]), 1);
        assert_eq!(ask(WIREGUARD, &|_| {}, &["peers.abc.preshared-key"]), 0);
        assert_eq!(ask(WIREGUARD, &|_| {}, &["private-key"]), 1);
    }

    #[test]
    fn every_other_outcome() {
        // Not to bother anybody, nobody to ask, and a kind not handled.
        for (can, setting, flags) in [(true, SECURITY, 0), (false, SECURITY, 1), (true, "vpn", 1)] {
            let agent = agent(can);
            let (send, outcome) = reply();
            agent.call("GetSecrets", &request(setting, flags, "/s/1"), send);
            assert_eq!(outcome.borrow_mut().take(), Some(Err(NO_SECRETS)));
            assert!(agent.requests().is_empty());
        }
        // Declined, taken back by NetworkManager, asked again, and gone.
        let agent = agent(true);
        let (send, outcome) = reply();
        agent.call("GetSecrets", &request(EAP, 1, "/s/1"), send);
        assert_eq!(
            agent.requests()[0].kind,
            SecretKind::Enterprise("me".into())
        );
        agent.answer(agent.requests()[0].id, None);
        assert_eq!(outcome.borrow_mut().take(), Some(Err(CANCELED)));

        let (send, first) = reply();
        agent.call("GetSecrets", &request(SECURITY, 1, "/s/1"), send);
        let (send, second) = reply();
        agent.call("GetSecrets", &request(SECURITY, 1, "/s/1"), send);
        assert_eq!(first.borrow_mut().take(), Some(Err(CANCELED)));
        assert_eq!(agent.requests().len(), 1);
        let cancel = Variant::tuple_from_iter([
            ObjectPath::try_from("/s/1").unwrap().to_variant(),
            SECURITY.to_variant(),
        ]);
        let (send, _) = reply();
        agent.call("CancelGetSecrets", &cancel, send);
        assert_eq!(second.borrow_mut().take(), Some(Err(CANCELED)));
        assert!(agent.requests().is_empty());
        let (send, _) = reply();
        agent.call("GetSecrets", &request(SECURITY, 1, "/s/1"), send);
        agent.forget();
        assert!(agent.requests().is_empty());
    }
}
