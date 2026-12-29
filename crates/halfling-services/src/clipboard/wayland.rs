//! `ext-data-control-v1`, or else `wlr-data-control-unstable-v1`, on a
//! connection of our own. The two have the same requests and events.
//!
//! One thread runs the connection, the pipes and the shell's commands, waiting
//! on all of them at once, so nothing anybody does or leaves undone blocks
//! anything else for longer than a file takes to write.

use std::os::fd::{AsFd, OwnedFd};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use wayland_client::backend::WaylandError;
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, delegate_noop};
use wayland_protocols::ext::data_control::v1::client::{
    ext_data_control_device_v1 as ext_device, ext_data_control_manager_v1 as ext_manager,
    ext_data_control_offer_v1 as ext_offer, ext_data_control_source_v1 as ext_source,
};
use wayland_protocols_wlr::data_control::v1::client::{
    zwlr_data_control_device_v1 as wlr_device, zwlr_data_control_manager_v1 as wlr_manager,
    zwlr_data_control_offer_v1 as wlr_offer, zwlr_data_control_source_v1 as wlr_source,
};

use super::State;
use super::engine::{Action, Command, Engine};
use super::offer::SECRET_HINT;

/// The most types of one offer looked at, and the longest name of one.
const TYPES: usize = 100;
const NAME: usize = 200;
/// How long after a connection was lost another is tried, doubled each time it
/// fails up to the longest.
const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LONGEST_PAUSE: Duration = Duration::from_secs(60);

/// The types an offer has, as they are announced.
#[derive(Default)]
struct Types(Mutex<Vec<String>>);

impl Types {
    fn add(&self, mime: String) {
        if let Ok(mut types) = self.0.lock()
            && mime.len() <= NAME
            // The mark of a password is never left out.
            && (types.len() < TYPES || mime.eq_ignore_ascii_case(SECRET_HINT))
        {
            types.push(mime);
        }
    }

    fn get(&self) -> Vec<String> {
        self.0.lock().map(|types| types.clone()).unwrap_or_default()
    }
}

enum Manager {
    Ext(ext_manager::ExtDataControlManagerV1),
    Wlr(wlr_manager::ZwlrDataControlManagerV1),
}

enum Device {
    Ext(ext_device::ExtDataControlDeviceV1),
    Wlr(wlr_device::ZwlrDataControlDeviceV1),
}

enum Source {
    Ext(ext_source::ExtDataControlSourceV1),
    Wlr(wlr_source::ZwlrDataControlSourceV1),
}

impl Source {
    fn destroy(self) {
        match self {
            Self::Ext(source) => source.destroy(),
            Self::Wlr(source) => source.destroy(),
        }
    }
}

struct Wayland {
    engine: Engine,
    /// Our offer that is the clipboard.
    source: Option<(u64, Source)>,
    /// The device has been taken back.
    finished: bool,
}

struct Link {
    connection: Connection,
    queue: EventQueue<Wayland>,
    manager: Manager,
    device: Device,
}

impl Link {
    fn new() -> Result<Self, String> {
        let connection = Connection::connect_to_env().map_err(|e| e.to_string())?;
        let (globals, queue) =
            registry_queue_init::<Wayland>(&connection).map_err(|e| e.to_string())?;
        let handle = queue.handle();
        let seat: wl_seat::WlSeat = globals
            .bind(&handle, 1..=1, ())
            .map_err(|e| format!("no seat: {e}"))?;
        let ext = globals.bind::<ext_manager::ExtDataControlManagerV1, _, _>(&handle, 1..=1, ());
        let (manager, device) = match ext {
            Ok(manager) => {
                let device = manager.get_data_device(&seat, &handle, ());
                (Manager::Ext(manager), Device::Ext(device))
            }
            Err(_) => {
                // Version 1 says nothing about the primary selection, which is
                // of no interest.
                let manager: wlr_manager::ZwlrDataControlManagerV1 = globals
                    .bind(&handle, 1..=1, ())
                    .map_err(|e| format!("the compositor offers no data control: {e}"))?;
                let device = manager.get_data_device(&seat, &handle, ());
                (Manager::Wlr(manager), Device::Wlr(device))
            }
        };
        Ok(Self {
            connection,
            queue,
            manager,
            device,
        })
    }

