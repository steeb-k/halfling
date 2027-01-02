//! Tells the dropdown terminal that the capture panel has the keyboard for a
//! while, so that it does not hide itself for that: capturing the screen must
//! leave what is on it alone.
//!
//! What is said runs out in the terminal after a few seconds, so it is said
//! again until the capture is over; should the shell die, the terminal is free
//! again by itself.

use std::cell::RefCell;
use std::thread;
use std::time::Duration;

use gtk::glib;
use halfling_ipc::terminal::{self, TerminalRequest};

/// How often the hold is renewed; well inside what the terminal keeps it for.
const RENEW: Duration = Duration::from_secs(2);

/// What to do about the hold, given whether the capture surfaces are up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Start,
    Stop,
    Nothing,
}

fn step(capturing: bool, holding: bool) -> Step {
    match (capturing, holding) {
        (true, false) => Step::Start,
        (false, true) => Step::Stop,
        _ => Step::Nothing,
    }
}

#[derive(Default)]
pub struct Hold(RefCell<Option<glib::SourceId>>);

impl Hold {
    /// Call whenever the surfaces may have come or gone.
    pub fn sync(&self, capturing: bool) {
        let holding = self.0.borrow().is_some();
        match step(capturing, holding) {
            Step::Start => {
                say(TerminalRequest::Hold);
                let id = glib::timeout_add_local(RENEW, || {
                    say(TerminalRequest::Hold);
                    glib::ControlFlow::Continue
                });
                self.0.replace(Some(id));
            }
            Step::Stop => {
                if let Some(id) = self.0.take() {
                    id.remove();
                }
                say(TerminalRequest::Release);
            }
            Step::Nothing => {}
        }
    }
}

/// Off the main loop; a terminal that is not there is not started for this,
/// and one that does not answer is not waited for.
fn say(request: TerminalRequest) {
    let Some(socket) = terminal::socket_path() else {
        return;
    };
    thread::spawn(move || {
        let no_start = || Err("not started for this".to_owned());
        if let Err(error) = terminal::send(&socket, request, no_start) {
            log::debug!("terminal {request:?}: {error}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_starts_with_the_surfaces_and_stops_with_them() {
        assert_eq!(step(true, false), Step::Start);
        assert_eq!(step(true, true), Step::Nothing);
        assert_eq!(step(false, true), Step::Stop);
        assert_eq!(step(false, false), Step::Nothing);
    }
}
