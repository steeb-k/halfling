//! `org.freedesktop.Notifications` on the session bus.
//!
//! The name is asked for without taking it from anyone: behind another server
//! halfling waits in line, and the bus hands the name over when that one goes.

use std::rc::{Rc, Weak};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use gio::prelude::*;
use glib::Variant;
use glib::variant::ToVariant;
use halfling_ipc::notification::{Action, Urgency};

use super::Inner;
use super::image::{self, Image, Raw};
use super::markup;
use super::model::{Notification, Signal};

const NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";

const INTERFACE: &str = r#"<node>
  <interface name="org.freedesktop.Notifications">
    <method name="Notify">
      <arg type="s" direction="in"/>
      <arg type="u" direction="in"/>
      <arg type="s" direction="in"/>
      <arg type="s" direction="in"/>
      <arg type="s" direction="in"/>
      <arg type="as" direction="in"/>
      <arg type="a{sv}" direction="in"/>
      <arg type="i" direction="in"/>
      <arg type="u" direction="out"/>
    </method>
    <method name="CloseNotification">
      <arg type="u" direction="in"/>
    </method>
    <method name="GetCapabilities">
      <arg type="as" direction="out"/>
    </method>
    <method name="GetServerInformation">
      <arg type="s" direction="out"/>
      <arg type="s" direction="out"/>
      <arg type="s" direction="out"/>
      <arg type="s" direction="out"/>
    </method>
    <signal name="NotificationClosed">
      <arg type="u"/>
      <arg type="u"/>
    </signal>
    <signal name="ActionInvoked">
      <arg type="u"/>
      <arg type="s"/>
    </signal>
  </interface>
</node>"#;

/// No `persistence`: an expired popup is reported as such, though it stays in
/// the list.
const CAPABILITIES: [&str; 5] = [
    "actions",
    "body",
    "body-hyperlinks",
    "body-markup",
    "icon-static",
];

const APP_NAME_CHARS: usize = 128;
const SUMMARY_CHARS: usize = 512;
const LABEL_CHARS: usize = 128;
/// Longest icon name, path or action key, in bytes.
const NAME_BYTES: usize = 4096;
const MOST_ACTIONS: usize = 8;

#[derive(Default)]
pub(super) struct Server {
    connection: Option<gio::DBusConnection>,
}

impl Server {
    pub(super) fn emit(&self, signals: &[Signal]) {
        let Some(connection) = &self.connection else {
            return;
        };
        for signal in signals {
            let (name, parameters) = match signal {
                Signal::Closed(id, reason) => {
                    ("NotificationClosed", (*id, *reason as u32).to_variant())
                }
                Signal::Action(id, key) => ("ActionInvoked", (*id, key.as_str()).to_variant()),
            };
            if let Err(error) = connection.emit_signal(None, PATH, NAME, name, Some(&parameters)) {
                log::warn!("cannot send {name}: {error}");
            }
        }
    }
}

/// Lasts as long as the process.
pub(super) fn own(inner: &Rc<Inner>) {
    let weak = Rc::downgrade(inner);
    let on_bus = weak.clone();
    let owned = weak.clone();
    let lost = weak;
    let _ = gio::bus_own_name(
        gio::BusType::Session,
        NAME,
        gio::BusNameOwnerFlags::NONE,
        move |connection, _| serve(&on_bus, connection),
        move |_, _| {
            log::info!("serving notifications");
            available(&owned, true);
        },
        move |connection, _| {
            if connection.is_some() {
                log::warn!(
                    "another notification server holds {NAME}; halfling takes over when it leaves"
                );
            } else {
                log::warn!("cannot reach the session bus; there will be no notifications");
            }
            available(&lost, false);
        },
    );
}

fn available(inner: &Weak<Inner>, available: bool) {
    if let Some(inner) = inner.upgrade() {
        inner.available.set(available);
        inner.store.invalidate();
    }
}

/// Puts the object up, before the name is asked for.
fn serve(inner: &Weak<Inner>, connection: gio::DBusConnection) {
    let Some(strong) = inner.upgrade() else {
        return;
    };
    let info = gio::DBusNodeInfo::for_xml(INTERFACE)
        .ok()
        .and_then(|node| node.lookup_interface(NAME));
    let Some(info) = info else {
        log::error!("the notification interface cannot be read");
        return;
    };
    let weak = inner.clone();
    let registered = connection
        .register_object(PATH, &info)
        .method_call(move |_, sender, _, _, method, parameters, invocation| {
            let Some(inner) = weak.upgrade() else { return };
            call(
                &inner,
                sender.unwrap_or_default(),
                method,
                &parameters,
                invocation,
            );
        })
        .build();
    if let Err(error) = registered {
        log::error!("cannot serve notifications: {error}");
        return;
    }
    // Which senders are still there to hear about their actions.
    let weak = inner.clone();
    #[allow(deprecated)]
    let _ = connection.signal_subscribe(
        Some("org.freedesktop.DBus"),
        Some("org.freedesktop.DBus"),
        Some("NameOwnerChanged"),
        Some("/org/freedesktop/DBus"),
        None,
        gio::DBusSignalFlags::NONE,
        move |_, _, _, _, _, parameters| {
            let Some(inner) = weak.upgrade() else { return };
            let Some((name, _, new)) = parameters.get::<(String, String, String)>() else {
                return;
            };
            if name.starts_with(':')
                && new.is_empty()
                && inner.center.borrow_mut().sender_gone(&name)
            {
                inner.store.invalidate();
            }
        },
    );
    strong.server.borrow_mut().connection = Some(connection);
}

