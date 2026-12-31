//! One source that hears both the output and the microphone, for a recorder
//! that can listen to only one: a silent sink of halfling's own with a loopback
//! into it from each. The server keeps these until they are unloaded, whoever
//! asked for them, so they carry a name by which leftovers are found.
//!
//! Everything here blocks, on a connection of its own.

use std::ffi::CString;
use std::io::{self, Cursor};
use std::os::unix::net::UnixStream;

use pulseaudio::protocol::{self, Command};

use super::pulse::{HANDSHAKE, answer, handshake, invalid, read_message};

/// Part of the argument of every module loaded here.
pub(super) const SINK: &str = "halfling_recording_mix";

/// Loaded modules that make up the mix.
#[derive(Debug, Clone)]
pub struct Mix {
    modules: Vec<u32>,
}

struct Server {
    stream: UnixStream,
    version: u16,
    seq: u32,
}

impl Server {
    fn connect() -> io::Result<Self> {
        let path = pulseaudio::socket_path_from_env()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no sound server socket"))?;
        let mut stream = UnixStream::connect(path)?;
        stream.set_read_timeout(Some(HANDSHAKE))?;
        stream.set_write_timeout(Some(HANDSHAKE))?;
        let version = handshake(&mut stream)?;
        Ok(Self {
            stream,
            version,
            seq: 2,
        })
    }

    fn send(&mut self, command: &Command) -> io::Result<()> {
        self.seq += 1;
        protocol::write_command_message(&mut self.stream, self.seq, command, self.version)
            .map_err(invalid)
    }

    /// The number of the module loaded.
    fn load(&mut self, name: &str, arguments: &str) -> io::Result<u32> {
        let command = Command::LoadModule(protocol::LoadModuleParams {
            name: CString::new(name).map_err(invalid)?,
            arguments: Some(CString::new(arguments).map_err(invalid)?),
        });
        self.send(&command)?;
        let message = loop {
            if let Some(message) = read_message(&mut self.stream)? {
                break message;
            }
        };
        let mut cursor = Cursor::new(message.as_slice());
        match Command::read_tag_prefixed(&mut cursor, self.version).map_err(invalid)? {
            (_, Command::Reply) => protocol::TagStructReader::new(&mut cursor, self.version)
                .read_u32()
                .map_err(invalid),
            (_, other) => Err(invalid(format!("{name} was refused: {other:?}"))),
        }
    }

    fn unload(&mut self, module: u32) -> io::Result<()> {
        self.send(&Command::UnloadModule(module))?;
        // Whatever it says, there is nothing else to do.
        while read_message(&mut self.stream)?.is_none() {}
        Ok(())
    }
}

/// Whether `name` can stand in a module's argument as it is.
fn plain(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| !c.is_whitespace() && !c.is_control() && !matches!(c, '"' | '\'' | '\\'))
}

/// The modules to load, in order.
fn modules(output: &str, mic: &str) -> Option<[(&'static str, String); 3]> {
    if !plain(output) || !plain(mic) {
        return None;
    }
    let sink = (
        "module-null-sink",
        format!("sink_name={SINK} sink_properties=device.description=halfling-recording-mix"),
    );
    let into = |source: &str| {
        (
            "module-loopback",
            format!(
                "source={source} sink={SINK} latency_msec=40 \
                 source_dont_move=true sink_dont_move=true"
            ),
        )
    };
    Some([sink, into(output), into(mic)])
}

impl Mix {
    /// The source to record.
    pub fn source() -> String {
        format!("{SINK}.monitor")
    }

    /// Mixes the sources `output` and `mic`. Nothing is left loaded on failure.
    pub fn load(output: &str, mic: &str) -> Result<Self, String> {
        let wanted = modules(output, mic).ok_or("the device names cannot be used")?;
        // Any a killed shell left would give the sink another name.
        unload_leftovers();
        let mut server = Server::connect().map_err(|error| error.to_string())?;
        let mut mix = Self {
            modules: Vec::new(),
        };
        for (name, arguments) in wanted {
            match server.load(name, &arguments) {
                Ok(module) => mix.modules.push(module),
                Err(error) => {
                    mix.unload();
                    return Err(error.to_string());
                }
            }
        }
        Ok(mix)
    }

    pub fn unload(&self) {
        let result = Server::connect().and_then(|mut server| {
            for &module in self.modules.iter().rev() {
                server.unload(module)?;
            }
            Ok(())
        });
        if let Err(error) = result {
            log::warn!("cannot remove the recording's audio mix: {error}");
        }
    }
}

/// Unloads whatever an earlier run of halfling left.
pub fn unload_leftovers() {
    let result = Server::connect().and_then(|mut server| {
        server.send(&Command::GetModuleInfoList)?;
        let list: protocol::ModuleInfoList = answer(&mut server.stream, server.version)?;
        for module in list.iter().rev() {
            let ours = module
                .argument
                .as_ref()
                .is_some_and(|argument| argument.to_string_lossy().contains(SINK));
            if ours {
                server.unload(module.index)?;
            }
        }
        Ok(())
    });
    if let Err(error) = result {
        log::debug!("cannot look for a leftover audio mix: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mix_takes_only_plain_names() {
        let wanted = modules("alsa_output.pci.monitor", "alsa_input.usb-0").unwrap();
        assert_eq!(wanted[0].0, "module-null-sink");
        assert!(
            wanted[1]
                .1
                .starts_with("source=alsa_output.pci.monitor sink=")
        );
        assert!(wanted[2].1.starts_with("source=alsa_input.usb-0 sink="));
        assert!(wanted.iter().all(|(_, arguments)| arguments.contains(SINK)));
        for hostile in ["a b", "x sink=other", "a\"b", "a\nb", ""] {
            assert!(modules(hostile, "mic").is_none(), "{hostile:?}");
            assert!(modules("out", hostile).is_none(), "{hostile:?}");
        }
    }
}
