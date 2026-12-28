//! One bar window on one monitor, holding the modules named in the config.

mod clock;
mod window_title;
mod workspaces;

// Not the whole prelude: its `BoxExt` clashes with GTK's.
use astal4::prelude::WindowExt as _;
use gtk::gdk;
use gtk::prelude::*;
use halfling_config::{Bar, Module, Position};
use halfling_niri::{Niri, OutputState};
use relm4::{ComponentParts, ComponentSender, SimpleComponent};

const NAMESPACE: &str = "halfling-bar";

/// What a module is given when it is built.
pub struct Context<'a> {
    pub config: &'a Bar,
    pub niri: &'a Niri,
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

    /// Niri state for this bar's output changed.
    fn update(&mut self, _state: &OutputState) {}
}

/// `None` if the module has nothing to show on this kind of bar.
fn create(module: Module, context: &Context) -> Option<Box<dyn BarModule>> {
    Some(match module {
        Module::Workspaces => Box::new(workspaces::Workspaces::new(context)),
        Module::WindowTitle if context.config.position.is_vertical() => return None,
        Module::WindowTitle => Box::new(window_title::WindowTitle::new()),
        Module::Clock => Box::new(clock::Clock::new(context)),
    })
}

pub struct BarInit {
    pub monitor: gdk::Monitor,
    pub config: Bar,
    pub niri: Niri,
    pub state: OutputState,
}

pub struct BarWindow {
    modules: Vec<Box<dyn BarModule>>,
}

impl SimpleComponent for BarWindow {
    type Init = BarInit;
    type Input = OutputState;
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
        };
        let position = init.config.position;
        let orientation = context.orientation();

        let mut modules = Vec::new();
        let mut section = |list: &[Module]| {
            let spacing = 12;
            let section = gtk::Box::new(orientation, spacing);
            for &module in list {
                if let Some(mut module) = create(module, &context) {
                    module.update(&init.state);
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

    fn update(&mut self, state: OutputState, _sender: ComponentSender<Self>) {
        for module in &mut self.modules {
            module.update(&state);
        }
    }
}
