//! The clock, with the notification bell. It wakes only when its text can change.

use std::os::fd::{AsRawFd, OwnedFd};
use std::time::{SystemTime, UNIX_EPOCH};

use gtk::accessible::Property;
use gtk::glib;
use gtk::prelude::*;
use halfling_config::strftime;
use halfling_services::zone;
use rustix::time::{
    Itimerspec, TimerfdClockId, TimerfdFlags, TimerfdTimerFlags, Timespec, timerfd_create,
    timerfd_settime,
};

use super::notifications::BellButton;
use super::{BarModule, Context, Topic, Update};

pub struct Clock {
    button: BellButton,
    _ticker: Option<Ticker>,
}

impl Clock {
    pub fn new(context: &Context) -> Self {
        let clock = &context.config.clock;
        let format = if context.config.position.is_vertical() {
            clock.format_vertical.clone()
        } else {
            clock.format.clone()
        };

        let label = gtk::Label::new(None);
        label.add_css_class("clock");
        label.set_justify(gtk::Justification::Center);

        let button = BellButton::new(context, Some(&label));

        let show = {
            let named = button.button.clone();
            let label = label.clone();
            let format = format.clone();
            let name = clock.timezone.clone();
            if !name.is_empty() && !zone::exists(&name) {
                log::warn!("there is no time zone {name}; the clock shows the system's");
            }
            let gap = if context.config.position.is_vertical() {
                "\n"
            } else {
                " "
            };
            move || {
                let (time, other) = match zone::elsewhere(&name) {
                    Some(time) => (time, true),
                    None => (zone::here(), false),
                };
                let mut text = strftime::format_time(&time.at, &format).unwrap_or_default();
                if other {
                    text.push_str(gap);
                    text.push_str(&time.zone);
                }
                label.set_text(&text);
                named.update_property(&[Property::Label(&format!(
                    "{}, calendar and notifications",
                    text.replace('\n', ":")
                ))]);
            }
        };
        show();

        let step = if strftime::shows_seconds(&format) {
            1
        } else {
            60
        };
        let ticker = Ticker::new(step, show)
            .inspect_err(|error| log::error!("the clock will not advance: {error}"))
            .ok();
        Self {
            button,
            _ticker: ticker,
        }
    }
}

impl BarModule for Clock {
    fn widget(&self) -> gtk::Widget {
        self.button.button.clone().upcast()
    }

    fn topics(&self) -> &'static [Topic] {
        &[Topic::Notifications]
    }

    fn update(&mut self, update: &Update) {
        if let Update::Notifications(indicator) = update {
            self.button.show(indicator);
        }
    }
}

/// The next multiple of `step` seconds after `now`. Local minutes start where
/// epoch minutes do, since time zone offsets are whole minutes.
fn next_boundary(now: u64, step: u64) -> u64 {
    (now / step + 1) * step
}

/// Calls a function at every boundary of the wall clock. It uses a timer on the
/// realtime clock, unlike GLib's timeouts, so it does not drift, fires right
/// after a suspend and notices when the clock is set.
pub struct Ticker(Option<glib::SourceId>);

impl Ticker {
    pub fn new(step: u64, mut tick: impl FnMut() + 'static) -> std::io::Result<Self> {
        let timer = timerfd_create(
            TimerfdClockId::Realtime,
            TimerfdFlags::NONBLOCK | TimerfdFlags::CLOEXEC,
        )?;
        arm(&timer, step)?;
        let fd = timer.as_raw_fd();
        let source = glib_unix::unix_fd_add_local(fd, glib::IOCondition::IN, move |_, _| {
            // Fails with ECANCELED when the clock was set, which also means
            // the text should be redrawn.
            let _ = rustix::io::read(&timer, &mut [0u8; 8]);
            tick();
            if let Err(error) = arm(&timer, step) {
                log::error!("the clock stopped: {error}");
            }
            glib::ControlFlow::Continue
        });
        Ok(Self(Some(source)))
    }
}

impl Drop for Ticker {
    fn drop(&mut self) {
        if let Some(source) = self.0.take() {
            source.remove();
        }
    }
}

fn arm(timer: &OwnedFd, step: u64) -> std::io::Result<()> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let at = next_boundary(now, step);
    let spec = Itimerspec {
        it_interval: Timespec {
            tv_sec: 0,
            tv_nsec: 0,
        },
        it_value: Timespec {
            tv_sec: at.try_into().map_err(std::io::Error::other)?,
            tv_nsec: 0,
        },
    };
    timerfd_settime(
        timer,
        TimerfdTimerFlags::ABSTIME | TimerfdTimerFlags::CANCEL_ON_SET,
        &spec,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wakes_at_the_next_boundary() {
        assert_eq!(next_boundary(120, 60), 180);
        assert_eq!(next_boundary(179, 60), 180);
        assert_eq!(next_boundary(179, 1), 180);
    }
}
