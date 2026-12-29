//! One bar window on one monitor, holding the modules named in the config.

mod clock;
mod launcher;
pub mod notifications;
pub mod status;
pub mod tray;
mod window_title;
mod workspaces;

// Not the whole prelude: its `BoxExt` clashes with GTK's.
use astal4::prelude::WindowExt as _;
use gtk::gdk;
use gtk::prelude::*;
use halfling_config::{Bar, Module, Position};
use halfling_niri::{Niri, OutputState};
use halfling_services::{audio, battery, bluetooth, brightness, network, power_profile};
use relm4::{ComponentParts, ComponentSender, SimpleComponent};

use crate::app::Msg;

const NAMESPACE: &str = "halfling-bar";

/// The kinds of state a module can ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Topic {
    Niri,
    Audio,
    Network,
    Bluetooth,
    Battery,
    PowerProfile,
    Brightness,
    Notifications,
}

/// New state of one topic.
#[derive(Debug, Clone)]
pub enum Update {
    /// Of this bar's output.
    Niri(OutputState),
    Audio(audio::State),
    Network(network::State),
    Bluetooth(bluetooth::State),
    Battery(battery::State),
    PowerProfile(power_profile::State),
    Brightness(brightness::State),
    Notifications(notifications::Indicator),
}

impl Update {
    pub fn topic(&self) -> Topic {
        match self {
            Self::Niri(_) => Topic::Niri,
            Self::Audio(_) => Topic::Audio,
            Self::Network(_) => Topic::Network,
            Self::Bluetooth(_) => Topic::Bluetooth,
            Self::Battery(_) => Topic::Battery,
            Self::PowerProfile(_) => Topic::PowerProfile,
            Self::Brightness(_) => Topic::Brightness,
            Self::Notifications(_) => Topic::Notifications,
        }
    }
}

/// What a module is given when it is built.
pub struct Context<'a> {
    pub config: &'a Bar,
    pub niri: &'a Niri,
    /// For modules that act on something the shell owns.
    pub shell: &'a relm4::Sender<Msg>,
}

impl Context<'_> {
    pub fn orientation(&self) -> gtk::Orientation {
        if self.config.position.is_vertical() {
            gtk::Orientation::Vertical
        } else {
            gtk::Orientation::Horizontal
        }
    }
}

/// One thing on the bar. Dropping it must stop whatever it started.
pub trait BarModule {
    fn widget(&self) -> gtk::Widget;

    /// What [`Self::update`] is to be called with.
    fn topics(&self) -> &'static [Topic] {
        &[]
    }

    /// Something in one of those topics changed.
    fn update(&mut self, _update: &Update) {}
}

/// Gives a module an update if it asked for that topic.
fn deliver(module: &mut dyn BarModule, update: &Update) {
    if module.topics().contains(&update.topic()) {
        module.update(update);
    }
}

/// `None` if the module has nothing to show on this kind of bar.
fn create(module: Module, context: &Context) -> Option<Box<dyn BarModule>> {
    Some(match module {
        Module::Workspaces => Box::new(workspaces::Workspaces::new(context)),
        Module::WindowTitle if context.config.position.is_vertical() => return None,
        Module::WindowTitle => Box::new(window_title::WindowTitle::new()),
        Module::Clock => Box::new(clock::Clock::new(context)),
        Module::Status => Box::new(status::Status::new(context)),
        Module::Tray => Box::new(tray::Tray::new(context)),
        Module::Notifications => Box::new(notifications::Notifications::new(context)),
        Module::Launcher => Box::new(launcher::Launcher::new(context)),
    })
}

pub struct BarInit {
    pub monitor: gdk::Monitor,
    pub config: Bar,
    pub niri: Niri,
    pub shell: relm4::Sender<Msg>,
    /// The present state of every topic.
    pub current: Vec<Update>,
}

pub struct BarWindow {
    modules: Vec<Box<dyn BarModule>>,
}

impl SimpleComponent for BarWindow {
    type Init = BarInit;
    type Input = Update;
    type Output = ();
    type Root = astal4::Window;
    type Widgets = ();

    fn init_root() -> Self::Root {
        let window = astal4::Window::builder().namespace(NAMESPACE).build();
        // Added, not set, to keep the `background` class the theme styles.
        window.add_css_class("halfling-bar");
        // For screen readers: the window itself is otherwise unnamed.
        window.set_title(Some("halfling bar"));
        window.update_property(&[gtk::accessible::Property::Label("halfling bar")]);
        window
    }

    fn init(
        init: Self::Init,
        root: Self::Root,
        _sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let context = Context {
            config: &init.config,
            niri: &init.niri,
            shell: &init.shell,
        };
        let position = init.config.position;
        let orientation = context.orientation();

        let mut modules = Vec::new();
        let mut section = |list: &[Module]| {
            let spacing = 12;
            let section = gtk::Box::new(orientation, spacing);
            for &module in list {
                if let Some(mut module) = create(module, &context) {
                    for update in &init.current {
                        deliver(module.as_mut(), update);
                    }
                    section.append(&module.widget());
                    modules.push(module);
                }
            }
            section
        };
        let content = gtk::CenterBox::new();
        content.set_orientation(orientation);
        content.set_start_widget(Some(&section(&init.config.start)));
        let center = section(&init.config.center);
        center.add_css_class("center");
        content.set_center_widget(Some(&center));
        content.set_end_widget(Some(&section(&init.config.end)));
        content.add_css_class("content");

        let size = i32::try_from(init.config.size).unwrap_or(i32::MAX);
        if position.is_vertical() {
            content.add_css_class("vertical");
            content.set_width_request(size);
        } else {
            content.add_css_class("horizontal");
            content.set_height_request(size);
        }
        root.set_child(Some(&content));

        use astal4::WindowAnchor as Anchor;
        root.set_gdkmonitor(&init.monitor);
        root.set_anchor(match position {
            Position::Top => Anchor::TOP | Anchor::LEFT | Anchor::RIGHT,
            Position::Bottom => Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
            Position::Left => Anchor::LEFT | Anchor::TOP | Anchor::BOTTOM,
            Position::Right => Anchor::RIGHT | Anchor::TOP | Anchor::BOTTOM,
        });
        root.set_exclusivity(astal4::Exclusivity::Exclusive);
        root.set_application(Some(&relm4::main_application()));
        root.present();

        ComponentParts {
            model: BarWindow { modules },
            widgets: (),
        }
    }

    fn update(&mut self, update: Update, _sender: ComponentSender<Self>) {
        for module in &mut self.modules {
            deliver(module.as_mut(), &update);
        }
    }
}
