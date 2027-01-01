//! What is playing, and the buttons for it.

use std::cell::RefCell;

use gtk::accessible::Property;
use gtk::prelude::*;
use halfling_services::media::{Control, Player, State};

use super::{MediaMsg, TARGET};
use crate::app::Msg;
use crate::notifications::picture::{self, Files};

const COVER: i32 = 64;
const UNKNOWN: &str = "audio-x-generic-symbolic";

pub struct MediaCard {
    pub root: gtk::Stack,
    /// Holds the picture, a new widget for each, so that one still being read
    /// cannot take the place of a later one.
    cover: gtk::Box,
    title: gtk::Label,
    artist: gtk::Label,
    from: gtk::Label,
    previous: gtk::Button,
    toggle: gtk::Button,
    next: gtk::Button,
    other: gtk::Button,
    shown: RefCell<Option<Player>>,
}

fn button(icon: &str, name: &str, message: MediaMsg, shell: &relm4::Sender<Msg>) -> gtk::Button {
    let button = gtk::Button::new();
    button.add_css_class("circular");
    button.add_css_class("flat");
    button.set_size_request(TARGET, TARGET);
    dress(&button, icon, name);
    let shell = shell.clone();
    button.connect_clicked(move |_| {
        // Fails only during shutdown.
        let _ = shell.send(Msg::Media(message));
    });
    button
}

fn dress(button: &gtk::Button, icon: &str, name: &str) {
    button.set_icon_name(icon);
    button.set_tooltip_text(Some(name));
    button.update_property(&[Property::Label(name)]);
}

fn line(class: Option<&str>) -> gtk::Label {
    let label = gtk::Label::new(None);
    label.set_xalign(0.0);
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    label.set_max_width_chars(20);
    if let Some(class) = class {
        label.add_css_class(class);
    }
    label
}

impl MediaCard {
    pub fn new(shell: &relm4::Sender<Msg>) -> Self {
        let root = gtk::Stack::new();
        root.add_css_class("card");
        root.add_css_class("cp-media");
        root.update_property(&[Property::Label("Media")]);

        let nothing = gtk::Box::new(gtk::Orientation::Vertical, 8);
        nothing.set_valign(gtk::Align::Center);
        nothing.add_css_class("dim-label");
        let note = gtk::Image::from_icon_name(UNKNOWN);
        note.set_pixel_size(32);
        nothing.append(&note);
        nothing.append(&gtk::Label::new(Some("Nothing Playing")));
        root.add_named(&nothing, Some("nothing"));

        let playing = gtk::Box::new(gtk::Orientation::Vertical, 4);
        let about = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let cover = gtk::Box::new(gtk::Orientation::Vertical, 0);
        cover.set_size_request(COVER, COVER);
        cover.set_valign(gtk::Align::Center);
        // Not what the picture in it asks for.
        cover.set_hexpand(false);
        cover.set_overflow(gtk::Overflow::Hidden);
        cover.add_css_class("cp-cover");
        about.append(&cover);
        let words = gtk::Box::new(gtk::Orientation::Vertical, 2);
        words.set_valign(gtk::Align::Center);
        words.set_hexpand(true);
        let (title, artist) = (line(Some("heading")), line(None));
        let from = line(Some("caption"));
        from.add_css_class("dim-label");
        for label in [&title, &artist, &from] {
            words.append(label);
        }
        about.append(&words);
        playing.append(&about);

        let make = |icon, name, message| button(icon, name, message, shell);
        let previous = make(
            "media-skip-backward-symbolic",
            "Previous track",
            MediaMsg::Control(Control::Previous),
        );
        let toggle = make(
            "media-playback-start-symbolic",
            "Play",
            MediaMsg::Control(Control::PlayPause),
        );
        let next = make(
            "media-skip-forward-symbolic",
            "Next track",
            MediaMsg::Control(Control::Next),
        );
        let other = make("go-next-symbolic", "Next player", MediaMsg::NextPlayer);
        let middle = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        for button in [&previous, &toggle, &next] {
            middle.append(button);
        }
        let controls = gtk::CenterBox::new();
        controls.set_center_widget(Some(&middle));
        controls.set_end_widget(Some(&other));
        playing.append(&controls);
        root.add_named(&playing, Some("playing"));
        root.set_visible_child_name("nothing");
        Self {
            root,
            cover,
            title,
            artist,
            from,
            previous,
            toggle,
            next,
            other,
            shown: RefCell::default(),
        }
    }

    pub fn show(&self, state: &State) {
        let player = state.current();
        self.other.set_visible(state.players.len() > 1);
        if self.shown.borrow().as_ref() == player {
            return;
        }
        let before = self.shown.replace(player.cloned());
        let Some(player) = player else {
            self.root.set_visible_child_name("nothing");
            return;
        };
        self.title.set_text(if player.title.is_empty() {
            "Unknown title"
        } else {
            &player.title
        });
        self.artist.set_text(&player.artist);
        self.artist.set_visible(!player.artist.is_empty());
        self.from.set_text(&player.identity);
        // Some players write each cover to the same file.
        let same = before.is_some_and(|old| {
            (&old.name, &old.title, &old.cover) == (&player.name, &player.title, &player.cover)
        });
        if !same {
            self.show_cover(player);
        }
        let (icon, name) = if player.playing {
            ("media-playback-pause-symbolic", "Pause")
        } else {
            ("media-playback-start-symbolic", "Play")
        };
        dress(&self.toggle, icon, name);
        self.toggle.set_sensitive(player.can_toggle);
        self.previous.set_sensitive(player.can_go_previous);
        self.next.set_sensitive(player.can_go_next);
        self.root.set_visible_child_name("playing");
    }

    /// The cover, or the player's own icon.
    fn show_cover(&self, player: &Player) {
        while let Some(old) = self.cover.first_child() {
            self.cover.remove(&old);
        }
        let image = gtk::Image::new();
        image.set_hexpand(true);
        image.set_vexpand(true);
        self.cover.append(&image);
        let cover = player.cover.as_ref().and_then(|path| path.to_str());
        if let Some(path) = cover {
            image.set_pixel_size(COVER);
            Files::default().show(&image, path, Some(UNKNOWN));
            return;
        }
        image.set_pixel_size(COVER / 2);
        let entry = player.desktop_entry.as_deref();
        if !entry.is_some_and(|entry| picture::show_application(&image, entry)) {
            image.set_icon_name(Some(UNKNOWN));
        }
    }
}
