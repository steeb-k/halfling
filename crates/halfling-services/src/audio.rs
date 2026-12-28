//! Volume and mute of the default output and input, through `astal-wp`.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

use astal_wp::prelude::*;
pub use halfling_ipc::state::Audio as State;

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
}

struct Inner {
    store: Store<State>,
    wp: astal_wp::Wp,
    audio: astal_wp::Audio,
    requested: RefCell<Requested>,
}

#[derive(Clone)]
pub struct Audio(Rc<Inner>);

impl Audio {
    pub(crate) fn new() -> Self {
        // Connects in the background and retries until PipeWire is there.
        let wp = astal_wp::functions::default();
        let audio = wp.audio();
        let inner = Rc::new(Inner {
            store: Store::new(),
            wp,
            audio,
            requested: RefCell::default(),
        });

        let weak = Rc::downgrade(&inner);
        inner
            .store
            .set_reader(move || weak.upgrade().map(|inner| read(&inner)).unwrap_or_default());

        let changed = inner.store.notifier();
        {
            let changed = changed.clone();
            inner.wp.connect_connected_notify(move |_| changed());
        }
        {
            let changed = changed.clone();
            inner.wp.connect_ready(move |_| changed());
        }
        // Real endpoints, not the library's stand-ins for "the default": those
        // are recreated when PipeWire restarts, and these say which they are.
        let watch = {
            let changed = changed.clone();
            move |endpoint: &astal_wp::Endpoint| {
                let notified = changed.clone();
                endpoint.connect_notify_local(None, move |_, _| notified());
                changed();
            }
        };
        for endpoint in inner.audio.speakers() {
            watch(&endpoint);
        }
        for endpoint in inner.audio.microphones() {
            watch(&endpoint);
        }
        {
            let watch = watch.clone();
            inner
                .audio
                .connect_speaker_added(move |_, endpoint| watch(endpoint));
        }
        inner
            .audio
            .connect_microphone_added(move |_, endpoint| watch(endpoint));
        {
            let changed = changed.clone();
            inner.audio.connect_speaker_removed(move |_, _| changed());
        }
        inner
            .audio
            .connect_microphone_removed(move |_, _| changed());

        inner.store.refresh();
        Self(inner)
    }

    pub fn state(&self) -> State {
        self.0.store.get()
    }

    pub fn subscribe(&self, callback: impl Fn(&State) + 'static) -> Subscription {
        self.0.store.subscribe(callback)
    }

    /// 1.0 is 100%.
    pub fn set_volume(&self, volume: f64) -> Result<(), Error> {
        let output = self.output()?;
        let volume = volume.clamp(0.0, 1.5);
        output.set_volume(volume);
        self.0
            .requested
            .borrow_mut()
            .volume
            .set(volume, Instant::now());
        self.expect(|state| state.volume = volume);
        Ok(())
    }

    pub fn set_muted(&self, muted: bool) -> Result<(), Error> {
        self.output()?.set_mute(muted);
        self.0
            .requested
            .borrow_mut()
            .muted
            .set(muted, Instant::now());
        self.expect(|state| state.muted = muted);
        Ok(())
    }

    pub fn set_input_muted(&self, muted: bool) -> Result<(), Error> {
        self.input()?.set_mute(muted);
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

    fn output(&self) -> Result<astal_wp::Endpoint, Error> {
        connected(&self.0.wp)
            .then(|| default_of(self.0.audio.speakers()))
            .flatten()
            .ok_or(Error::Unavailable(NO_OUTPUT))
    }

    fn input(&self) -> Result<astal_wp::Endpoint, Error> {
        connected(&self.0.wp)
            .then(|| default_of(self.0.audio.microphones()))
            .flatten()
            .ok_or(Error::Unavailable(NO_INPUT))
    }
}

fn connected(wp: &astal_wp::Wp) -> bool {
    wp.property::<bool>("connected")
}

fn default_of(endpoints: Vec<astal_wp::Endpoint>) -> Option<astal_wp::Endpoint> {
    endpoints.into_iter().find(|endpoint| endpoint.is_default())
}

fn read(inner: &Inner) -> State {
    let now = Instant::now();
    let mut requested = inner.requested.borrow_mut();
    let mut state = State::default();
    if !connected(&inner.wp) {
        *requested = Requested::default();
        return state;
    }
    match default_of(inner.audio.speakers()) {
        Some(output) => {
            state.available = true;
            state.volume = requested.volume.resolve(output.volume(), now, close);
            state.muted = requested
                .muted
                .resolve(output.is_muted(), now, |a, b| a == b);
            state.output_name = output
                .description()
                .or_else(|| output.name())
                .map(Into::into);
        }
        None => {
            requested.volume.clear();
            requested.muted.clear();
        }
    }
    match default_of(inner.audio.microphones()) {
        Some(input) => {
            state.input_present = true;
            state.input_muted = requested
                .input_muted
                .resolve(input.is_muted(), now, |a, b| a == b);
        }
        None => requested.input_muted.clear(),
    }
    state
}
