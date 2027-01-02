//! Volume and mute of the default output and input, over the PulseAudio
//! protocol, which PipeWire serves through `pipewire-pulse`.

mod mix;
mod pulse;
mod streams;

use std::cell::RefCell;
use std::ffi::CString;
use std::rc::Rc;
use std::time::Instant;

pub use self::mix::{Mix, unload_leftovers};
use futures_util::StreamExt;
pub use halfling_ipc::state::Audio as State;

pub use self::pulse::Choice;
use self::pulse::{Connection, Device, Snapshot};
pub use self::streams::{Direction, Order, Row, Stream, StreamId};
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

/// Every output and microphone there is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Devices {
    pub outputs: Vec<Choice>,
    pub inputs: Vec<Choice>,
    /// The server's names for the defaults.
    pub output: Option<String>,
    pub input: Option<String>,
}

struct Inner {
    store: Store<State>,
    devices: Store<Devices>,
    streams: Store<Vec<Stream>>,
    /// The latest from the server, with what has been asked of it since.
    snapshot: RefCell<Snapshot>,
    connection: Connection,
    requested: RefCell<Requested>,
}

#[derive(Clone)]
pub struct Audio(Rc<Inner>);

impl Audio {
    /// For a program that only follows the volume, without the other services.
    pub fn watch() -> Self {
        Self::open(false)
    }

    /// With the lists of devices and streams, for a program that shows them.
    pub fn with_devices() -> Self {
        Self::open(true)
    }

