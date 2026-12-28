//! power-profiles-daemon, over D-Bus.
//!
//! Not through `astal-powerprofiles`: its binding frees the list of profiles
//! as if each entry had been allocated on its own, which they are not.

use std::cell::RefCell;
use std::rc::Rc;

use gio::prelude::*;
use glib::Variant;
use glib::variant::ToVariant;
pub use halfling_ipc::state::PowerProfile as State;

use crate::store::Store;
use crate::{Error, Subscription};

const NAME: &str = "org.freedesktop.UPower.PowerProfiles";
const PATH: &str = "/org/freedesktop/UPower/PowerProfiles";
const UNAVAILABLE: &str = "power-profiles-daemon is not available";

struct Inner {
    store: Store<State>,
    proxy: RefCell<Option<gio::DBusProxy>>,
}

#[derive(Clone)]
pub struct PowerProfiles(Rc<Inner>);

impl PowerProfiles {
    pub(crate) fn new() -> Self {
        let inner = Rc::new(Inner {
            store: Store::new(),
            proxy: RefCell::default(),
        });
        let weak = Rc::downgrade(&inner);
        inner
            .store
            .set_reader(move || weak.upgrade().map(|inner| read(&inner)).unwrap_or_default());
        let weak = Rc::downgrade(&inner);
        gio::DBusProxy::for_bus(
            gio::BusType::System,
            gio::DBusProxyFlags::NONE,
            None,
            NAME,
            PATH,
            NAME,
            gio::Cancellable::NONE,
            move |proxy| {
                let Some(inner) = weak.upgrade() else { return };
                let proxy = match proxy {
                    Ok(proxy) => proxy,
                    Err(error) => {
                        log::warn!("cannot reach power-profiles-daemon: {error}");
                        return;
                    }
                };
                let changed = inner.store.notifier();
                proxy.connect_local("g-properties-changed", false, move |_| {
                    changed();
                    None
                });
                // Sent once the new owner's properties have been loaded.
                let changed = inner.store.notifier();
                proxy.connect_notify_local(Some("g-name-owner"), move |_, _| changed());
                inner.proxy.replace(Some(proxy));
                inner.store.refresh();
            },
        );
        Self(inner)
    }

    pub fn state(&self) -> State {
        self.0.store.get()
    }

    pub fn subscribe(&self, callback: impl Fn(&State) + 'static) -> Subscription {
        self.0.store.subscribe(callback)
    }

    pub fn set(&self, profile: &str) -> Result<(), Error> {
        let mut state = self.state();
        let proxy = self.0.proxy.borrow().clone();
        let (true, Some(proxy)) = (state.available, proxy) else {
            return Err(Error::Unavailable(UNAVAILABLE));
        };
        if !state.profiles.iter().any(|known| known == profile) {
            return Err(Error::Invalid(format!(
                "no power profile {profile:?}; there are {}",
                state.profiles.join(", ")
            )));
        }
        let store = self.0.store.clone();
        proxy.connection().call(
            Some(NAME),
            PATH,
            "org.freedesktop.DBus.Properties",
            "Set",
            Some(&set_parameters(profile)),
            None,
            gio::DBusCallFlags::NONE,
            -1,
            gio::Cancellable::NONE,
            move |result| {
                if let Err(error) = result {
                    log::warn!("cannot set the power profile: {error}");
                    store.refresh();
                }
            },
        );
        state.active = Some(profile.to_owned());
        self.0.store.publish(state);
        Ok(())
    }

    /// Activates the profile after the active one, and returns it.
    pub fn cycle(&self) -> Result<String, Error> {
        let state = self.state();
        let next = next(&state).ok_or(Error::Unavailable(UNAVAILABLE))?;
        self.set(&next)?;
        Ok(next)
    }
}

/// The arguments of `org.freedesktop.DBus.Properties.Set`.
fn set_parameters(profile: &str) -> Variant {
    (NAME, "ActiveProfile", profile.to_variant()).to_variant()
}

fn next(state: &State) -> Option<String> {
    let at = state
        .profiles
        .iter()
        .position(|profile| Some(profile) == state.active.as_ref())
        .map_or(0, |at| at + 1);
    state
        .profiles
        .get(at % state.profiles.len().max(1))
        .cloned()
}

/// The names in the `Profiles` property, an `aa{sv}`.
fn names(profiles: &Variant) -> Vec<String> {
    profiles
        .iter()
        .filter_map(|profile| {
            glib::VariantDict::new(Some(&profile))
                .lookup_value("Profile", None)
                .and_then(|name| name.str().map(str::to_owned))
        })
        .collect()
}

fn read(inner: &Inner) -> State {
    let proxy = inner.proxy.borrow();
    let Some(proxy) = proxy.as_ref().filter(|proxy| proxy.name_owner().is_some()) else {
        return State::default();
    };
    let Some(active) = proxy
        .cached_property("ActiveProfile")
        .and_then(|value| value.str().map(str::to_owned))
    else {
        return State::default();
    };
    State {
        available: true,
        active: Some(active),
        profiles: proxy
            .cached_property("Profiles")
            .map(|value| names(&value))
            .unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use glib::VariantDict;

    use super::*;

    fn state(active: &str) -> State {
        State {
            available: true,
            active: Some(active.into()),
            profiles: ["power-saver", "balanced", "performance"]
                .map(String::from)
                .into(),
        }
    }

    #[test]
    fn cycling_goes_round() {
        assert_eq!(next(&state("power-saver")).as_deref(), Some("balanced"));
        assert_eq!(next(&state("performance")).as_deref(), Some("power-saver"));
        assert_eq!(next(&State::default()), None);
    }

    #[test]
    fn the_profile_is_sent_as_a_variant() {
        assert_eq!(set_parameters("balanced").type_().as_str(), "(ssv)");
    }

    #[test]
    fn profile_names_are_read_from_the_property() {
        let profiles: Vec<VariantDict> = ["power-saver", "balanced"]
            .iter()
            .map(|name| {
                let dict = VariantDict::new(None);
                dict.insert("Profile", *name);
                dict.insert("Driver", "placeholder");
                dict
            })
            .collect();
        let dicts: Vec<Variant> = profiles.iter().map(VariantDict::end).collect();
        let property = Variant::array_from_iter_with_type(glib::VariantTy::VARDICT, dicts);
        assert_eq!(names(&property), ["power-saver", "balanced"]);
    }
}