fn call(
    inner: &Rc<Inner>,
    sender: &str,
    method: &str,
    parameters: &Variant,
    invocation: gio::DBusMethodInvocation,
) {
    match method {
        "Notify" => {
            let Some(request) = parse(parameters) else {
                invocation.return_dbus_error(
                    "org.freedesktop.DBus.Error.InvalidArgs",
                    "unexpected arguments",
                );
                return;
            };
            if inner.own.is_niris(&request.notification) {
                // halfling says it itself.
                let id = inner.center.borrow_mut().unused_id();
                invocation.return_value(Some(&(id,).to_variant()));
                return;
            }
            inner.own.taken(request.replaces);
            let (id, signals) = inner.center.borrow_mut().notify(
                request.notification,
                request.replaces,
                request.expire_timeout,
                sender,
                Instant::now(),
            );
            // The id first: a signal about it means nothing before that.
            invocation.return_value(Some(&(id,).to_variant()));
            inner.after(&signals);
        }
        "CloseNotification" => {
            let id = parameters.get::<(u32,)>().map_or(0, |(id,)| id);
            let signals = inner.center.borrow_mut().close(id, Instant::now());
            invocation.return_value(None);
            inner.after(&signals);
        }
        "GetCapabilities" => {
            let capabilities: Vec<&str> = CAPABILITIES.into();
            invocation.return_value(Some(&(capabilities,).to_variant()));
        }
        "GetServerInformation" => {
            let information = ("halfling", "halfling", env!("CARGO_PKG_VERSION"), "1.2");
            invocation.return_value(Some(&information.to_variant()));
        }
        _ => invocation
            .return_dbus_error("org.freedesktop.DBus.Error.UnknownMethod", "no such method"),
    }
}

struct Request {
    notification: Notification,
    replaces: u32,
    expire_timeout: i32,
}

/// Whether `name` could be the name of an icon or of a desktop entry.
fn is_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-+".contains(&b))
}

/// An icon as sent: a name, a path or a `file` URI.
fn icon(text: &str) -> Option<String> {
    if text.len() > NAME_BYTES {
        return None;
    }
    if text.starts_with("file://") {
        let path = gio::File::for_uri(text).path()?;
        return path.to_str().map(str::to_owned);
    }
    (text.starts_with('/') || is_name(text)).then(|| text.to_owned())
}

/// Out of any number of variants around it.
fn unboxed(mut value: Variant) -> Variant {
    while value.type_() == glib::VariantTy::VARIANT {
        match value.as_variant() {
            Some(inner) => value = inner,
            None => break,
        }
    }
    value
}

fn number(value: &Variant) -> Option<i64> {
    value
        .get::<u8>()
        .map(i64::from)
        .or_else(|| value.get::<i32>().map(i64::from))
        .or_else(|| value.get::<u32>().map(i64::from))
        .or_else(|| value.get::<i64>())
        .or_else(|| value.get::<bool>().map(i64::from))
}

fn picture(value: &Variant) -> Option<Image> {
    if value.type_().as_str() != "(iiibiiay)" {
        return None;
    }
    let data = value.child_value(6);
    image::take(Raw {
        width: value.child_value(0).get()?,
        height: value.child_value(1).get()?,
        rowstride: value.child_value(2).get()?,
        has_alpha: value.child_value(3).get()?,
        bits: value.child_value(4).get()?,
        channels: value.child_value(5).get()?,
        data: data.fixed_array::<u8>().ok()?,
    })
}

fn actions(list: &Variant) -> Vec<Action> {
    let mut actions: Vec<Action> = Vec::new();
    let mut words = list.iter();
    while let (Some(key), Some(label)) = (words.next(), words.next()) {
        let (Some(key), Some(label)) = (key.str(), label.str()) else {
            continue;
        };
        // The key goes back as it came, so it cannot be shortened.
        if key.len() > NAME_BYTES || actions.iter().any(|a| a.key == key) {
            continue;
        }
        actions.push(Action {
            key: key.to_owned(),
            label: markup::line(label, LABEL_CHARS),
        });
        if actions.len() == MOST_ACTIONS {
            break;
        }
    }
    actions
}

