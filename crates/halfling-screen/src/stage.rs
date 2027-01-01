//! The clock and what is under it. At rest the clock is alone, large, in the
//! middle of the screen; opened, it shrinks to its place above the rest.

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{glib, graphene, gsk};

use crate::Clock;

/// How much larger the clock is at rest.
const LARGE: f64 = 1.5;
/// Between the clock and what is under it.
const GAP: i32 = 6;
/// Kept free above the clock and under the login. The corner's row is at the
/// top, beside the clock and not over it.
const ABOVE: i32 = 24;
const UNDER: i32 = 24;
const MILLISECONDS: u32 = 450;

/// Where the clock is drawn: its left and top, and its scale.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Place {
    x: f64,
    y: f64,
    scale: f64,
}

/// The clock's place `progress` of the way from rest to open. `size` is its own
/// size, `open_y` its top when open, and `screen` what can be seen.
fn place(size: (i32, i32), open_y: i32, width: i32, screen: i32, progress: f64) -> Place {
    let (w, h) = (f64::from(size.0.max(1)), f64::from(size.1.max(1)));
    let (width, screen) = (f64::from(width), f64::from(screen));
    let large = LARGE.min(width / w).min(screen / h).max(1.0);
    let scale = large + (1.0 - large) * progress;
    let middle = (screen - h * large) / 2.0;
    Place {
        x: (width - w * scale) / 2.0,
        y: middle + (f64::from(open_y) - middle) * progress,
        scale,
    }
}

/// Where a clock of `size` is on a screen of `screen` logical pixels, and how
/// high what is under it gets, given the height it would like: the left, top,
/// width and height of the clock at rest and open, and the top of the rest.
/// For drawing and checking the screens without a display.
pub fn arrangement(size: (i32, i32), below: i32, screen: (i32, i32)) -> Arrangement {
    let (width, height) = screen;
    let room = height - ABOVE - UNDER - GAP - size.1;
    let top = ABOVE + (room - below.min(room)).max(0) / 2;
    let rect = |progress| {
        let at = place(size, top, width, height, progress);
        (
            at.x,
            at.y,
            f64::from(size.0) * at.scale,
            f64::from(size.1) * at.scale,
        )
    };
    Arrangement {
        rest: rect(0.0),
        open: rect(1.0),
        below: top + size.1 + GAP,
    }
}

/// See [`arrangement`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Arrangement {
    pub rest: (f64, f64, f64, f64),
    pub open: (f64, f64, f64, f64),
    pub below: i32,
}

/// How much of what is under the clock shows: it waits for the clock to be
/// mostly out of its way.
fn shown(progress: f64) -> f64 {
    ((progress - 0.4) / 0.6).clamp(0.0, 1.0)
}

mod imp {
    use std::cell::{Cell, OnceCell};

    use super::*;

