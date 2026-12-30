//! The widget that moves the terminal: one child, always allocated at its full
//! size, drawn translated or faded.
//!
//! While in motion the child is not drawn at all. A picture of it, taken once
//! as a texture on the GPU, is what moves, so a frame of the slide is one quad
//! however much text there is and however fast it arrives.

use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, graphene};

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum View {
    /// Nothing that can be seen. Not nothing at all: GTK then gives the
    /// surface no buffer, and it is neither there for niri nor gets the keyboard.
    #[default]
    Nothing,
    /// The child itself.
    Live,
    /// This much of it, from the top edge down.
    Slid(f64),
    Faded(f64),
}

mod imp {
    use std::cell::{Cell, RefCell};

    use super::*;

    #[derive(Default)]
    pub struct Slider {
        pub view: Cell<View>,
        /// Laid out and painted since last asked.
        pub drawn: Cell<bool>,
        pub child: RefCell<Option<gtk::Widget>>,
        /// The picture, and the size it covers in logical pixels.
        pub frozen: RefCell<Option<(gdk::Texture, f32, f32)>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Slider {
        const NAME: &'static str = "HalflingTerminalSlider";
        type Type = super::Slider;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Slider {
        fn dispose(&self) {
            if let Some(child) = self.child.take() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for Slider {
        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            // The surface's size is decided outside; the grid's own wishes
            // are not to widen it.
            let minimum = self
                .child
                .borrow()
                .as_ref()
                .map_or(0, |child| child.measure(orientation, for_size).0);
            (minimum, minimum, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            if let Some(child) = self.child.borrow().as_ref() {
                child.allocate(width, height, baseline, None);
            }
            // The picture is of another size now.
            let stale = self.frozen.borrow().as_ref().is_some_and(|(_, w, h)| {
                (*w as i32 - width).abs() > 1 || (*h as i32 - height).abs() > 1
            });
            if stale {
                self.frozen.replace(None);
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            self.drawn.set(true);
            let widget = self.obj();
            let Some(child) = self.child.borrow().clone() else {
                return;
            };
            let (width, height) = (widget.width() as f32, widget.height() as f32);
            let (position, alpha) = match self.view.get() {
                View::Nothing => {
                    return snapshot.append_color(
                        &gdk::RGBA::new(0.0, 0.0, 0.0, 1.0 / 255.0),
                        &graphene::Rect::new(0.0, 0.0, 1.0, 1.0),
                    );
                }
                View::Live => return widget.snapshot_child(&child, snapshot),
                View::Slid(position) => (position, 1.0),
                View::Faded(alpha) => (1.0, alpha),
            };
            // On whole device pixels, or moving text blurs.
            let scale = widget.scale();
            let offset = (f64::from(height) * (position - 1.0) * scale).round() / scale;
            snapshot.push_clip(&graphene::Rect::new(0.0, 0.0, width, height));
            snapshot.push_opacity(alpha);
            snapshot.save();
            snapshot.translate(&graphene::Point::new(0.0, offset as f32));
            match self.frozen.borrow().as_ref() {
                // Not a scaled texture: GTK draws those by way of a picture in
                // logical pixels, and the text would turn sharp only at rest.
                Some((texture, w, h)) => {
                    snapshot.append_texture(texture, &graphene::Rect::new(0.0, 0.0, *w, *h));
                }
                None => widget.snapshot_child(&child, snapshot),
            }
            snapshot.restore();
            snapshot.pop();
            snapshot.pop();
        }
    }
}

glib::wrapper! {
    pub struct Slider(ObjectSubclass<imp::Slider>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Slider {
    pub fn new(child: &impl IsA<gtk::Widget>) -> Self {
        let slider: Self = glib::Object::new();
        child.set_parent(&slider);
        slider.imp().child.replace(Some(child.clone().upcast()));
        slider
    }

    pub fn scale(&self) -> f64 {
        self.native()
            .and_then(|native| native.surface())
            .map_or(1.0, |surface| surface.scale())
    }

    pub fn view(&self) -> View {
        self.imp().view.get()
    }

    /// Forgets that it has been painted, and asks to be again.
    pub fn await_draw(&self) {
        self.imp().drawn.set(false);
        self.queue_draw();
    }

    pub fn drawn(&self) -> bool {
        self.imp().drawn.get()
    }

    pub fn set_view(&self, view: View) {
        if self.imp().view.replace(view) != view {
            self.queue_draw();
        }
        if view == View::Live {
            self.imp().frozen.replace(None);
        }
    }

    pub fn is_frozen(&self) -> bool {
        self.imp().frozen.borrow().is_some()
    }

    /// Drops the picture, as when what it shows has been changed. A new one
    /// is to wait until the change has been laid out and drawn.
    pub fn thaw(&self) {
        self.imp().frozen.replace(None);
        self.await_draw();
    }

    /// Takes the picture of the child as it is now. False if it cannot be
    /// drawn yet, and then the child itself is moved.
    pub fn freeze(&self) -> bool {
        let Some(child) = self.imp().child.borrow().clone() else {
            return false;
        };
        let (width, height) = (self.width(), self.height());
        let Some(renderer) = self.native().and_then(|native| native.renderer()) else {
            return false;
        };
        if width <= 1 || height <= 1 || !child.is_mapped() {
            return false;
        }
        let scale = self.scale();
        let pixels = |logical: i32| (f64::from(logical) * scale).ceil() as f32;
        let (w, h) = (pixels(width), pixels(height));
        let snapshot = gtk::Snapshot::new();
        snapshot.scale(scale as f32, scale as f32);
        self.snapshot_child(&child, &snapshot);
        let Some(node) = snapshot.to_node() else {
            return false;
        };
        let texture = renderer.render_texture(node, Some(&graphene::Rect::new(0.0, 0.0, w, h)));
        self.imp()
            .frozen
            .replace(Some((texture, w / scale as f32, h / scale as f32)));
        self.queue_draw();
        true
    }
}
