//! The connection to the sound server, on its own threads: one reads, and
//! tells the main loop what the default devices are whenever they change; one
//! writes, so that nothing on the main loop ever waits for the server.

use std::collections::BTreeMap;
use std::ffi::CString;
use std::io::{self, Cursor, Read};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use futures_channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use pulseaudio::protocol::{self, Command};

use super::mix;
use super::streams::{self, Raw, Stream, StreamId};

/// Between attempts to connect.
const RETRY: Duration = Duration::from_secs(1);
/// For the server's answers while connecting.
pub(super) const HANDSHAKE: Duration = Duration::from_secs(5);
/// No message about one device comes near this.
const LARGEST: u32 = 16 << 20;
/// Requests made from the main loop are numbered from here, to tell them from
/// the reader's own.
const ASKED: u32 = 1 << 31;
/// `pa_volume_t` for 100%. Its scale is the cubic one `wpctl` uses.
pub(super) const NORM: u32 = 0x10000;

/// A sink or a source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Device {
    pub index: u32,
    /// The server's name for it.
    pub name: String,
    /// For a sink, the source that hears what it plays.
    pub monitor: Option<String>,
    pub description: String,
    /// Per channel.
    pub volumes: Vec<u32>,
    pub muted: bool,
}

impl Device {
    /// Only for the sums on its volumes.
    pub fn of_volumes(volumes: &[u32]) -> Self {
        Self {
            index: 0,
            name: String::new(),
            monitor: None,
            description: String::new(),
            volumes: volumes.to_vec(),
            muted: false,
        }
    }

    /// The loudest channel; 1.0 is 100%.
    pub fn level(&self) -> f64 {
        f64::from(self.volumes.iter().copied().max().unwrap_or(0)) / f64::from(NORM)
    }

    /// Sets the loudest channel to `level` and keeps the balance.
    pub fn set_level(&mut self, level: f64) {
        let target = (level.max(0.0) * f64::from(NORM)).round() as u32;
        let loudest = self.volumes.iter().copied().max().unwrap_or(0);
        for volume in &mut self.volumes {
            *volume = if loudest == 0 {
                target
            } else {
                let scaled = u64::from(*volume) * u64::from(target) / u64::from(loudest);
                u32::try_from(scaled).unwrap_or(u32::MAX)
            };
        }
    }
}

/// A device that can be made the default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    /// The server's number for it, by which streams say where they are.
    pub index: u32,
    /// The server's name for it.
    pub name: String,
    pub description: String,
}

/// The default devices. Both `None` while there is no server.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Snapshot {
    pub output: Option<Device>,
    pub input: Option<Device>,
    /// Every device, if they were asked for.
    pub outputs: Vec<Choice>,
    pub inputs: Vec<Choice>,
    /// What programs play and record, if devices were asked for.
    pub streams: Vec<Stream>,
}

type Request = (u32, Command);

/// The way to whichever connection there is now.
#[derive(Clone, Default)]
pub(super) struct Connection {
    writer: Arc<Mutex<Option<mpsc::Sender<Request>>>>,
    asked: Arc<AtomicU32>,
    /// All devices and streams are looked at, not the default devices alone.
    all: bool,
}

impl Connection {
    pub fn open(all: bool) -> (Self, UnboundedReceiver<Snapshot>) {
        let connection = Self {
            all,
            ..Self::default()
        };
        let (sender, receiver) = unbounded();
        let own = connection.clone();
        let spawned = thread::Builder::new()
            .name("audio".into())
            .spawn(move || own.run(&sender));
        if let Err(error) = spawned {
            log::error!("cannot start the audio thread: {error}");
        }
        (connection, receiver)
    }

    /// Connects, and connects again, until nobody listens.
    fn run(&self, snapshots: &UnboundedSender<Snapshot>) {
        // Only the first of a run of failures is worth telling.
        let mut told = false;
        while !snapshots.is_closed() {
            let Err(error) = self.converse(snapshots) else {
                return;
            };
            // There is a writer only if this attempt got through.
            if self.writer().take().is_some() {
                log::info!("lost the sound server: {error}");
                told = false;
                if snapshots.unbounded_send(Snapshot::default()).is_err() {
                    return;
                }
            } else if !told {
                log::info!("no sound server yet: {error}");
                told = true;
            } else {
                log::debug!("no sound server: {error}");
            }
            thread::sleep(RETRY);
        }
    }

