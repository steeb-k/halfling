//! Leaves a terminal line's settings as its programs made them.

use std::os::fd::AsFd;

use rustix::termios::{InputModes, OptionalActions, tcgetattr, tcsetattr};

/// Does something that may turn on UTF-8 input on the line, as VTE does whenever
/// it is given one, and then has that as it was.
///
/// sudo puts the line back at its end only if nobody else has changed it, and
/// would leave a shell that does not show what is typed.
pub fn keeping_utf8<T>(line: impl AsFd, act: impl FnOnce() -> T) -> T {
    let before = tcgetattr(&line);
    let result = act();
    let Ok(before) = before else { return result };
    let utf8 = before.input_modes & InputModes::IUTF8;
    let put_back = tcgetattr(&line).and_then(|mut now| {
        if now.input_modes & InputModes::IUTF8 == utf8 {
            return Ok(());
        }
        now.input_modes.toggle(InputModes::IUTF8);
        tcsetattr(&line, OptionalActions::Now, &now)
    });
    if let Err(error) = put_back {
        log::warn!("the terminal line may have changed: {error}");
    }
    result
}

#[cfg(test)]
mod tests {
    use std::os::fd::OwnedFd;

    use rustix::pty::{OpenptFlags, grantpt, openpt, unlockpt};
    use rustix::termios::{LocalModes, Termios};

    use super::*;

    fn line() -> OwnedFd {
        let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
        grantpt(&master).unwrap();
        unlockpt(&master).unwrap();
        master
    }

    fn change(line: &OwnedFd, how: impl FnOnce(&mut Termios)) {
        let mut modes = tcgetattr(line).unwrap();
        how(&mut modes);
        tcsetattr(line, OptionalActions::Now, &modes).unwrap();
    }

    #[test]
    fn utf8_input_stays_as_it_was() {
        let line = line();
        for on in [false, true] {
            change(&line, |modes| modes.input_modes.set(InputModes::IUTF8, on));
            let before = tcgetattr(&line).unwrap().input_modes;
            keeping_utf8(&line, || {
                change(&line, |modes| modes.input_modes.toggle(InputModes::IUTF8));
            });
            assert_eq!(tcgetattr(&line).unwrap().input_modes, before);
        }
    }

    #[test]
    fn what_a_program_changes_meanwhile_stays() {
        let line = line();
        keeping_utf8(&line, || {
            change(&line, |modes| {
                modes.input_modes.toggle(InputModes::IUTF8);
                modes.local_modes.remove(LocalModes::ECHO);
            });
        });
        let after = tcgetattr(&line).unwrap();
        assert!(!after.local_modes.contains(LocalModes::ECHO));
    }
}
