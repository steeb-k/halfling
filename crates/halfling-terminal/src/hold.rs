//! Holds a program's output back for the third of a second the slide takes.
//!
//! VTE reads what programs print on the thread that draws, and a flood of
//! colored text can cost it 40 ms a frame. So a terminal that is printing is
//! stopped as with Ctrl+S, by the terminal line itself: the program waits in
//! its next write, and nothing is lost. Should this program die meanwhile, the
//! line goes with it, and nothing stays stopped.

use std::os::fd::{AsFd, OwnedFd};

use rustix::pty::{OpenptFlags, ioctl_tiocgptpeer};
use rustix::termios::{Action, tcflow};

/// Output is held for as long as this lives.
pub struct Held(OwnedFd);

impl Held {
    /// `None` if it cannot be, and then the output just goes on.
    pub fn new(pty: impl AsFd) -> Option<Self> {
        let flags = OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC;
        let line = ioctl_tiocgptpeer(pty, flags).ok()?;
        tcflow(&line, Action::OOff).ok()?;
        Some(Self(line))
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        if let Err(error) = tcflow(&self.0, Action::OOn) {
            log::warn!("output may stay stopped: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::io::{Read as _, Write as _};
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    use rustix::pty::{grantpt, openpt, unlockpt};

    use super::*;

    #[test]
    fn output_waits_and_is_not_lost() {
        let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
        grantpt(&master).unwrap();
        unlockpt(&master).unwrap();
        let program = ioctl_tiocgptpeer(&master, OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();

        let held = Held::new(&master).unwrap();
        let (wrote, written) = mpsc::channel();
        let writer = thread::spawn(move || {
            let mut program = File::from(program);
            program.write_all(b"hello").unwrap();
            wrote.send(()).unwrap();
            program
        });
        assert!(written.recv_timeout(Duration::from_millis(150)).is_err());
        drop(held);
        written.recv_timeout(Duration::from_secs(5)).unwrap();
        let mut seen = [0; 5];
        File::from(master).read_exact(&mut seen).unwrap();
        assert_eq!(&seen, b"hello");
        drop(writer.join().unwrap());
    }
}
