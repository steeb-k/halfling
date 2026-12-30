//! A place to try a sideways swipe: niri's progress of it, drawn. This
//! application's own swipes send nothing (`halfling_niri::gestures`).

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use halfling_niri::Niri;
use halfling_niri::gestures::{Side, Swipe, SwipeEvent, TEST_APP_ID};

pub struct TestArea {
    pub widget: adw::PreferencesGroup,
    bar: gtk::ProgressBar,
    said: gtk::Label,
    watching: Cell<bool>,
}

fn told(swipe: &Swipe) -> String {
    let side = match swipe.side {
        Some(Side::Left) => "left",
        Some(Side::Right) => "right",
        None => "",
    };
    let count = match swipe.triggers {
        0 => "No trigger yet".to_owned(),
        1 => format!("1 trigger, {side}"),
        n => format!("{n} triggers, the last one {side}"),
    };
    match swipe.completed {
        _ if swipe.fingers.is_some() => format!("{count}\nTraveled {:.0}", swipe.travel.abs()),
        Some(false) => format!("{count}\nCanceled"),
        _ => format!("{count}\nLifted"),
    }
}

impl TestArea {
    pub fn new() -> Rc<Self> {
        let widget = adw::PreferencesGroup::new();
        widget.set_title("Try it");
        let card = gtk::Box::new(gtk::Orientation::Vertical, 12);
        card.add_css_class("card");
        card.set_height_request(140);
        let bar = gtk::ProgressBar::new();
        bar.set_margin_start(18);
        bar.set_margin_end(18);
        bar.update_property(&[gtk::accessible::Property::Label("Toward the next trigger")]);
        let said = gtk::Label::new(Some("Nothing yet"));
        said.set_justify(gtk::Justification::Center);
        said.set_wrap(true);
        said.set_margin_start(12);
        said.set_margin_end(12);
        card.set_valign(gtk::Align::Start);
        said.set_vexpand(true);
        bar.set_margin_top(18);
        card.append(&bar);
        card.append(&said);
        widget.add(&card);
        Rc::new(Self {
            widget,
            bar,
            said,
            watching: Cell::default(),
        })
    }

    pub fn set_fingers(&self, fingers: u8) {
        let number = if fingers == 3 { "three" } else { "four" };
        self.widget.set_description(Some(&format!(
            "Swipe left or right with {number} fingers, with this window focused. \
             The bar fills toward the next trigger. Nothing is typed."
        )));
    }

    /// Starts listening, once, on a niri that reports swipes.
    pub fn watch(self: &Rc<Self>) {
        if self.watching.replace(true) {
            return;
        }
        let (sender, receiver) = relm4::channel::<SwipeEvent>();
        Niri::from_env().watch_swipes(move |event| sender.send(event).is_ok());
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let mut swipe = Swipe::default();
            let mut ours = false;
            while let Some(event) = receiver.recv().await {
                let Some(area) = weak.upgrade() else { break };
                if let SwipeEvent::AppSwipeBegan { app_id, .. } = &event {
                    ours = app_id.as_deref() == Some(TEST_APP_ID);
                }
                if ours {
                    swipe.apply(&event);
                    area.bar.set_fraction(swipe.toward_next());
                    area.said.set_label(&told(&swipe));
                }
            }
        });
    }
}
