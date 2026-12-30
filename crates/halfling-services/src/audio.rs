//! Volume and mute of the default output and input, over the PulseAudio
//! protocol, which PipeWire serves through `pipewire-pulse`.

mod mix;
mod pulse;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

pub use self::mix::{Mix, unload_leftovers};
use futures_util::StreamExt;
pub use halfling_ipc::state::Audio as State;

use self::pulse::{Connection, Device, Snapshot};
use crate::pending::{PATIENCE, Pending, close};
use crate::store::Store;
use crate::{Error, Subscription};

const NO_OUTPUT: &str = "no audio output (is PipeWire running?)";
const NO_INPUT: &str = "no microphone";

#[derive(Default)]
struct Requested {
    volume: Pending<f64>,
    muted: Pending<bool>,
    input_muted: Pending<bool>,
    input_volume: Pending<f64>,
}

struct Inner {
    store: Store<State>,
    /// The latest from the server, with what has been asked of it since.
    snapshot: RefCell<Snapshot>,
    connection: Connection,
    requested: RefCell<Requested>,
}

#[derive(Clone)]
pub struct Audio(Rc<Inner>);

impl Default for Audio {
    fn default() -> Self {
        Self::new()
    }
}

impl Audio {
    /// Only the sound server is watched, for a program that shows nothing else.
    pub fn new() -> Self {
        // Connects in the background and retries until the server is there.
        let (connection, mut snapshots) = Connection::open();
        let inner = Rc::new(Inner {
            store: Store::new(),
            snapshot: RefCell::default(),
            connection,
            requested: RefCell::default(),
        });

        let weak = Rc::downgrade(&inner);
        inner
            .store
            .set_reader(move || weak.upgrade().map(|inner| read(&inner)).unwrap_or_default());

        let weak = Rc::downgrade(&inner);
        glib::MainContext::ref_thread_default().spawn_local(async move {
            while let Some(snapshot) = snapshots.next().await {
                let Some(inner) = weak.upgrade() else { break };
                inner.snapshot.replace(snapshot);
                inner.store.invalidate();
            }
        });
        Self(inner)
    }

    pub fn state(&self) -> State {
        self.0.store.get()
    }

    pub fn subscribe(&self, callback: impl Fn(&State) + 'static) -> Subscription {
        self.0.store.subscribe(callback)
    }

    /// What a recorder is to listen to.
    pub fn record_sources(&self) -> Sources {
        sources_of(&self.0.snapshot.borrow())
    }

    /// 1.0 is 100%.
    pub fn set_volume(&self, volume: f64) -> Result<(), Error> {
        let volume = volume.clamp(0.0, 1.5);
        {
            let mut snapshot = self.0.snapshot.borrow_mut();
            let output = snapshot
                .output
                .as_mut()
                .ok_or(Error::Unavailable(NO_OUTPUT))?;
            output.set_level(volume);
            self.0.connection.set_output_volume(output);
        }
        self.0
            .requested
            .borrow_mut()
            .volume
            .set(volume, Instant::now());
        self.expect(|state| state.volume = volume);
        Ok(())
    }

    pub fn set_muted(&self, muted: bool) -> Result<(), Error> {
        {
            let snapshot = self.0.snapshot.borrow();
            let output = snapshot
                .output
                .as_ref()
                .ok_or(Error::Unavailable(NO_OUTPUT))?;
            self.0.connection.set_output_muted(output, muted);
        }
        self.0
            .requested
            .borrow_mut()
            .muted
            .set(muted, Instant::now());
        self.expect(|state| state.muted = muted);
        Ok(())
    }

    /// As [`Self::set_volume`], for the default microphone.
    pub fn set_input_volume(&self, volume: f64) -> Result<(), Error> {
        let volume = volume.clamp(0.0, 1.5);
        {
            let mut snapshot = self.0.snapshot.borrow_mut();
            let input = snapshot
                .input
                .as_mut()
                .ok_or(Error::Unavailable(NO_INPUT))?;
            input.set_level(volume);
            self.0.connection.set_input_volume(input);
        }
        self.0
            .requested
            .borrow_mut()
            .input_volume
            .set(volume, Instant::now());
        self.expect(|state| state.input_volume = volume);
        Ok(())
    }

