//! Choosing the region to record: niri's picker only takes screenshots. A
//! surface over the whole output, dimmed but for the rectangle, which is
//! dragged anew, moved, or pulled by its edges and corners, and then confirmed
//! with a button. Arrows move it and Shift with arrows resizes it.
//!
//! Made for a touchpad first: the handles reach well beyond what is drawn and
//! nothing needs a key.

use std::cell::Cell;
use std::rc::Rc;

use gtk::accessible::Property;
use gtk::prelude::*;
use gtk::{cairo, gdk, glib};

use super::region::{self, Bounds, Grip, Rect};
use crate::app::Msg;
use crate::app::RecordMsg;
use crate::layer::{self, KeyboardMode, Layer, Zone};

const NAMESPACE: &str = "halfling-capture-selector";
/// How near an edge a press takes hold of it.
const REACH: i32 = 24;
/// What a press of an arrow moves; with Control, one.
const STEP: i32 = 10;
/// Room the buttons need at the bottom or top.
const BAR_ROOM: i32 = 110;

struct View {
    shell: relm4::Sender<Msg>,
    window: gtk::Window,
    area: gtk::DrawingArea,
    bar: gtk::Box,
    size: gtk::Label,
    confirm: gtk::Button,
    cancel: gtk::Button,
    rect: Cell<Rect>,
    bounds: Cell<Bounds>,
    scale: Cell<f64>,
    /// The output's corner among all outputs.
    origin: Cell<(i32, i32)>,
    /// The rectangle and the hold when the drag began.
    held: Cell<Option<(Rect, Grip)>>,
}

impl View {
    fn send(&self, message: RecordMsg) {
        // Fails only during shutdown.
        let _ = self.shell.send(Msg::Record(Box::new(message)));
    }

    fn set(&self, rect: Rect) {
        self.rect.set(rect);
        let snapped = region::snap(rect, self.scale.get(), self.bounds.get());
        let (width, height) = region::physical(snapped, self.scale.get());
        self.size.set_label(&format!("{width} × {height}"));
        self.area.update_property(&[Property::Label(&format!(
            "Selection: {width} by {height} pixels, {} from the left and {} from the top",
            rect.x, rect.y
        ))]);
        // Out of the selection's way if there is room elsewhere.
        let height = self.bounds.get().height;
        let low = rect.y + rect.height > height - BAR_ROOM;
        self.bar.set_valign(if low && rect.y > BAR_ROOM {
            gtk::Align::Start
        } else {
            gtk::Align::End
        });
        self.area.queue_draw();
    }

    fn confirm(&self) {
        let rect = region::snap(self.rect.get(), self.scale.get(), self.bounds.get());
        self.send(RecordMsg::Selected(rect, self.origin.get()));
    }

    fn draw(&self, context: &cairo::Context) {
        let rect = self.rect.get();
        let (x, y) = (f64::from(rect.x), f64::from(rect.y));
        let (width, height) = (f64::from(rect.width), f64::from(rect.height));
        // Drawing fails only on a broken context.
        let _ = (|| -> Result<(), cairo::Error> {
            context.set_source_rgba(0.0, 0.0, 0.0, 0.45);
            context.paint()?;
            context.set_operator(cairo::Operator::Clear);
            context.rectangle(x, y, width, height);
            context.fill()?;
            context.set_operator(cairo::Operator::Over);
            // White within black, to be seen on anything.
            for (line, shade) in [(4.0, 0.0), (2.0, 1.0)] {
                context.set_source_rgb(shade, shade, shade);
                context.set_line_width(line);
                context.rectangle(x, y, width, height);
                context.stroke()?;
            }
            for (across, down) in [
                (0.0, 0.0),
                (0.5, 0.0),
                (1.0, 0.0),
                (0.0, 0.5),
                (1.0, 0.5),
                (0.0, 1.0),
                (0.5, 1.0),
                (1.0, 1.0),
            ] {
                context.new_sub_path();
                context.arc(
                    x + width * across,
                    y + height * down,
                    8.0,
                    0.0,
                    std::f64::consts::TAU,
                );
                context.set_source_rgb(1.0, 1.0, 1.0);
                context.fill_preserve()?;
                context.set_source_rgb(0.0, 0.0, 0.0);
                context.set_line_width(1.5);
                context.stroke()?;
            }
            Ok(())
        })();
    }
}

pub struct Selector(Rc<View>);

