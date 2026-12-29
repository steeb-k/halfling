//! The red indicator while something is recorded. It is on every bar, whatever
//! the config says, and a click stops the recording.

use gtk::accessible::Property;
use gtk::prelude::*;

use super::{BarModule, Context, Topic, Update};
use crate::app::{Msg, RecordMsg};

/// What is being recorded, and for how long.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Indicator {
    pub what: String,
    pub seconds: u64,
}

/// `short` for a bar at a side, which is narrow.
fn elapsed(seconds: u64, short: bool) -> String {
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    match hours {
        0 if short && minutes > 9 => format!("{minutes}m"),
        0 => format!("{minutes}:{seconds:02}"),
        _ if short => format!("{hours}h{minutes:02}"),
        _ => format!("{hours}:{minutes:02}:{seconds:02}"),
    }
}

pub struct Recording {
    button: gtk::Button,
    time: gtk::Label,
    vertical: bool,
}

impl Recording {
    pub fn new(context: &Context) -> Self {
        let content = gtk::Box::new(context.orientation(), 4);
        content.append(&gtk::Image::from_icon_name("media-record-symbolic"));
        let time = gtk::Label::new(None);
        time.add_css_class("numeric");
        content.append(&time);

        let button = gtk::Button::new();
        button.set_child(Some(&content));
        button.add_css_class("flat");
        button.add_css_class("status");
        button.add_css_class("recording");
        // As thick as the bar, so that it is hit at the screen's edge too.
        let (along, across) = (gtk::Align::Center, gtk::Align::Fill);
        let vertical = context.config.position.is_vertical();
        let (halign, valign) = if vertical {
            (across, along)
        } else {
            (along, across)
        };
        button.set_halign(halign);
        button.set_valign(valign);
        button.set_visible(false);
        button.update_property(&[Property::Label("Stop recording")]);
        let shell = context.shell.clone();
        button.connect_clicked(move |_| {
            // Fails only during shutdown.
            let _ = shell.send(Msg::Record(Box::new(RecordMsg::Stop)));
        });
        Self {
            button,
            time,
            vertical,
        }
    }
}

impl BarModule for Recording {
    fn widget(&self) -> gtk::Widget {
        self.button.clone().upcast()
    }

    fn topics(&self) -> &'static [Topic] {
        &[Topic::Recording]
    }

    fn update(&mut self, update: &Update) {
        let Update::Recording(indicator) = update else {
            return;
        };
        self.button.set_visible(indicator.is_some());
        let Some(Indicator { what, seconds }) = indicator else {
            return;
        };
        self.time.set_label(&elapsed(*seconds, self.vertical));
        let said = format!("Recording {what}, {}", elapsed(*seconds, false));
        self.button
            .set_tooltip_text(Some(&format!("{said}. Click to stop.")));
        self.button.update_property(&[Property::Description(&said)]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elapsed_time_reads_as_a_clock() {
        assert_eq!(elapsed(5, false), "0:05");
        assert_eq!(elapsed(599, true), "9:59");
        assert_eq!(elapsed(600, true), "10m");
        assert_eq!(elapsed(3723, false), "1:02:03");
        assert_eq!(elapsed(3723, true), "1h02");
    }
}