    fn writer(&self) -> std::sync::MutexGuard<'_, Option<mpsc::Sender<Request>>> {
        self.writer.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// One connection, from the handshake to its end.
    fn converse(&self, snapshots: &UnboundedSender<Snapshot>) -> io::Result<()> {
        let path = pulseaudio::socket_path_from_env()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no socket"))?;
        let mut stream = UnixStream::connect(path)?;
        stream.set_read_timeout(Some(HANDSHAKE))?;
        stream.set_write_timeout(Some(HANDSHAKE))?;
        let version = handshake(&mut stream)?;
        stream.set_read_timeout(None)?;

        let (sender, requests) = mpsc::channel::<Request>();
        let mut outgoing = stream.try_clone()?;
        thread::Builder::new()
            .name("audio-writer".into())
            .spawn(move || {
                // Ends when the reader lets go of the sender.
                for (seq, command) in requests {
                    if let Err(error) =
                        protocol::write_command_message(&mut outgoing, seq, &command, version)
                    {
                        log::debug!("cannot write to the sound server: {error}");
                        // Wakes the reader, which connects again.
                        let _ = outgoing.shutdown(std::net::Shutdown::Both);
                        return;
                    }
                }
            })?;

        let (mut session, first) = Session::new(version, self.all);
        let send = |requests: Vec<Request>| {
            for request in requests {
                // A writer that has gone also closes the connection.
                let _ = sender.send(request);
            }
        };
        send(first);
        self.writer().replace(sender.clone());
        loop {
            let Some(message) = read_message(&mut stream)? else {
                continue;
            };
            let step = session.handle(&message)?;
            send(step.send);
            if let Some(snapshot) = step.snapshot
                && snapshots.unbounded_send(snapshot).is_err()
            {
                return Ok(());
            }
        }
    }

    /// Without a connection there is nothing to ask, and the state is about to
    /// say so.
    fn ask(&self, command: Command) {
        let seq = ASKED | (self.asked.fetch_add(1, Ordering::Relaxed) & (ASKED - 1));
        if let Some(writer) = self.writer().as_ref() {
            let _ = writer.send((seq, command));
        }
    }

    pub fn set_output_volume(&self, output: &Device) {
        let mut volume = protocol::ChannelVolume::empty();
        for &channel in &output.volumes {
            volume.push(protocol::Volume::from_u32_clamped(channel));
        }
        self.ask(Command::SetSinkVolume(protocol::SetDeviceVolumeParams {
            device_index: Some(output.index),
            device_name: None,
            volume,
        }));
    }

    pub fn set_input_volume(&self, input: &Device) {
        let mut volume = protocol::ChannelVolume::empty();
        for &channel in &input.volumes {
            volume.push(protocol::Volume::from_u32_clamped(channel));
        }
        self.ask(Command::SetSourceVolume(protocol::SetDeviceVolumeParams {
            device_index: Some(input.index),
            device_name: None,
            volume,
        }));
    }

    pub fn set_default_output(&self, name: CString) {
        self.ask(Command::SetDefaultSink(name));
    }

    pub fn set_default_input(&self, name: CString) {
        self.ask(Command::SetDefaultSource(name));
    }

    pub fn set_stream_volume(&self, id: StreamId, volumes: &[u32]) {
        let mut volume = protocol::ChannelVolume::empty();
        for &channel in volumes {
            volume.push(protocol::Volume::from_u32_clamped(channel));
        }
        let parameters = protocol::SetStreamVolumeParams {
            index: id.index,
            volume,
        };
        self.ask(match id.direction {
            streams::Direction::Playback => Command::SetSinkInputVolume(parameters),
            streams::Direction::Recording => Command::SetSourceOutputVolume(parameters),
        });
    }

    pub fn set_stream_muted(&self, id: StreamId, mute: bool) {
        let parameters = protocol::SetStreamMuteParams {
            index: id.index,
            mute,
        };
        self.ask(match id.direction {
            streams::Direction::Playback => Command::SetSinkInputMute(parameters),
            streams::Direction::Recording => Command::SetSourceOutputMute(parameters),
        });
    }

    /// Onto the sink or source that the server calls `device`.
    pub fn move_stream(&self, id: StreamId, device: CString) {
        let parameters = protocol::MoveStreamParams {
            index: Some(id.index),
            device_index: None,
            device_name: Some(device),
        };
        self.ask(match id.direction {
            streams::Direction::Playback => Command::MoveSinkInput(parameters),
            streams::Direction::Recording => Command::MoveSourceOutput(parameters),
        });
    }

    pub fn set_output_muted(&self, output: &Device, mute: bool) {
        self.ask(Command::SetSinkMute(mute_parameters(output, mute)));
    }

