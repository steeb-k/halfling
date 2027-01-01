//! Whether niri would hand on a key typed in the overview: the stream of patch
//! `0013`, spoken as plain JSON beside `niri_ipc`.
//!
//! niri alone knows who opened the overview and who has moved the focus since,
//! so halfling does not work this out for itself.

use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use serde::Deserialize;

use crate::Niri;

#[derive(Deserialize)]
struct Line {
    ready: bool,
}

/// Reads the stream until it closes or `on_ready` says to stop. `Ok(false)` to
/// stop for good: also if this niri has no such stream.
fn follow(socket: &Path, on_ready: &mut impl FnMut(bool) -> bool) -> io::Result<bool> {
    let mut stream = UnixStream::connect(socket)?;
    stream.write_all(b"\"OverviewSearchStream\"\n")?;
    let mut lines = BufReader::new(stream).lines();
    let Some(reply) = lines.next() else {
        return Ok(true);
    };
    if serde_json::from_str::<serde_json::Value>(&reply?)?
        .get("Ok")
        .is_none()
    {
        return Ok(false);
    }
    for line in lines {
        // What cannot be read is no yes.
        let ready = serde_json::from_str::<Line>(&line?).is_ok_and(|line| line.ready);
        if !on_ready(ready) {
            return Ok(false);
        }
    }
    Ok(true)
}

impl Niri {
    /// Follows on a new thread whether a typed key would be handed on, until
    /// `on_ready` returns false or niri turns out not to say. It is told no
    /// whenever the stream is lost.
    pub fn watch_overview_search(&self, mut on_ready: impl FnMut(bool) -> bool + Send + 'static) {
        let Ok(socket) = self.path().map(PathBuf::from) else {
            return;
        };
        let spawned = thread::Builder::new()
            .name("niri-search".into())
            .spawn(move || {
                loop {
                    let followed = follow(&socket, &mut on_ready);
                    if let Err(error) = &followed {
                        log::debug!("cannot follow niri's overview search: {error}");
                    }
                    if matches!(followed, Ok(false)) || !on_ready(false) {
                        break;
                    }
                    thread::sleep(Duration::from_secs(2));
                }
            });
        if let Err(error) = spawned {
            log::warn!("cannot follow niri's overview search: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::net::UnixListener;

    use super::*;

    #[test]
    fn the_stream_is_read_and_a_refusal_ends_it() {
        let path = std::env::temp_dir().join(format!("halfling-search-{}", std::process::id()));
        let _ = fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let server = thread::spawn(move || {
            for reply in [
                "{\"Ok\":\"Handled\"}\n{\"ready\":true}\n{\"ready\":false}\n{\"ready\":true}\nnonsense\n",
                "{\"Err\":\"error parsing request\"}\n",
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = String::new();
                BufReader::new(&stream).read_line(&mut request).unwrap();
                assert_eq!(request, "\"OverviewSearchStream\"\n");
                stream.write_all(reply.as_bytes()).unwrap();
            }
        });
        let mut seen = Vec::new();
        let mut take = |ready| {
            seen.push(ready);
            true
        };
        assert!(follow(&path, &mut take).unwrap());
        assert!(!follow(&path, &mut take).unwrap());
        server.join().unwrap();
        assert_eq!(seen, [true, false, true, false]);
        fs::remove_file(&path).unwrap();
    }
}