    fn apply(&self, state: &mut Wayland, action: Action) {
        let handle = self.queue.handle();
        match action {
            Action::Offer { serial, mimes } => {
                let source = match &self.manager {
                    Manager::Ext(manager) => {
                        let source = manager.create_data_source(&handle, serial);
                        mimes.into_iter().for_each(|mime| source.offer(mime));
                        match &self.device {
                            Device::Ext(device) => device.set_selection(Some(&source)),
                            // A device is of its manager's protocol.
                            Device::Wlr(_) => {}
                        }
                        Source::Ext(source)
                    }
                    Manager::Wlr(manager) => {
                        let source = manager.create_data_source(&handle, serial);
                        mimes.into_iter().for_each(|mime| source.offer(mime));
                        match &self.device {
                            Device::Wlr(device) => device.set_selection(Some(&source)),
                            Device::Ext(_) => {}
                        }
                        Source::Wlr(source)
                    }
                };
                // The old one only now, or the clipboard would be empty for a
                // moment.
                if let Some((_, old)) = state.source.replace((serial, source)) {
                    old.destroy();
                }
            }
            // Destroying it empties the clipboard only if it still is the
            // clipboard: a copy that crossed this on the way is left alone.
            Action::Withdraw => {
                if let Some((_, old)) = state.source.take() {
                    old.destroy();
                }
            }
            Action::Empty => {
                match &self.device {
                    Device::Ext(device) => device.set_selection(None),
                    Device::Wlr(device) => device.set_selection(None),
                }
                if let Some((_, old)) = state.source.take() {
                    old.destroy();
                }
            }
        }
    }
}

/// Sends what is queued. True if the compositor has no room for all of it yet.
fn flush(connection: &Connection) -> Result<bool, String> {
    match connection.flush() {
        Ok(()) => Ok(false),
        Err(WaylandError::Io(error)) if error.kind() == std::io::ErrorKind::WouldBlock => Ok(true),
        Err(error) => Err(error.to_string()),
    }
}