/// The arguments of `Notify`, `(susssasa{sv}i)`, made safe.
fn parse(parameters: &Variant) -> Option<Request> {
    if parameters.type_().as_str() != "(susssasa{sv}i)" {
        return None;
    }
    let part = |at| parameters.child_value(at);
    let (app_name, app_icon, summary, body) = (part(0), part(2), part(3), part(4));

    let mut urgency = Urgency::Normal;
    let (mut transient, mut resident) = (false, false);
    let (mut data, mut old_data) = (None, None);
    let (mut image_path, mut old_path) = (None, None);
    let mut desktop_entry = None;
    for hint in part(6).iter() {
        let name = hint.child_value(0);
        let value = unboxed(hint.child_value(1));
        let flag = || number(&value).is_some_and(|n| n != 0);
        match name.str() {
            Some("urgency") => {
                urgency = match number(&value) {
                    Some(0) => Urgency::Low,
                    Some(2) => Urgency::Critical,
                    _ => Urgency::Normal,
                };
            }
            Some("transient") => transient = flag(),
            Some("resident") => resident = flag(),
            Some("image-data" | "image_data") => data = picture(&value).or(data),
            Some("icon_data") => old_data = picture(&value),
            Some("image-path") => image_path = value.str().and_then(icon),
            Some("image_path") => old_path = value.str().and_then(icon),
            Some("desktop-entry") => {
                desktop_entry = value.str().filter(|s| is_name(s)).map(str::to_owned);
            }
            _ => {}
        }
    }
    let app_icon = app_icon.str().and_then(icon);
    let image_path = image_path.or(old_path);
    let image = data.or_else(|| old_data.filter(|_| image_path.is_none() && app_icon.is_none()));

    Some(Request {
        notification: Notification {
            id: 0,
            app_name: markup::line(app_name.str()?, APP_NAME_CHARS),
            app_icon,
            desktop_entry,
            image,
            image_path,
            summary: markup::line(summary.str()?, SUMMARY_CHARS),
            body: markup::body(body.str()?),
            actions: actions(&part(5)),
            urgency,
            transient,
            resident,
            time: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |since| since.as_secs() as i64),
        },
        replaces: part(1).get()?,
        expire_timeout: part(7).get()?,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn notify(actions: &[&str], hints: &[(&str, Variant)], body: &str, app_icon: &str) -> Request {
        let hints: HashMap<String, Variant> = hints
            .iter()
            .map(|(name, value)| ((*name).to_owned(), value.clone()))
            .collect();
        let actions: Vec<String> = actions.iter().map(|a| (*a).to_owned()).collect();
        let parameters = (
            "app\nname",
            7_u32,
            app_icon,
            "sum",
            body,
            actions,
            hints,
            -1_i32,
        )
            .to_variant();
        parse(&parameters).unwrap()
    }

    #[test]
    fn the_arguments_are_read() {
        let request = notify(
            &["default", "Open", "x", "X", "x", "again", "odd"],
            &[
                ("urgency", 2_u8.to_variant()),
                ("transient", true.to_variant()),
                ("resident", 1_i32.to_variant().to_variant()),
                ("desktop-entry", "org.example.App".to_variant()),
                ("image-path", "file:///tmp/a%20b.png".to_variant()),
            ],
            "<b>hi</b><script>",
            "dialog-information",
        );
        assert_eq!((request.replaces, request.expire_timeout), (7, -1));
        let n = request.notification;
        assert_eq!(n.app_name, "app name");
        assert_eq!(n.body.markup, "<b>hi</b>&lt;script&gt;");
        assert_eq!(n.urgency, Urgency::Critical);
        assert!(n.transient && n.resident);
        assert_eq!(n.app_icon.as_deref(), Some("dialog-information"));
        assert_eq!(n.desktop_entry.as_deref(), Some("org.example.App"));
        assert_eq!(n.image_path.as_deref(), Some("/tmp/a b.png"));
        let keys: Vec<_> = n.actions.iter().map(|a| a.key.as_str()).collect();
        assert_eq!(keys, ["default", "x"]);
    }

    #[test]
    fn what_is_oversized_or_odd_is_bounded() {
        let many: Vec<String> = (0..100).map(|n| n.to_string()).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        let long = "x".repeat(100_000);
        let request = notify(
            &many,
            &[
                ("urgency", "high".to_variant()),
                ("image-data", "not a picture".to_variant()),
                ("desktop-entry", "../../etc".to_variant()),
            ],
            &long,
            &long,
        );
        let n = request.notification;
        assert_eq!(n.actions.len(), MOST_ACTIONS);
        assert_eq!(n.body.text.len(), markup::BODY_CHARS);
        assert_eq!(n.urgency, Urgency::Normal);
        assert_eq!((n.app_icon, n.desktop_entry, n.image), (None, None, None));
        assert!(parse(&("wrong",).to_variant()).is_none());
        assert_eq!(icon("../x"), None);
        assert_eq!(icon("http://x/y.png"), None);
    }

    #[test]
    fn pictures_are_taken_from_the_hint() {
        let data = vec![9_u8; 2 * 2 * 4];
        let hint = (2_i32, 2_i32, 8_i32, true, 8_i32, 4_i32, data).to_variant();
        let request = notify(&[], &[("image-data", hint.clone())], "", "");
        assert_eq!(request.notification.image.map(|i| i.width), Some(2));
        // The oldest spelling counts only when there is nothing newer.
        let request = notify(&[], &[("icon_data", hint.clone())], "", "some-icon");
        assert!(request.notification.image.is_none());
        let request = notify(&[], &[("icon_data", hint)], "", "");
        assert!(request.notification.image.is_some());
    }
}