impl Selector {
    /// Builds it, hidden.
    pub fn new(shell: &relm4::Sender<Msg>) -> Self {
        let window = layer::window(
            NAMESPACE,
            Layer::Overlay,
            KeyboardMode::Exclusive,
            Zone::Ignore,
        );
        window.add_css_class("halfling-selector");
        window.set_title(Some("halfling region selector"));
        window.update_property(&[Property::Label("Choose the region to record")]);
        layer::anchor(&window, &layer::ALL);
        window.set_hide_on_close(true);

        let area = gtk::DrawingArea::builder()
            .accessible_role(gtk::AccessibleRole::Img)
            .hexpand(true)
            .vexpand(true)
            .build();
        area.set_cursor_from_name(Some("crosshair"));

        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        bar.add_css_class("capture-bar");
        bar.set_halign(gtk::Align::Center);
        bar.set_margin_top(16);
        bar.set_margin_bottom(16);
        let size = gtk::Label::builder()
            .accessible_role(gtk::AccessibleRole::Status)
            .build();
        size.add_css_class("numeric");
        size.set_width_chars(12);
        let cancel = gtk::Button::with_label("Cancel");
        let confirm = gtk::Button::with_label("Record");
        confirm.add_css_class("suggested-action");
        confirm.update_property(&[Property::Label("Record this region")]);
        bar.append(&size);
        bar.append(&cancel);
        bar.append(&confirm);

        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&area));
        overlay.add_overlay(&bar);
        window.set_child(Some(&overlay));
        window.set_application(Some(&relm4::main_application()));

        let view = Rc::new(View {
            shell: shell.clone(),
            window,
            area,
            bar,
            size,
            confirm,
            cancel,
            rect: Cell::default(),
            bounds: Cell::new(Bounds {
                width: 1,
                height: 1,
            }),
            scale: Cell::new(1.0),
            origin: Cell::default(),
            held: Cell::default(),
        });

        let weak = Rc::downgrade(&view);
        view.area.set_draw_func(move |_, context, _, _| {
            if let Some(view) = weak.upgrade() {
                view.draw(context);
            }
        });
        let weak = Rc::downgrade(&view);
        view.confirm.connect_clicked(move |_| {
            if let Some(view) = weak.upgrade() {
                view.confirm();
            }
        });
        let weak = Rc::downgrade(&view);
        view.cancel.connect_clicked(move |_| {
            if let Some(view) = weak.upgrade() {
                view.send(RecordMsg::Cancel);
            }
        });

        let drag = gtk::GestureDrag::new();
        let weak = Rc::downgrade(&view);
        drag.connect_drag_begin(move |_, x, y| {
            if let Some(view) = weak.upgrade() {
                let rect = view.rect.get();
                let grip = region::hit(rect, x as i32, y as i32, REACH);
                view.held.set(Some((rect, grip)));
            }
        });
        let weak = Rc::downgrade(&view);
        drag.connect_drag_update(move |_, dx, dy| {
            if let Some(view) = weak.upgrade()
                && let Some((start, grip)) = view.held.get()
            {
                // A click's wobble does not throw the rectangle away.
                if matches!(grip, Grip::New(..)) && dx.abs() < 6.0 && dy.abs() < 6.0 {
                    return;
                }
                view.set(region::drag(
                    start,
                    grip,
                    dx.round() as i32,
                    dy.round() as i32,
                    view.bounds.get(),
                ));
            }
        });
        view.area.add_controller(drag);

        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&view);
        keys.connect_key_pressed(move |_, key, _, modifiers| {
            let Some(view) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let step = if modifiers.contains(gdk::ModifierType::CONTROL_MASK) {
                1
            } else {
                STEP
            };
            let (dx, dy) = match key {
                gdk::Key::Left => (-step, 0),
                gdk::Key::Right => (step, 0),
                gdk::Key::Up => (0, -step),
                gdk::Key::Down => (0, step),
                gdk::Key::Escape => {
                    view.send(RecordMsg::Cancel);
                    return glib::Propagation::Stop;
                }
                // A focused button presses itself.
                gdk::Key::Return | gdk::Key::KP_Enter
                    if !view.confirm.has_focus() && !view.cancel.has_focus() =>
                {
                    view.confirm();
                    return glib::Propagation::Stop;
                }
                _ => return glib::Propagation::Proceed,
            };
            let (rect, bounds) = (view.rect.get(), view.bounds.get());
            view.set(if modifiers.contains(gdk::ModifierType::SHIFT_MASK) {
                region::resize_by(rect, dx, dy, bounds)
            } else {
                region::move_by(rect, dx, dy, bounds)
            });
            glib::Propagation::Stop
        });
        view.window.add_controller(keys);

        Self(view)
    }

    pub fn visible(&self) -> bool {
        self.0.window.is_visible()
    }

    /// Covers `monitor`, with half of it chosen.
    pub fn open(&self, monitor: &gdk::Monitor) {
        let view = &self.0;
        let geometry = monitor.geometry();
        let bounds = Bounds {
            width: geometry.width(),
            height: geometry.height(),
        };
        view.bounds.set(bounds);
        view.scale.set(monitor.scale());
        view.origin.set((geometry.x(), geometry.y()));
        view.held.set(None);
        layer::place_on(&view.window, monitor);
        view.set(region::initial(bounds));
        view.window.present();
        view.confirm.grab_focus();
    }

    pub fn hide(&self) {
        self.0.window.set_visible(false);
    }
}
