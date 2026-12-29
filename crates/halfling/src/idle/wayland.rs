//! `ext-idle-notify-v1` over a Wayland connection of our own, read on its own
//! thread.

use std::thread;

use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, QueueHandle, delegate_noop};
use wayland_protocols::ext::idle_notify::v1::client::{
    ext_idle_notification_v1::{self, ExtIdleNotificationV1},
    ext_idle_notifier_v1::ExtIdleNotifierV1,
};

use super::Kind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Notice {
    /// Which call of [`Watch::set`] asked for it.
    pub generation: u64,
    pub kind: Kind,
    /// False when the input has come back.
    pub idle: bool,
}

struct State {
    report: Box<dyn Fn(Notice) + Send>,
}

impl Dispatch<ExtIdleNotificationV1, (u64, Kind)> for State {
    fn event(
        state: &mut Self,
        _: &ExtIdleNotificationV1,
        event: ext_idle_notification_v1::Event,
        &(generation, kind): &(u64, Kind),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let idle = match event {
            ext_idle_notification_v1::Event::Idled => true,
            ext_idle_notification_v1::Event::Resumed => false,
            _ => return,
        };
        (state.report)(Notice {
            generation,
            kind,
            idle,
        });
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(State: ignore wl_seat::WlSeat);
delegate_noop!(State: ExtIdleNotifierV1);

pub struct Watch {
    connection: Connection,
    queue: QueueHandle<State>,
    notifier: ExtIdleNotifierV1,
    seat: wl_seat::WlSeat,
    waiting: Vec<ExtIdleNotificationV1>,
    generation: u64,
}

impl Watch {
    /// `report` is called on the reading thread.
    pub fn start(report: impl Fn(Notice) + Send + 'static) -> Result<Self, String> {
        let connection = Connection::connect_to_env().map_err(|e| e.to_string())?;
        let (globals, mut events) =
            registry_queue_init::<State>(&connection).map_err(|e| e.to_string())?;
        let queue = events.handle();
        let seat: wl_seat::WlSeat = globals
            .bind(&queue, 1..=1, ())
            .map_err(|e| format!("no seat: {e}"))?;
        let notifier: ExtIdleNotifierV1 = globals
            .bind(&queue, 1..=1, ())
            .map_err(|e| format!("the compositor does not report idleness: {e}"))?;
        let mut state = State {
            report: Box::new(report),
        };
        thread::Builder::new()
            .name("idle".into())
            .spawn(move || {
                loop {
                    if let Err(error) = events.blocking_dispatch(&mut state) {
                        log::warn!("idle notifications have stopped: {error}");
                        break;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            connection,
            queue,
            notifier,
            seat,
            waiting: Vec::new(),
            generation: 0,
        })
    }

    /// Replaces the waits; all of them count from now. Returns the generation
    /// their notices will carry.
    pub fn set(&mut self, plan: &[(Kind, u32)]) -> u64 {
        self.generation += 1;
        for notification in self.waiting.drain(..) {
            notification.destroy();
        }
        for &(kind, seconds) in plan {
            self.waiting.push(self.notifier.get_idle_notification(
                seconds.saturating_mul(1000),
                &self.seat,
                &self.queue,
                (self.generation, kind),
            ));
        }
        if let Err(error) = self.connection.flush() {
            log::warn!("cannot ask for idle notifications: {error}");
        }
        self.generation
    }
}