    pub fn set_input_muted(&self, input: &Device, mute: bool) {
        self.ask(Command::SetSourceMute(mute_parameters(input, mute)));
    }
}

fn mute_parameters(device: &Device, mute: bool) -> protocol::SetDeviceMuteParams {
    protocol::SetDeviceMuteParams {
        device_index: Some(device.index),
        device_name: None,
        mute,
    }
}

pub(super) fn invalid(error: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error.to_string())
}

/// The next command message; `None` for anything else, which is audio data
/// that was never asked for.
pub(super) fn read_message(stream: &mut impl Read) -> io::Result<Option<Vec<u8>>> {
    let mut header = [0; protocol::DESCRIPTOR_SIZE];
    stream.read_exact(&mut header)?;
    let descriptor = protocol::read_descriptor(&mut Cursor::new(header)).map_err(invalid)?;
    if descriptor.length > LARGEST {
        return Err(invalid("a message far too long"));
    }
    let mut message = vec![0; descriptor.length as usize];
    stream.read_exact(&mut message)?;
    Ok((descriptor.channel == u32::MAX).then_some(message))
}

/// How long a cookie is. A server refuses a connection that brings any other
/// length, before it looks at who is asking.
const COOKIE: usize = 256;

/// What to bring as the cookie. A new account has no file until some program of
/// PulseAudio's own has run: zeros do, as the server knows its own user.
fn cookie_of(file: Option<Vec<u8>>) -> Vec<u8> {
    file.filter(|cookie| cookie.len() == COOKIE)
        .unwrap_or_else(|| vec![0; COOKIE])
}

/// Says who we are, and returns the protocol version both sides speak.
pub(super) fn handshake(stream: &mut UnixStream) -> io::Result<u16> {
    let cookie = pulseaudio::cookie_path_from_env().and_then(|path| std::fs::read(path).ok());
    let auth = Command::Auth(protocol::AuthParams {
        version: protocol::MAX_VERSION,
        supports_shm: false,
        supports_memfd: false,
        cookie: cookie_of(cookie),
    });
    protocol::write_command_message(stream, 0, &auth, protocol::MAX_VERSION).map_err(invalid)?;
    let reply: protocol::AuthReply = answer(stream, protocol::MAX_VERSION)?;
    let version = protocol::MAX_VERSION.min(reply.version);
    if version < protocol::MIN_VERSION {
        return Err(invalid("the server's protocol is too old"));
    }

    let mut properties = protocol::Props::new();
    properties.set(protocol::Prop::ApplicationName, c"halfling");
    if let Ok(process) = CString::new(std::process::id().to_string()) {
        properties.set(protocol::Prop::ApplicationProcessId, process);
    }
    let name = Command::SetClientName(properties);
    protocol::write_command_message(stream, 1, &name, version).map_err(invalid)?;
    let _: protocol::SetClientNameReply = answer(stream, version)?;
    Ok(version)
}

pub(super) fn answer<T: protocol::CommandReply>(
    stream: &mut UnixStream,
    version: u16,
) -> io::Result<T> {
    let message = loop {
        if let Some(message) = read_message(stream)? {
            break message;
        }
    };
    let mut cursor = Cursor::new(message.as_slice());
    match Command::read_tag_prefixed(&mut cursor, version).map_err(invalid)? {
        (_, Command::Reply) => body(&mut cursor, version),
        (_, other) => Err(invalid(format!("refused: {other:?}"))),
    }
}

