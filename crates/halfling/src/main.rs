use gtk::prelude::*;
use relm4::{ComponentParts, ComponentSender, RelmApp, SimpleComponent};

const APP_ID: &str = "dev.halfling.Shell";

const CSS: &str = r#"
.halfling-bar {
    font-family: "IBM Plex Sans";
    padding: 6px;
}
"#;

/// The top bar. For now it only shows the name.
struct Bar;

impl SimpleComponent for Bar {
    type Init = ();
    type Input = ();
    type Output = ();
    type Root = astal4::Window;
    type Widgets = ();

    fn init_root() -> Self::Root {
        astal4::Window::builder()
            .namespace("halfling")
            .anchor(
                astal4::WindowAnchor::TOP
                    | astal4::WindowAnchor::LEFT
                    | astal4::WindowAnchor::RIGHT,
            )
            .exclusivity(astal4::Exclusivity::Exclusive)
            .build()
    }

    fn init(
        _init: Self::Init,
        root: Self::Root,
        _sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let label = gtk::Label::new(Some("halfling"));
        label.add_css_class("halfling-bar");
        root.set_child(Some(&label));

        ComponentParts {
            model: Bar,
            widgets: (),
        }
    }
}

fn main() {
    // relm4 creates an adw::Application, which also initializes libadwaita.
    let app = RelmApp::new(APP_ID);
    relm4::set_global_css(CSS);
    app.run::<Bar>(());
}
