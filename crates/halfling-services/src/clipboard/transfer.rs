//! Moving bytes over the pipes of the protocol without ever waiting: a source
//! or reader that is slow, silent or endless is bounded in size and time.

use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::time::{Duration, Instant};

use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
use rustix::io::{Errno, read, write};
use rustix::pipe::{PipeFlags, pipe_with};

/// How long a source has to deliver a format, and a reader to take it.
pub const READ_TIME: Duration = Duration::from_secs(5);
pub const WRITE_TIME: Duration = Duration::from_secs(30);
/// The most moved in one go, so that one transfer does not starve the rest.
const TURN: usize = 4 * 1024 * 1024;

fn nonblocking(fd: &OwnedFd) -> io::Result<()> {
    Ok(fcntl_setfl(fd, fcntl_getfl(fd)? | OFlags::NONBLOCK)?)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    TooLarge,
    TooSlow,
    Broken,
}

/// One format being read.
pub struct Incoming {
    from: OwnedFd,
    buffer: Vec<u8>,
    limit: usize,
    deadline: Instant,
}

impl Incoming {
    /// The reader, and the end to hand to the source.
    pub fn new(limit: usize, now: Instant) -> io::Result<(Self, OwnedFd)> {
        let (from, to) = pipe_with(PipeFlags::CLOEXEC)?;
        // Only our end: the source may well expect to be able to wait.
        nonblocking(&from)?;
        let incoming = Self {
            from,
            buffer: Vec::new(),
            limit,
            deadline: now + READ_TIME,
        };
        Ok((incoming, to))
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.from.as_fd()
    }

    pub fn deadline(&self) -> Instant {
        self.deadline
    }

    /// Reads what there is. `None` while there is more to come.
    pub fn step(&mut self, now: Instant) -> Option<Result<Vec<u8>, Failure>> {
        let mut chunk = [0; 64 * 1024];
        let mut moved = 0;
        while moved < TURN {
            match read(&self.from, &mut chunk) {
                Ok(0) => return Some(Ok(std::mem::take(&mut self.buffer))),
                Ok(n) => {
                    if self.buffer.len() + n > self.limit {
                        return Some(Err(Failure::TooLarge));
                    }
                    self.buffer.extend_from_slice(&chunk[..n]);
                    moved += n;
                }
                Err(Errno::AGAIN) => break,
                Err(Errno::INTR) => {}
                Err(_) => return Some(Err(Failure::Broken)),
            }
        }
        (now >= self.deadline).then_some(Err(Failure::TooSlow))
    }
}

/// One format being written to a program that pastes.
pub struct Outgoing {
    to: OwnedFd,
    data: std::sync::Arc<[u8]>,
    written: usize,
    deadline: Instant,
}

impl Outgoing {
    pub fn new(to: OwnedFd, data: std::sync::Arc<[u8]>, now: Instant) -> io::Result<Self> {
        nonblocking(&to)?;
        Ok(Self {
            to,
            data,
            written: 0,
            deadline: now + WRITE_TIME,
        })
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.to.as_fd()
    }

    pub fn deadline(&self) -> Instant {
        self.deadline
    }

    /// Writes what the reader has room for. True when there is no more to do,
    /// however that came about; dropping it then closes the pipe.
    pub fn step(&mut self, now: Instant) -> bool {
        let mut moved = 0;
        while moved < TURN {
            let rest = &self.data[self.written..];
            if rest.is_empty() {
                return true;
            }
            match write(&self.to, rest) {
                Ok(n) => {
                    self.written += n;
                    moved += n;
                }
                Err(Errno::AGAIN) => break,
                Err(Errno::INTR) => {}
                // The reader has gone. (The signal for it is ignored by Rust.)
                Err(_) => return true,
            }
        }
        self.written == self.data.len() || now >= self.deadline
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_to_the_end_and_no_further_than_the_limit() {
        let now = Instant::now();
        let (mut incoming, to) = Incoming::new(10, now).unwrap();
        assert_eq!(incoming.step(now), None);
        write(&to, b"hello").unwrap();
        assert_eq!(incoming.step(now), None);
        drop(to);
        assert_eq!(incoming.step(now), Some(Ok(b"hello".to_vec())));

        let (mut incoming, to) = Incoming::new(10, now).unwrap();
        write(&to, b"hello world").unwrap();
        assert_eq!(incoming.step(now), Some(Err(Failure::TooLarge)));
        // The source is told by the pipe closing.
        drop(incoming);
        assert!(write(&to, b"x").is_err());
    }

    #[test]
    fn a_reader_that_has_gone_ends_the_writing() {
        let now = Instant::now();
        let (from, to) = pipe_with(PipeFlags::CLOEXEC).unwrap();
        let data: std::sync::Arc<[u8]> = vec![0; 1 << 20].into();
        let mut outgoing = Outgoing::new(to, data, now).unwrap();
        assert!(!outgoing.step(now));
        drop(from);
        assert!(outgoing.step(now));
    }
}
