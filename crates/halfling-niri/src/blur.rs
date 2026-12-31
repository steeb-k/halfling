//! Whether the compositor blurs behind surfaces that ask it to
//! (`ext-background-effect-v1`, niri 26.04 and later among others). GTK does the
//! asking, from a style; this only finds out whether anyone listens, on a
//! connection of its own.

use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_registry::WlRegistry;
use wayland_client::{Connection, Dispatch, QueueHandle, WEnum};
use wayland_protocols::ext::background_effect::v1::client::ext_background_effect_manager_v1::{
    Capability, Event, ExtBackgroundEffectManagerV1,
};

#[derive(Default)]
struct Probe {
    blur: bool,
}

/// Whether what a compositor says it can do includes blur.
fn includes_blur(flags: WEnum<Capability>) -> bool {
    match flags {
        WEnum::Value(flags) => flags.contains(Capability::Blur),
        WEnum::Unknown(bits) => bits & Capability::Blur.bits() != 0,
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for Probe {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: <WlRegistry as wayland_client::Proxy>::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtBackgroundEffectManagerV1, ()> for Probe {
    fn event(
        probe: &mut Self,
        _: &ExtBackgroundEffectManagerV1,
        event: Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let Event::Capabilities { flags } = event {
            probe.blur = includes_blur(flags);
        }
    }
}

/// False without a compositor, or with one that has no blur.
pub fn offered() -> bool {
    let ask = || -> Option<bool> {
        let connection = Connection::connect_to_env().ok()?;
        let (globals, mut queue) = registry_queue_init::<Probe>(&connection).ok()?;
        let manager: ExtBackgroundEffectManagerV1 =
            globals.bind(&queue.handle(), 1..=1, ()).ok()?;
        let mut probe = Probe::default();
        queue.roundtrip(&mut probe).ok()?;
        manager.destroy();
        Some(probe.blur)
    };
    ask().unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blur_is_offered_only_when_said() {
        assert!(includes_blur(WEnum::Value(Capability::Blur)));
        assert!(!includes_blur(WEnum::Value(Capability::empty())));
        assert!(includes_blur(WEnum::Unknown(3)));
        assert!(!includes_blur(WEnum::Unknown(2)));
    }
}