    pub fn set_input_muted(&self, muted: bool) -> Result<(), Error> {
        {
            let snapshot = self.0.snapshot.borrow();
            let input = snapshot
                .input
                .as_ref()
                .ok_or(Error::Unavailable(NO_INPUT))?;
            self.0.connection.set_input_muted(input, muted);
        }
        self.0
            .requested
            .borrow_mut()
            .input_muted
            .set(muted, Instant::now());
        self.expect(|state| state.input_muted = muted);
        Ok(())
    }

    /// Shows what was asked for at once, and checks later that it happened.
    fn expect(&self, change: impl FnOnce(&mut State)) {
        let mut state = self.state();
        change(&mut state);
        self.0.store.publish(state);
        self.0.store.refresh_after(PATIENCE);
    }
}

/// The server's names for the two things that can be recorded.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sources {
    /// What the default output plays.
    pub output: Option<String>,
    /// The default microphone.
    pub mic: Option<String>,
}

fn sources_of(snapshot: &Snapshot) -> Sources {
    Sources {
        output: snapshot.output.as_ref().map(|output| {
            output
                .monitor
                .clone()
                .unwrap_or_else(|| format!("{}.monitor", output.name))
        }),
        mic: snapshot.input.as_ref().map(|input| input.name.clone()),
    }
}

fn read(inner: &Inner) -> State {
    state_of(
        &inner.snapshot.borrow(),
        &mut inner.requested.borrow_mut(),
        Instant::now(),
    )
}

fn state_of(snapshot: &Snapshot, requested: &mut Requested, now: Instant) -> State {
    let mut state = State::default();
    match &snapshot.output {
        Some(Device {
            description, muted, ..
        }) => {
            state.available = true;
            let level = snapshot.output.as_ref().map_or(0.0, Device::level);
            state.volume = requested.volume.resolve(level, now, close);
            state.muted = requested.muted.resolve(*muted, now, |a, b| a == b);
            state.output_name = Some(description.clone());
        }
        None => {
            requested.volume.clear();
            requested.muted.clear();
        }
    }
    match &snapshot.input {
        Some(input) => {
            state.input_present = true;
            state.input_name = Some(input.description.clone());
            state.input_volume = requested.input_volume.resolve(input.level(), now, close);
            state.input_muted = requested
                .input_muted
                .resolve(input.muted, now, |a, b| a == b);
        }
        None => {
            requested.input_muted.clear();
            requested.input_volume.clear();
        }
    }
    state
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(volumes: &[u32], muted: bool) -> Device {
        Device {
            index: 1,
            name: "alsa_output.x".into(),
            monitor: None,
            description: "Speakers".into(),
            volumes: volumes.to_vec(),
            muted,
        }
    }

    #[test]
    fn the_state_follows_the_default_devices() {
        let mut requested = Requested::default();
        let now = Instant::now();
        assert_eq!(
            state_of(&Snapshot::default(), &mut requested, now),
            State::default()
        );
        // A microphone without an output.
        let state = state_of(
            &Snapshot {
                output: None,
                input: Some(device(&[65536], true)),
            },
            &mut requested,
            now,
        );
        assert!(!state.available && state.input_present && state.input_muted);

        let state = state_of(
            &Snapshot {
                output: Some(device(&[16384, 32768], false)),
                input: None,
            },
            &mut requested,
            now,
        );
        assert_eq!(state.volume, 0.5);
        assert_eq!(state.output_name.as_deref(), Some("Speakers"));
        assert!(state.available && !state.muted && !state.input_present);
        let sources = sources_of(&Snapshot {
            output: Some(device(&[1], false)),
            input: None,
        });
        assert_eq!(sources.output.as_deref(), Some("alsa_output.x.monitor"));
        assert_eq!(sources.mic, None);
    }
}
