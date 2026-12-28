//! GNOME-like workspace dots; the visible workspace is a pill.

use gtk::accessible::Property;
use gtk::prelude::*;
use halfling_niri::{Niri, Workspace};

use super::{BarModule, Context, Topic, Update};

pub struct Workspaces {
    container: gtk::Box,
    niri: Niri,
    /// By workspace id, in display order.
    buttons: Vec<(u64, gtk::Button)>,
}

impl Workspaces {
    pub fn new(context: &Context) -> Self {
        let container = gtk::Box::new(context.orientation(), 0);
        container.add_css_class("workspaces");
        container.set_halign(gtk::Align::Center);
        container.set_valign(gtk::Align::Center);
        Self {
            container,
            niri: context.niri.clone(),
            buttons: Vec::new(),
        }
    }

    fn button(&self, id: u64) -> gtk::Button {
        let dot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        dot.add_css_class("dot");
        dot.set_halign(gtk::Align::Center);
        dot.set_valign(gtk::Align::Center);

        let button = gtk::Button::new();
        button.set_child(Some(&dot));
        button.add_css_class("workspace");
        let niri = self.niri.clone();
        button.connect_clicked(move |_| niri.focus_workspace(id));
        button
    }
}

impl BarModule for Workspaces {
    fn widget(&self) -> gtk::Widget {
        self.container.clone().upcast()
    }

    fn topics(&self) -> &'static [Topic] {
        &[Topic::Niri]
    }

    fn update(&mut self, update: &Update) {
        let Update::Niri(state) = update else { return };
        // Rebuild only when the set changes, to keep hover and tooltips.
        let same = self
            .buttons
            .iter()
            .map(|(id, _)| *id)
            .eq(state.workspaces.iter().map(|ws| ws.id));
        if !same {
            for (_, button) in &self.buttons {
                self.container.remove(button);
            }
            self.buttons = state
                .workspaces
                .iter()
                .map(|ws| (ws.id, self.button(ws.id)))
                .collect();
            for (_, button) in &self.buttons {
                self.container.append(button);
            }
        }

        for ((_, button), ws) in self.buttons.iter().zip(&state.workspaces) {
            set_class(button, "active", ws.active);
            set_class(button, "urgent", ws.urgent);
            let label = label(ws);
            button.set_tooltip_text(Some(&label.short));
            button.update_property(&[Property::Label(&label.spoken)]);
        }
    }
}

struct Label {
    /// The tooltip: the name, or else the index.
    short: String,
    /// For screen readers.
    spoken: String,
}

fn label(ws: &Workspace) -> Label {
    let short = ws.name.clone().unwrap_or_else(|| ws.index.to_string());
    let current = if ws.active { ", current" } else { "" };
    Label {
        spoken: format!("Workspace {short}{current}"),
        short,
    }
}

fn set_class(widget: &impl IsA<gtk::Widget>, class: &str, on: bool) {
    if on {
        widget.add_css_class(class);
    } else {
        widget.remove_css_class(class);
    }
}