/// Waits for the compositor, a pipe, the shell or a deadline (`until`, or one of
/// the engine's), and reads what the compositor sent.
fn wait(
    link: Option<(&mut Link, bool)>,
    engine: &Engine,
    wake: &OwnedFd,
    until: Option<Instant>,
) -> Result<(), String> {
    let mut guard = None;
    let mut full = false;
    if let Some((link, unsent)) = link {
        full = unsent;
        guard = link.queue.prepare_read();
        if guard.is_none() {
            // Events are waiting to be dispatched.
            return Ok(());
        }
    }

    let deadline = engine.deadline().into_iter().chain(until).min();
    let timeout = deadline.and_then(|deadline| {
        Timespec::try_from(deadline.saturating_duration_since(Instant::now())).ok()
    });
    let compositor = guard.as_ref().map(|guard| guard.connection_fd());
    let mut fds = vec![PollFd::new(wake, PollFlags::IN)];
    if let Some(fd) = compositor {
        let flags = if full {
            PollFlags::IN | PollFlags::OUT
        } else {
            PollFlags::IN
        };
        fds.push(PollFd::from_borrowed_fd(fd, flags));
    }
    fds.extend(
        engine
            .waits()
            .map(|(fd, flags)| PollFd::from_borrowed_fd(fd, flags)),
    );
    match poll(&mut fds, timeout.as_ref()) {
        Ok(_) | Err(rustix::io::Errno::INTR) => {}
        Err(error) => return Err(format!("cannot wait: {error}")),
    }
    let readable = compositor.is_some()
        && fds[1]
            .revents()
            .intersects(PollFlags::IN | PollFlags::HUP | PollFlags::ERR);
    drop(fds);
    if let Some(guard) = guard
        && readable
    {
        match guard.read() {
            Ok(_) => {}
            Err(WaylandError::Io(error)) if error.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(())
}

/// Takes in what has happened, tells the compositor what follows, and waits.
fn turn(
    link: Option<&mut Link>,
    state: &mut Wayland,
    wake: &OwnedFd,
    until: Option<Instant>,
    publish: &impl Fn(State),
) -> Result<(), String> {
    let link = match link {
        Some(link) => {
            link.queue
                .dispatch_pending(state)
                .map_err(|e| e.to_string())?;
            state.engine.run(Instant::now());
            for action in state.engine.take_actions() {
                link.apply(state, action);
            }
            let unsent = flush(&link.connection)?;
            if state.finished {
                return Err("the compositor took the clipboard away".into());
            }
            Some((link, unsent))
        }
        None => {
            state.engine.run(Instant::now());
            state.engine.take_actions();
            None
        }
    };
    state.engine.save(Instant::now());
    if let Some(new) = state.engine.take_state() {
        publish(new);
    }
    wait(link, &state.engine, wake, until)
}

/// Runs until the shell drops its end of `commands`. `publish` is told each new
/// state.
pub fn run(engine: Engine, commands: &Receiver<Command>, wake: &OwnedFd, publish: impl Fn(State)) {
    let mut state = Wayland {
        engine,
        source: None,
        finished: false,
    };
    let mut link = None;
    // The first time as soon as possible; after that only to replace one lost.
    let mut connect_at = Some(Instant::now());
    let mut pause = FIRST_PAUSE;
    let mut connected = None;
    loop {
        let mut woken = [0; 64];
        while rustix::io::read(wake.as_fd(), &mut woken).is_ok_and(|n| n > 0) {}
        loop {
            match commands.try_recv() {
                Ok(command) => state.engine.command(command, Instant::now()),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }
        // Not before the history is read and it is known what is to be kept.
        let now = Instant::now();
        if connect_at.is_some_and(|at| now >= at) && state.engine.configured() {
            connect_at = None;
            match Link::new() {
                Ok(new) => {
                    link = Some(new);
                    connected = Some(now);
                    state.engine.set_available(true);
                }
                Err(error) => {
                    log::warn!("the clipboard is not watched: {error}");
                    // A compositor without data control will not get it.
                    if connected.is_some() {
                        connect_at = Some(now + pause);
                        pause = (pause * 2).min(LONGEST_PAUSE);
                    }
                }
            }
        }
        let until = connect_at.filter(|_| state.engine.configured());
        if let Err(error) = turn(link.as_mut(), &mut state, wake, until, &publish) {
            log::warn!("the clipboard is no longer watched: {error}");
            link = None;
            state.source = None;
            state.finished = false;
            state.engine.set_available(false);
            if connected.is_some_and(|since| since.elapsed() > LONGEST_PAUSE) {
                pause = FIRST_PAUSE;
            }
            connect_at = Some(Instant::now() + pause);
            pause = (pause * 2).min(LONGEST_PAUSE);
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Wayland {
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

delegate_noop!(Wayland: ignore wl_seat::WlSeat);
delegate_noop!(Wayland: ext_manager::ExtDataControlManagerV1);
delegate_noop!(Wayland: wlr_manager::ZwlrDataControlManagerV1);

macro_rules! data_control {
    ($device:ident, $device_type:ident, $offer:ident, $offer_type:ident,
     $source:ident, $source_type:ident) => {
        impl Dispatch<$device::$device_type, ()> for Wayland {
            fn event(
                state: &mut Self,
                _: &$device::$device_type,
                event: $device::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                match event {
                    $device::Event::Selection { id: None } => {
                        state.engine.selection(None, |_, _| {}, Instant::now());
                    }
                    $device::Event::Selection { id: Some(offer) } => {
                        let types = offer.data::<Types>().map(Types::get).unwrap_or_default();
                        state.engine.selection(
                            Some(&types),
                            |mime, to| offer.receive(mime.to_owned(), to.as_fd()),
                            Instant::now(),
                        );
                        // What was asked for still arrives.
                        offer.destroy();
                    }
                    // Not of interest, but the offer has to be let go.
                    $device::Event::PrimarySelection { id: Some(offer) } => offer.destroy(),
                    $device::Event::Finished => state.finished = true,
                    _ => {}
                }
            }

            wayland_client::event_created_child!(Wayland, $device::$device_type, [
                $device::EVT_DATA_OFFER_OPCODE => ($offer::$offer_type, Types::default()),
            ]);
        }

        impl Dispatch<$offer::$offer_type, Types> for Wayland {
            fn event(
                _: &mut Self,
                _: &$offer::$offer_type,
                event: $offer::Event,
                types: &Types,
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                if let $offer::Event::Offer { mime_type } = event {
                    types.add(mime_type);
                }
            }
        }

        impl Dispatch<$source::$source_type, u64> for Wayland {
            fn event(
                state: &mut Self,
                _: &$source::$source_type,
                event: $source::Event,
                &serial: &u64,
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                match event {
                    $source::Event::Send { mime_type, fd } => {
                        state.engine.send(serial, &mime_type, fd, Instant::now());
                    }
                    $source::Event::Cancelled => {
                        state.engine.canceled(serial);
                        if state.source.as_ref().is_some_and(|(now, _)| *now == serial)
                            && let Some((_, source)) = state.source.take()
                        {
                            source.destroy();
                        }
                    }
                    _ => {}
                }
            }
        }
    };
}

data_control!(
    ext_device,
    ExtDataControlDeviceV1,
    ext_offer,
    ExtDataControlOfferV1,
    ext_source,
    ExtDataControlSourceV1
);
data_control!(
    wlr_device,
    ZwlrDataControlDeviceV1,
    wlr_offer,
    ZwlrDataControlOfferV1,
    wlr_source,
    ZwlrDataControlSourceV1
);