/// What follows the head of a reply.
pub(super) fn body<T: protocol::CommandReply>(
    cursor: &mut Cursor<&[u8]>,
    version: u16,
) -> io::Result<T> {
    protocol::TagStructReader::new(cursor, version)
        .read()
        .map_err(invalid)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Query {
    Subscription,
    Server,
    Sink,
    Source,
    Sinks,
    Sources,
    Playing,
    Recording,
}

#[derive(Default)]
struct Step {
    send: Vec<Request>,
    snapshot: Option<Snapshot>,
}

/// What to say in answer to what the server says. A round of questions finds
/// the default devices; a change during a round starts another after it.
struct Session {
    version: u16,
    seq: u32,
    asked: BTreeMap<u32, Query>,
    found: Snapshot,
    /// The streams of this round, before they are sifted.
    streams: Vec<Raw>,
    /// The number of halfling's recording mix.
    mix_sink: Option<u32>,
    stale: bool,
    all: bool,
}

impl Session {
    fn new(version: u16, all: bool) -> (Self, Vec<Request>) {
        let mut session = Self {
            version,
            all,
            // 0 and 1 were the handshake's.
            seq: 2,
            asked: BTreeMap::new(),
            found: Snapshot::default(),
            streams: Vec::new(),
            mix_sink: None,
            stale: false,
        };
        use protocol::SubscriptionMask as Mask;
        let mut mask = Mask::SINK | Mask::SOURCE | Mask::SERVER;
        if all {
            mask |= Mask::SINK_INPUT | Mask::SOURCE_OUTPUT;
        }
        let first = vec![
            session.ask(Query::Subscription, Command::Subscribe(mask)),
            session.ask(Query::Server, Command::GetServerInfo),
        ];
        (session, first)
    }

    fn ask(&mut self, query: Query, command: Command) -> Request {
        let seq = self.seq;
        self.seq = (self.seq + 1) % ASKED;
        self.asked.insert(seq, query);
        (seq, command)
    }

    /// A round is under way.
    fn busy(&self) -> bool {
        self.asked
            .values()
            .any(|&query| query != Query::Subscription)
    }

    /// Something changed.
    fn look_again(&mut self, step: &mut Step) {
        if self.busy() {
            self.stale = true;
        } else {
            self.found = Snapshot::default();
            self.streams.clear();
            self.mix_sink = None;
            step.send
                .push(self.ask(Query::Server, Command::GetServerInfo));
        }
    }

    fn handle(&mut self, message: &[u8]) -> io::Result<Step> {
        let mut step = Step::default();
        let mut cursor = Cursor::new(message);
        let (seq, command) = match Command::read_tag_prefixed(&mut cursor, self.version) {
            Ok(read) => read,
            Err(error) => {
                log::debug!("unknown message from the sound server: {error}");
                return Ok(step);
            }
        };
        match command {
            Command::SubscribeEvent(_) => self.look_again(&mut step),
            Command::Reply => {
                let Some(query) = self.asked.remove(&seq) else {
                    // A volume or mute was accepted.
                    return Ok(step);
                };
                match query {
                    Query::Subscription => {}
                    Query::Server => self.ask_for_defaults(&mut cursor, &mut step),
                    Query::Sink => match device(&mut cursor, self.version) {
                        Ok((sink, _)) => self.found.output = Some(sink),
                        Err(error) => log::warn!("cannot read the audio output: {error}"),
                    },
                    Query::Source => match device(&mut cursor, self.version) {
                        // A monitor is what the server offers as the default
                        // source when there is no microphone.
                        Ok((source, monitor_of)) => {
                            self.found.input = monitor_of.is_none().then_some(source);
                        }
                        Err(error) => log::warn!("cannot read the microphone: {error}"),
                    },
                    Query::Sinks => self.found.outputs = self.choices(&mut cursor, false),
                    Query::Playing => self.read_streams(&mut cursor, false),
                    Query::Recording => self.read_streams(&mut cursor, true),
                    Query::Sources => self.found.inputs = self.choices(&mut cursor, true),
                }
                if query != Query::Subscription {
                    self.finish(&mut step);
                }
            }
            Command::Error(error) => match self.asked.remove(&seq) {
                Some(Query::Subscription) => {
                    return Err(invalid(format!("cannot subscribe: {error}")));
                }
                // The device went while it was being asked about.
                Some(_) => self.finish(&mut step),
                None => {
                    log::warn!("the sound server refused a change: {error}");
                    self.look_again(&mut step);
                }
            },
            _ => {}
        }
        Ok(step)
    }

    fn ask_for_defaults(&mut self, cursor: &mut Cursor<&[u8]>, step: &mut Step) {
        let info: protocol::ServerInfo = match body(cursor, self.version) {
            Ok(info) => info,
            Err(error) => {
                log::warn!("cannot read the sound server's defaults: {error}");
                return;
            }
        };
        if let Some(name) = info.default_sink_name {
            let which = protocol::GetSinkInfo {
                index: None,
                name: Some(name),
            };
            step.send
                .push(self.ask(Query::Sink, Command::GetSinkInfo(which)));
        }
        if let Some(name) = info.default_source_name {
            let which = protocol::GetSourceInfo {
                index: None,
                name: Some(name),
            };
            step.send
                .push(self.ask(Query::Source, Command::GetSourceInfo(which)));
        }
        if self.all {
            step.send
                .push(self.ask(Query::Sinks, Command::GetSinkInfoList));
            step.send
                .push(self.ask(Query::Sources, Command::GetSourceInfoList));
            step.send
                .push(self.ask(Query::Playing, Command::GetSinkInputInfoList));
            step.send
                .push(self.ask(Query::Recording, Command::GetSourceOutputInfoList));
        }
    }

    /// The devices of a list; of sources, without the monitors of outputs. What
    /// comes after one that cannot be read is left out.
    fn choices(&mut self, cursor: &mut Cursor<&[u8]>, sources: bool) -> Vec<Choice> {
        let mut choices = Vec::new();
        while cursor.position() < cursor.get_ref().len() as u64 {
            let read = device(cursor, self.version)
                .and_then(|found| skip_rest(cursor, self.version).map(|()| found));
            match read {
                Ok((device, monitor_of)) => {
                    if !sources && device.name == mix::SINK {
                        self.mix_sink = Some(device.index);
                    } else if !(sources && (monitor_of.is_some() || device.name == mix::SINK)) {
                        choices.push(Choice {
                            index: device.index,
                            name: device.name,
                            description: device.description,
                        });
                    }
                }
                Err(error) => {
                    log::warn!("cannot read the list of audio devices: {error}");
                    break;
                }
            }
        }
        choices
    }

    /// A list of streams. What comes after one that cannot be read is left
    /// out.
    fn read_streams(&mut self, cursor: &mut Cursor<&[u8]>, recording: bool) {
        while cursor.position() < cursor.get_ref().len() as u64 {
            match stream(cursor, self.version, recording) {
                Ok(found) => self.streams.push(found),
                Err(error) => {
                    log::warn!("cannot read the list of audio streams: {error}");
                    break;
                }
            }
        }
    }

    fn finish(&mut self, step: &mut Step) {
        if self.busy() {
            return;
        }
        self.found.streams = streams::shown(self.streams.clone(), self.mix_sink);
        step.snapshot = Some(self.found.clone());
        if std::mem::take(&mut self.stale) {
            self.look_again(step);
        }
    }
}

/// A sink or a source, which begin alike, and the index of the monitor of that
/// sink or of the sink that this source monitors. Reads no further than that:
/// the crate gives up on the whole device over a sound format or a kind of port
/// that it does not know, and none of that matters here.
fn device(cursor: &mut Cursor<&[u8]>, version: u16) -> io::Result<(Device, Option<u32>)> {
    let mut read = || -> Result<_, protocol::ProtocolError> {
        let mut fields = protocol::TagStructReader::new(cursor, version);
        let index = fields.read_index()?;
        let name = fields.read_string_non_null()?;
        let description = fields.read_string()?.unwrap_or_else(|| name.clone());
        let _: protocol::SampleSpec = fields.read()?;
        let _: protocol::ChannelMap = fields.read()?;
        let _owner = fields.read_index()?;
        let volume: protocol::ChannelVolume = fields.read()?;
        let muted = fields.read_bool()?;
        let monitor = fields.read_index()?;
        // A sink's monitor, or the sink that a source monitors.
        let monitor_name = fields.read_string()?;
        Ok((
            index,
            name,
            description,
            volume,
            muted,
            monitor,
            monitor_name,
        ))
    };
    let (index, name, description, volume, muted, monitor, monitor_name) =
        read().map_err(invalid)?;
    let device = Device {
        index: index.ok_or_else(|| invalid("a device without an index"))?,
        name: name.to_string_lossy().into_owned(),
        monitor: monitor_name.map(|name| name.to_string_lossy().into_owned()),
        description: description.to_string_lossy().into_owned(),
        volumes: volume.channels().iter().map(|v| v.as_u32()).collect(),
        muted,
    };
    Ok((device, monitor))
}

/// A sink input or source output, as the server writes it. The sound format at
/// the end is passed over, for the same reason as a device's.
fn stream(cursor: &mut Cursor<&[u8]>, version: u16, recording: bool) -> io::Result<Raw> {
    let mut read = || -> Result<Raw, protocol::ProtocolError> {
        let mut fields = protocol::TagStructReader::new(cursor, version);
        let mut found = Raw {
            recording,
            adjustable: true,
            ..Raw::default()
        };
        found.index = fields.read_u32()?;
        let name = fields.read_string()?;
        found.owner_module = fields.read_index()?;
        let _client = fields.read_index()?;
        found.device = fields.read_u32()?;
        let _: protocol::SampleSpec = fields.read()?;
        let _: protocol::ChannelMap = fields.read()?;
        let mut volume = None;
        if !recording {
            volume = Some(fields.read::<protocol::ChannelVolume>()?);
        }
        fields.read_usec()?;
        fields.read_usec()?;
        fields.read_string()?;
        fields.read_string()?;
        if !recording {
            found.muted = fields.read_bool()?;
        }
        let properties: protocol::Props = fields.read()?;
        if version >= 19 {
            fields.read_bool()?;
        }
        if recording {
            if version >= 22 {
                volume = Some(fields.read::<protocol::ChannelVolume>()?);
                found.muted = fields.read_bool()?;
                let has = fields.read_bool()?;
                found.adjustable = fields.read_bool()? && has;
            }
        } else if version >= 20 {
            let has = fields.read_bool()?;
            found.adjustable = fields.read_bool()? && has;
        }
        if version >= if recording { 22 } else { 21 } {
            fields.read_tag()?;
            fields.read_u8()?;
            let _: protocol::Props = fields.read()?;
        }
        found.volumes = volume
            .iter()
            .flat_map(|volume| volume.channels())
            .map(|v| v.as_u32())
            .collect();
        let value = |key: &std::ffi::CStr| {
            properties.get_bytes(key).map_or_else(String::new, |bytes| {
                String::from_utf8_lossy(bytes.strip_suffix(&[0]).unwrap_or(bytes)).into_owned()
            })
        };
        found.name = name.map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        found.app_name = value(c"application.name");
        found.app_icon = value(c"application.icon_name");
        found.app_id = value(c"application.id");
        found.binary = value(c"application.process.binary");
        found.media_name = value(c"media.name");
        found.media_role = value(c"media.role");
        found.link_group = value(c"node.link-group");
        Ok(found)
    };
    read().map_err(invalid)
}

/// Passes over what follows [`device`] in a list.
fn skip_rest(cursor: &mut Cursor<&[u8]>, version: u16) -> io::Result<()> {
    let mut skip = || -> Result<(), protocol::ProtocolError> {
        let mut fields = protocol::TagStructReader::new(cursor, version);
        fields.read_usec()?;
        fields.read_string()?;
        fields.read_u32()?;
        let _: protocol::Props = fields.read()?;
        fields.read_usec()?;
        if version >= 15 {
            let _: protocol::Volume = fields.read()?;
            fields.read_u32()?;
            fields.read_u32()?;
            fields.read_index()?;
        }
        if version >= 16 {
            for _ in 0..fields.read_u32()? {
                fields.read_string()?;
                fields.read_string()?;
                fields.read_u32()?;
                if version >= 24 {
                    fields.read_u32()?;
                }
                if version >= 34 {
                    fields.read_string()?;
                    fields.read_u32()?;
                }
            }
            fields.read_string()?;
        }
        if version >= 21 {
            for _ in 0..fields.read_u8()? {
                fields.read_tag()?;
                fields.read_u8()?;
                let _: protocol::Props = fields.read()?;
            }
        }
        Ok(())
    };
    skip().map_err(invalid)
}

#[cfg(test)]
mod tests {
    use protocol::{SubscriptionEvent, SubscriptionEventFacility, SubscriptionEventType};

    use super::*;

    const VERSION: u16 = protocol::MAX_VERSION;

    /// A reply as it arrives, without its descriptor.
    fn reply<T: protocol::CommandReply>(seq: u32, contents: &T) -> Vec<u8> {
        let mut bytes = Vec::new();
        protocol::write_reply_message(&mut bytes, seq, contents, VERSION).unwrap();
        bytes.split_off(protocol::DESCRIPTOR_SIZE)
    }

    fn command(seq: u32, command: &Command) -> Vec<u8> {
        let mut bytes = Vec::new();
        command
            .write_tag_prefixed(seq, &mut bytes, VERSION)
            .unwrap();
        bytes
    }

    fn event() -> Vec<u8> {
        let event = SubscriptionEvent {
            event_facility: SubscriptionEventFacility::Sink,
            event_type: SubscriptionEventType::Changed,
            index: Some(3),
        };
        command(u32::MAX, &Command::SubscribeEvent(event))
    }

    fn server(sink: &str, source: &str) -> protocol::ServerInfo {
        protocol::ServerInfo {
            default_sink_name: Some(CString::new(sink).unwrap()),
            default_source_name: Some(CString::new(source).unwrap()),
            ..Default::default()
        }
    }

    fn sink() -> protocol::SinkInfo {
        let mut sink = protocol::SinkInfo::new_dummy(3);
        sink.description = Some(c"Speakers".into());
        sink.muted = true;
        sink
    }

    fn source(monitor_of: Option<u32>) -> protocol::SourceInfo {
        let sink = sink();
        protocol::SourceInfo {
            index: 7,
            name: c"mic".into(),
            sample_spec: sink.sample_spec,
            channel_map: sink.channel_map,
            cvolume: sink.cvolume,
            monitor_of_sink_index: monitor_of,
            ..Default::default()
        }
    }

    /// Answers the round that `send` opened, and returns what it found.
    fn answer_round(session: &mut Session, server_seq: u32, monitor_of: Option<u32>) -> Step {
        let step = session
            .handle(&reply(server_seq, &server("speakers", "mic")))
            .unwrap();
        let seqs: Vec<u32> = step.send.iter().map(|(seq, _)| *seq).collect();
        assert_eq!(seqs.len(), 2);
        assert!(step.snapshot.is_none());
        let half = session.handle(&reply(seqs[0], &sink())).unwrap();
        assert!(half.snapshot.is_none());
        session
            .handle(&reply(seqs[1], &source(monitor_of)))
            .unwrap()
    }

    #[test]
    fn an_account_without_a_cookie_brings_one_of_the_right_length() {
        let own: Vec<u8> = (0..=255).collect();
        assert_eq!(cookie_of(Some(own.clone())), own);
        for file in [None, Some(Vec::new()), Some(vec![7; 255])] {
            assert_eq!(cookie_of(file), vec![0; 256]);
        }
    }

    #[test]
    fn a_round_finds_the_default_devices() {
        let (mut session, first) = Session::new(VERSION, false);
        assert!(matches!(first[0].1, Command::Subscribe(_)));
        assert!(matches!(first[1].1, Command::GetServerInfo));
        let step = answer_round(&mut session, first[1].0, None);
        let snapshot = step.snapshot.unwrap();
        let output = snapshot.output.unwrap();
        assert_eq!(output.description, "Speakers");
        assert_eq!((output.index, output.muted, output.level()), (3, true, 1.0));
        // Named where there is no description.
        assert_eq!(snapshot.input.unwrap().description, "mic");
        assert!(step.send.is_empty());
    }

    #[test]
    fn a_monitor_is_not_a_microphone() {
        let (mut session, first) = Session::new(VERSION, false);
        let step = answer_round(&mut session, first[1].0, Some(3));
        assert_eq!(step.snapshot.unwrap().input, None);
    }

    #[test]
    fn an_unknown_sound_format_does_not_hide_a_device() {
        let mut bytes = reply(5, &sink());
        // The encoding of the last format, before its empty property list:
        // TrueHD, which the crate does not know.
        let encoding = bytes.len() - 3;
        assert_eq!(bytes[encoding], protocol::FormatEncoding::Pcm as u8);
        bytes[encoding] = 7;
        let after_head = || {
            let mut cursor = Cursor::new(bytes.as_slice());
            Command::read_tag_prefixed(&mut cursor, VERSION).unwrap();
            cursor
        };
        assert!(body::<protocol::SinkInfo>(&mut after_head(), VERSION).is_err());
        let (found, _) = device(&mut after_head(), VERSION).unwrap();
        assert_eq!((found.index, found.muted), (3, true));
        assert_eq!(found.description, "Speakers");
    }

    #[test]
    fn every_device_is_listed_where_asked_for() {
        let (mut session, first) = Session::new(VERSION, true);
        let step = session
            .handle(&reply(first[1].0, &server("speakers", "mic")))
            .unwrap();
        assert!(matches!(
            step.send[2..],
            [
                (_, Command::GetSinkInfoList),
                (_, Command::GetSourceInfoList),
                (_, Command::GetSinkInputInfoList),
                (_, Command::GetSourceOutputInfoList)
            ]
        ));
        let mut second = sink();
        second.name = c"hdmi".into();
        second.description = None;
        // A format the crate does not know, in the first of two.
        let mut sinks = reply(step.send[2].0, &sink());
        let encoding = sinks.len() - 3;
        sinks[encoding] = 7;
        let head = reply(0, &sink()).len() - body_length(&sink());
        sinks.extend(&reply(0, &second)[head..]);

        let mut monitor = source(Some(3));
        monitor.name = c"speakers.monitor".into();
        let mut sources = reply(step.send[3].0, &monitor);
        sources.extend(&reply(0, &source(None))[head..]);

        session.handle(&reply(step.send[0].0, &sink())).unwrap();
        session
            .handle(&reply(step.send[1].0, &source(None)))
            .unwrap();
        session.handle(&sinks).unwrap();
        session.handle(&sources).unwrap();

        let mut props = protocol::Props::new();
        props.set(protocol::Prop::ApplicationName, c"Player");
        props.set(protocol::Prop::MediaName, c"Song");
        let playing = protocol::SinkInputInfo {
            index: 12,
            name: c"stream".into(),
            sink_index: 3,
            sample_spec: sink().sample_spec,
            channel_map: sink().channel_map,
            cvolume: sink().cvolume,
            props: props.clone(),
            muted: true,
            has_volume: true,
            volume_writable: true,
            ..Default::default()
        };
        let recording = protocol::SourceOutputInfo {
            index: 13,
            name: c"stream".into(),
            source_index: 7,
            sample_spec: sink().sample_spec,
            channel_map: sink().channel_map,
            cvolume: sink().cvolume,
            props,
            has_volume: true,
            volume_writable: false,
            ..Default::default()
        };
        session
            .handle(&reply(step.send[4].0, &vec![playing.clone(), playing]))
            .unwrap();
        let found = session
            .handle(&reply(step.send[5].0, &vec![recording]))
            .unwrap()
            .snapshot
            .unwrap();
        let streams = &found.streams;
        assert_eq!(streams.len(), 3);
        assert_eq!(
            (streams[0].app.as_str(), streams[0].title.as_str()),
            ("Player", "Song")
        );
        assert_eq!((streams[0].id.index, streams[0].device), (12, 3));
        assert!(streams[0].muted && streams[0].adjustable);
        assert_eq!(streams[2].device, 7);
        assert!(!streams[2].muted && !streams[2].adjustable);
        let names = |list: &[Choice]| -> Vec<String> {
            list.iter().map(|one| one.description.clone()).collect()
        };
        assert_eq!(names(&found.outputs), ["Speakers", "hdmi"]);
        assert_eq!(names(&found.inputs), ["mic"]);
    }

    /// How long the contents are without the head of the reply.
    fn body_length<T: protocol::CommandReply>(contents: &T) -> usize {
        let bytes = reply(0, contents);
        let mut cursor = Cursor::new(bytes.as_slice());
        Command::read_tag_prefixed(&mut cursor, VERSION).unwrap();
        bytes.len() - cursor.position() as usize
    }

    #[test]
    fn a_change_during_a_round_starts_another() {
        let (mut session, first) = Session::new(VERSION, false);
        for _ in 0..3 {
            assert!(session.handle(&event()).unwrap().send.is_empty());
        }
        let step = answer_round(&mut session, first[1].0, None);
        assert!(step.snapshot.is_some());
        assert!(matches!(step.send[..], [(_, Command::GetServerInfo)]));
        let step = answer_round(&mut session, step.send[0].0, None);
        assert!(step.send.is_empty());
        // And one after it starts a round at once.
        let step = session.handle(&event()).unwrap();
        assert!(matches!(step.send[..], [(_, Command::GetServerInfo)]));
    }

    #[test]
    fn a_device_that_is_gone_is_none_and_a_refusal_is_checked() {
        let (mut session, first) = Session::new(VERSION, false);
        let step = session
            .handle(&reply(first[1].0, &server("gone", "gone")))
            .unwrap();
        let gone = Command::Error(protocol::PulseError::NoEntity);
        session.handle(&command(step.send[0].0, &gone)).unwrap();
        let step = session.handle(&command(step.send[1].0, &gone)).unwrap();
        assert_eq!(step.snapshot, Some(Snapshot::default()));

        // A volume the server would not set.
        let step = session.handle(&command(ASKED, &gone)).unwrap();
        assert!(matches!(step.send[..], [(_, Command::GetServerInfo)]));
    }

    #[test]
    fn the_balance_is_kept() {
        let mut device = Device {
            index: 0,
            name: String::new(),
            monitor: None,
            description: String::new(),
            volumes: vec![NORM / 4, NORM / 2],
            muted: false,
        };
        device.set_level(1.0);
        assert_eq!(device.volumes, [NORM / 2, NORM]);
        device.set_level(0.0);
        assert_eq!(device.volumes, [0, 0]);
        // From silence there is no balance to keep.
        device.set_level(0.4);
        assert_eq!(device.volumes, [26214, 26214]);
        assert_eq!((device.level() * 100.0).round(), 40.0);
    }

    #[test]
    fn audio_data_is_passed_over() {
        let mut bytes = Vec::new();
        for channel in [0, u32::MAX] {
            let descriptor = protocol::Descriptor {
                length: 2,
                channel,
                offset: 0,
                flags: protocol::DescriptorFlags::empty(),
            };
            protocol::write_descriptor(&mut bytes, &descriptor).unwrap();
            bytes.extend([1, 2]);
        }
        let mut stream = Cursor::new(bytes);
        assert_eq!(read_message(&mut stream).unwrap(), None);
        assert_eq!(read_message(&mut stream).unwrap(), Some(vec![1, 2]));
        assert!(read_message(&mut stream).is_err());
    }
}