    fn open(all: bool) -> Self {
        // Connects in the background and retries until the server is there.
        let (connection, mut snapshots) = Connection::open(all);
        let inner = Rc::new(Inner {
            store: Store::new(),
            devices: Store::new(),
            streams: Store::new(),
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
                inner.devices.publish(devices_of(&snapshot));
                inner.streams.publish(snapshot.streams.clone());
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

    /// Empty unless made by [`Self::with_devices`].
    pub fn devices(&self) -> Devices {
        self.0.devices.get()
    }

    pub fn subscribe_devices(&self, callback: impl Fn(&Devices) + 'static) -> Subscription {
        self.0.devices.subscribe(callback)
    }

    /// Makes the output called `name` the default. The sound server keeps it.
    pub fn choose_output(&self, name: &str) {
        if let Ok(name) = CString::new(name) {
            self.0.connection.set_default_output(name);
        }
    }

    pub fn choose_input(&self, name: &str) {
        if let Ok(name) = CString::new(name) {
            self.0.connection.set_default_input(name);
        }
    }

    /// What programs play and record. Empty unless made by
    /// [`Self::with_devices`].
    pub fn streams(&self) -> Vec<Stream> {
        self.0.streams.get()
    }

    pub fn subscribe_streams(&self, callback: impl Fn(&Vec<Stream>) + 'static) -> Subscription {
        self.0.streams.subscribe(callback)
    }

    /// As [`Self::set_volume`], for one program's stream. A muted one that is
    /// turned up is unmuted.
    pub fn set_stream_volume(&self, id: StreamId, volume: f64) {
        let volume = volume.clamp(0.0, 1.5);
        let changed = self.change_stream(id, |stream| {
            let mut level = Device::of_volumes(&stream.volumes);
            level.set_level(volume);
            stream.volumes = level.volumes;
            stream.volume = volume;
        });
        let Some(stream) = changed else { return };
        self.0.connection.set_stream_volume(id, &stream.volumes);
        if stream.muted && volume > 0.0 {
            self.set_stream_muted(id, false);
        }
    }

    pub fn set_stream_muted(&self, id: StreamId, muted: bool) {
        if self
            .change_stream(id, |stream| stream.muted = muted)
            .is_some()
        {
            self.0.connection.set_stream_muted(id, muted);
        }
    }

    /// Moves a stream to the output or microphone called `device`.
    pub fn move_stream(&self, id: StreamId, device: &str) {
        if let Ok(device) = CString::new(device) {
            self.0.connection.move_stream(id, device);
        }
    }

    /// Shows what was asked for at once.
    fn change_stream(&self, id: StreamId, change: impl FnOnce(&mut Stream)) -> Option<Stream> {
        let mut streams = self.0.streams.get();
        let stream = streams.iter_mut().find(|stream| stream.id == id)?;
        change(stream);
        let changed = stream.clone();
        self.0.streams.publish(streams);
        Some(changed)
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

/// The themed icon for an output at this volume.
pub fn icon(volume: f64, muted: bool) -> &'static str {
    match (volume * 100.0).round().max(0.0) as u32 {
        _ if muted => "audio-volume-muted-symbolic",
        0 => "audio-volume-muted-symbolic",
        1..=33 => "audio-volume-low-symbolic",
        34..=66 => "audio-volume-medium-symbolic",
        67..=100 => "audio-volume-high-symbolic",
        _ => "audio-volume-overamplified-symbolic",
    }
}

/// What a volume popup shows: the icon, how full the bar is (0 to 1) and words
/// for screen readers. `max` is `audio.max`: with room above 100% the bar
/// covers that too.
pub fn popup(state: &State, max: u32) -> (&'static str, f64, String) {
    let full = (f64::from(max) / 100.0).max(1.0);
    let (fraction, label) = if state.muted {
        (0.0, "Volume muted".into())
    } else {
        let percent = (state.volume * 100.0).round();
        (
            (state.volume / full).clamp(0.0, 1.0),
            format!("Volume {percent}%"),
        )
    };
    (icon(state.volume, state.muted), fraction, label)
}

/// Whether the volume is above 100%: louder than the device means to be.
pub fn is_loud(state: &State) -> bool {
    !state.muted && state.volume * 100.0 > 100.5
}

/// Whether going from `before` to `now` is a change of the volume to show: not
/// the first state, and not another output taking over.
pub fn volume_changed(before: &State, now: &State) -> bool {
    before.available
        && now.available
        && before.output_name == now.output_name
        && ((before.volume - now.volume).abs() > 0.001 || before.muted != now.muted)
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

fn devices_of(snapshot: &Snapshot) -> Devices {
    let name = |device: &Option<Device>| device.as_ref().map(|device| device.name.clone());
    Devices {
        outputs: snapshot.outputs.clone(),
        inputs: snapshot.inputs.clone(),
        output: name(&snapshot.output),
        input: name(&snapshot.input),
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
    fn only_a_change_of_the_volume_is_shown() {
        let before = State {
            available: true,
            volume: 0.5,
            output_name: Some("Speakers".into()),
            ..State::default()
        };
        let mut now = before.clone();
        assert!(!volume_changed(&before, &now));
        now.input_muted = true;
        assert!(!volume_changed(&before, &now));
        now.volume = 0.55;
        assert!(volume_changed(&before, &now));
        assert!(!volume_changed(&State::default(), &now));
        now.output_name = Some("Headphones".into());
        assert!(!volume_changed(&before, &now));
        now = before.clone();
        now.muted = true;
        assert!(volume_changed(&before, &now));
        assert_eq!(popup(&now, 150).1, 0.0);
        assert_eq!(popup(&before, 150).1, 0.5 / 1.5);
        assert_eq!(popup(&before, 100).2, "Volume 50%");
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
                input: Some(device(&[65536], true)),
                ..Snapshot::default()
            },
            &mut requested,
            now,
        );
        assert!(!state.available && state.input_present && state.input_muted);

        let state = state_of(
            &Snapshot {
                output: Some(device(&[16384, 32768], false)),
                ..Snapshot::default()
            },
            &mut requested,
            now,
        );
        assert_eq!(state.volume, 0.5);
        assert_eq!(state.output_name.as_deref(), Some("Speakers"));
        assert!(state.available && !state.muted && !state.input_present);
        let sources = sources_of(&Snapshot {
            output: Some(device(&[1], false)),
            ..Snapshot::default()
        });
        assert_eq!(sources.output.as_deref(), Some("alsa_output.x.monitor"));
        assert_eq!(sources.mic, None);
    }
}