    #[derive(Default)]
    pub struct Stage {
        pub clock: OnceCell<gtk::Widget>,
        pub below: OnceCell<gtk::Widget>,
        pub open: Cell<bool>,
        pub progress: Cell<f64>,
        pub motion: OnceCell<adw::TimedAnimation>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Stage {
        const NAME: &'static str = "HalflingStage";
        type Type = super::Stage;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Stage {
        fn dispose(&self) {
            for child in [self.clock.get(), self.below.get()].into_iter().flatten() {
                child.unparent();
            }
        }
    }

    impl Stage {
        fn children(&self) -> Option<(&gtk::Widget, &gtk::Widget)> {
            Some((self.clock.get()?, self.below.get()?))
        }

        /// The least and natural height of what is under the clock.
        fn below(&self, below: &gtk::Widget, width: i32) -> (i32, i32, i32) {
            let (least, natural, _, _) = below.measure(gtk::Orientation::Horizontal, -1);
            let width = if width < 0 {
                natural
            } else {
                natural.min(width).max(least)
            };
            let (least, natural, _, _) = below.measure(gtk::Orientation::Vertical, width);
            (width, least, natural)
        }
    }

    impl WidgetImpl for Stage {
        fn map(&self) {
            self.obj().show_scrollbar();
            self.parent_map();
        }

        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let Some((clock, below)) = self.children() else {
                return (0, 0, -1, -1);
            };
            let (clock_least, clock_natural, _, _) = clock.measure(orientation, -1);
            if orientation == gtk::Orientation::Horizontal {
                let (least, natural, _, _) = below.measure(orientation, -1);
                return (least.max(clock_least), natural.max(clock_natural), -1, -1);
            }
            let (_, least, natural) = self.below(below, for_size);
            let fixed = clock_natural + ABOVE + GAP + UNDER;
            (fixed + least, fixed + natural, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let Some((clock, below)) = self.children() else {
                return;
            };
            let (_, natural) = clock.preferred_size();
            let (clock_width, clock_height) = (natural.width(), natural.height());
            let (below_width, least, natural) = self.below(below, width);
            let room = height - ABOVE - UNDER - GAP - clock_height;
            let below_height = natural.min(room).max(least);
            let top = ABOVE + (room - below_height).max(0) / 2;

            // On a low screen this is taller than what shows of it.
            let screen = self
                .obj()
                .parent()
                .map(|parent| parent.height())
                .filter(|&seen| seen > 0)
                .map_or(height, |seen| seen.min(height));
            let at = place(
                (clock_width, clock_height),
                top,
                width,
                screen,
                self.progress.get(),
            );
            let transform = gsk::Transform::new()
                .translate(&graphene::Point::new(at.x as f32, at.y as f32))
                .scale(at.scale as f32, at.scale as f32);
            clock.allocate(clock_width, clock_height, -1, Some(transform));
            let transform = gsk::Transform::new().translate(&graphene::Point::new(
                ((width - below_width) / 2) as f32,
                (top + clock_height + GAP) as f32,
            ));
            below.allocate(below_width, below_height, -1, Some(transform));
        }
    }
}

glib::wrapper! {
    pub struct Stage(ObjectSubclass<imp::Stage>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Stage {
    /// At rest. `below` can take the keyboard all the time, but not the pointer
    /// until it shows.
    pub fn new(clock: &Clock, below: &impl IsA<gtk::Widget>) -> Self {
        let stage: Self = glib::Object::new();
        let both = gtk::Box::new(gtk::Orientation::Vertical, 6);
        both.append(&clock.date);
        both.append(&clock.time);
        both.set_can_target(false);
        both.set_parent(&stage);
        below.set_parent(&stage);
        let imp = stage.imp();
        let _ = imp.clock.set(both.upcast());
        let _ = imp.below.set(below.clone().upcast());

        let weak = stage.downgrade();
        let target = adw::CallbackAnimationTarget::new(move |progress| {
            if let Some(stage) = weak.upgrade() {
                stage.set_progress(progress);
            }
        });
        let motion = adw::TimedAnimation::new(&stage, 0.0, 1.0, MILLISECONDS, target);
        motion.set_easing(adw::Easing::EaseInOutCubic);
        let _ = imp.motion.set(motion);
        below.set_can_target(false);
        stage.set_progress(0.0);
        stage
    }

    fn set_progress(&self, progress: f64) {
        let imp = self.imp();
        imp.progress.set(progress);
        if let Some(below) = imp.below.get() {
            below.set_opacity(shown(progress));
        }
        self.queue_allocate();
    }

    /// On a low screen the whole scrolls, but the clock alone has no need to.
    fn show_scrollbar(&self) {
        let Some(page) = self
            .ancestor(gtk::ScrolledWindow::static_type())
            .and_downcast::<gtk::ScrolledWindow>()
        else {
            return;
        };
        if self.is_open() {
            page.set_vscrollbar_policy(gtk::PolicyType::Automatic);
        } else {
            page.set_vscrollbar_policy(gtk::PolicyType::External);
            page.vadjustment().set_value(0.0);
        }
    }

    pub fn is_open(&self) -> bool {
        self.imp().open.get()
    }

    /// Moves the clock out of the way of the rest, or back. From where it is,
    /// if it is moving; at once, where animations are off.
    pub fn set_open(&self, open: bool) {
        let imp = self.imp();
        if imp.open.replace(open) == open {
            return;
        }
        if let Some(below) = imp.below.get() {
            below.set_can_target(open);
        }
        self.show_scrollbar();
        if let Some(motion) = imp.motion.get() {
            motion.pause();
            motion.set_value_from(imp.progress.get());
            motion.set_value_to(if open { 1.0 } else { 0.0 });
            motion.play();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clock_rests_large_in_the_middle_and_opens_to_its_place() {
        let rest = place((240, 150), 24, 640, 400, 0.0);
        assert_eq!(rest.scale, 1.5);
        assert_eq!((rest.x, rest.y), (140.0, 87.5));
        let open = place((240, 150), 24, 640, 400, 1.0);
        assert_eq!((open.x, open.y, open.scale), (200.0, 24.0, 1.0));
        // Stays in the middle from side to side.
        let between = place((240, 150), 24, 640, 400, 0.5);
        assert_eq!(between.x + 240.0 * between.scale / 2.0, 320.0);
    }

    #[test]
    fn a_small_screen_gets_the_clock_it_has_room_for() {
        assert_eq!(place((240, 150), 24, 300, 800, 0.0).scale, 1.25);
        assert_eq!(place((240, 150), 24, 200, 100, 0.0).scale, 1.0);
    }

    #[test]
    fn what_is_under_the_clock_waits_for_it_to_leave() {
        assert_eq!((shown(0.0), shown(0.4), shown(1.0)), (0.0, 0.0, 1.0));
    }
}
