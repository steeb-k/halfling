//! The pages, one on screen at a time, with a swipe between the ones visited:
//! two fingers on a touchpad, or a drag on a touch screen, follow the pages
//! as they slide, and letting go early cancels. libadwaita's swipe tracker does
//! the gesture; this only lays the pages out.

use std::cell::{Cell, RefCell};

use adw::prelude::*;
use gtk::glib;
use gtk::subclass::prelude::*;

/// How long a step by key or button takes to slide.
const SLIDE: u32 = 250;

type Committed = Box<dyn Fn(i32)>;

mod imp {
    use super::*;
    use adw::subclass::prelude::*;

    #[derive(Default)]
    pub struct Pager {
        pub children: RefCell<Vec<(String, gtk::Widget)>>,
        pub current: RefCell<Option<String>>,
        pub back: RefCell<Option<String>>,
        pub forward: RefCell<Option<String>>,
        /// -1 shows the page back, 0 the current one, 1 the page forward.
        pub progress: Cell<f64>,
        /// A swipe or a slide is on its way, so the neighbors are shown.
        pub moving: Cell<bool>,
        pub animation: RefCell<Option<adw::TimedAnimation>>,
        pub committed: RefCell<Option<Committed>>,
        pub tracker: RefCell<Option<adw::SwipeTracker>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Pager {
        const NAME: &'static str = "HalflingPager";
        type Type = super::Pager;
        type ParentType = gtk::Widget;
        type Interfaces = (adw::Swipeable,);
    }

    impl ObjectImpl for Pager {
        fn constructed(&self) {
            self.parent_constructed();
            let pager = self.obj();
            // The page next door slides in from beyond the edge.
            pager.set_overflow(gtk::Overflow::Hidden);
            let tracker = adw::SwipeTracker::new(&*pager);
            tracker.set_allow_long_swipes(false);
            let weak = pager.downgrade();
            tracker.connect_begin_swipe({
                let weak = weak.clone();
                move |_| {
                    if let Some(pager) = weak.upgrade() {
                        pager.begin();
                    }
                }
            });
            tracker.connect_update_swipe({
                let weak = weak.clone();
                move |_, progress| {
                    if let Some(pager) = weak.upgrade() {
                        pager.set_progress(progress);
                    }
                }
            });
            tracker.connect_end_swipe(move |_, _velocity, to| {
                if let Some(pager) = weak.upgrade() {
                    pager.settle(to);
                }
            });
            self.tracker.replace(Some(tracker));
        }

        fn dispose(&self) {
            for (_, child) in self.children.take() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for Pager {
        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let (mut minimum, mut natural) = (0, 0);
            for (_, child) in self.children.borrow().iter() {
                if child.is_visible() {
                    let (min, nat, _, _) = child.measure(orientation, for_size);
                    minimum = minimum.max(min);
                    natural = natural.max(nat);
                }
            }
            (minimum, natural, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            let progress = self.progress.get();
            let current = self.current.borrow();
            let back = self.back.borrow();
            let forward = self.forward.borrow();
            for (name, child) in self.children.borrow().iter() {
                if !child.is_visible() {
                    continue;
                }
                let place = if Some(name) == current.as_ref() {
                    -progress
                } else if Some(name) == back.as_ref() {
                    -1.0 - progress
                } else if Some(name) == forward.as_ref() {
                    1.0 - progress
                } else {
                    continue;
                };
                let at = gtk::graphene::Point::new((place * f64::from(width)) as f32, 0.0);
                child.allocate(
                    width,
                    height,
                    baseline,
                    Some(gtk::gsk::Transform::new().translate(&at)),
                );
            }
        }
    }

    impl SwipeableImpl for Pager {
        fn distance(&self) -> f64 {
            f64::from(self.obj().width().max(1))
        }

        fn snap_points(&self) -> Vec<f64> {
            let mut points = Vec::new();
            if self.back.borrow().is_some() {
                points.push(-1.0);
            }
            points.push(0.0);
            if self.forward.borrow().is_some() {
                points.push(1.0);
            }
            points
        }

        fn progress(&self) -> f64 {
            self.progress.get()
        }

        fn cancel_progress(&self) -> f64 {
            0.0
        }

        fn swipe_area(&self, _: adw::NavigationDirection, _: bool) -> gtk::gdk::Rectangle {
            let pager = self.obj();
            gtk::gdk::Rectangle::new(0, 0, pager.width(), pager.height())
        }
    }
}

glib::wrapper! {
    pub struct Pager(ObjectSubclass<imp::Pager>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, adw::Swipeable;
}

impl Default for Pager {
    fn default() -> Self {
        glib::Object::new()
    }
}

impl Pager {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a page, not yet shown.
    pub fn add(&self, name: &str, child: &impl IsA<gtk::Widget>) {
        let child = child.as_ref().clone();
        child.set_visible(false);
        child.set_parent(self);
        self.imp()
            .children
            .borrow_mut()
            .push((name.to_owned(), child));
    }

    /// Shows a page at once.
    pub fn show(&self, name: &str) {
        let imp = self.imp();
        if let Some(animation) = imp.animation.take() {
            animation.reset();
        }
        imp.moving.set(false);
        imp.progress.set(0.0);
        imp.current.replace(Some(name.to_owned()));
        self.tidy();
    }

    /// The pages a swipe leads to, or none in a direction.
    pub fn set_neighbors(&self, back: Option<&str>, forward: Option<&str>) {
        let imp = self.imp();
        imp.back.replace(back.map(str::to_owned));
        imp.forward.replace(forward.map(str::to_owned));
        self.tidy();
    }

    /// Called with -1 or 1 once a swipe, or `go`, has landed on the page back
    /// or forward. The pager shows it already; its neighbors are to be set.
    pub fn connect_committed(&self, committed: impl Fn(i32) + 'static) {
        self.imp().committed.replace(Some(Box::new(committed)));
    }

    /// Slides to the page back (-1) or forward (1), if there is one.
    pub fn go(&self, direction: i32) {
        let imp = self.imp();
        let there = match direction {
            -1 => imp.back.borrow().is_some(),
            1 => imp.forward.borrow().is_some(),
            _ => false,
        };
        if there && !imp.moving.get() {
            self.begin();
            self.slide(0.0, f64::from(direction));
        }
    }

    /// Which pages are in the layout: the current one, and while moving, its
    /// neighbors.
    fn tidy(&self) {
        let imp = self.imp();
        let moving = imp.moving.get();
        let (current, back, forward) = (
            imp.current.borrow().clone(),
            imp.back.borrow().clone(),
            imp.forward.borrow().clone(),
        );
        for (name, child) in imp.children.borrow().iter() {
            let near = Some(name) == back.as_ref() || Some(name) == forward.as_ref();
            child.set_visible(Some(name) == current.as_ref() || (moving && near));
        }
        self.queue_resize();
    }

    fn begin(&self) {
        let imp = self.imp();
        let running = imp.animation.take();
        if let Some(animation) = running {
            // Lands it, and so settles what it was doing.
            animation.skip();
        }
        imp.moving.set(true);
        self.tidy();
    }

    fn set_progress(&self, progress: f64) {
        self.imp().progress.set(progress);
        self.queue_allocate();
    }

    /// The fingers are up: on to where the swipe ends.
    fn settle(&self, to: f64) {
        self.slide(self.imp().progress.get(), to);
    }

    fn slide(&self, from: f64, to: f64) {
        let weak = self.downgrade();
        let target = adw::CallbackAnimationTarget::new({
            let weak = weak.clone();
            move |value| {
                if let Some(pager) = weak.upgrade() {
                    pager.set_progress(value);
                }
            }
        });
        let animation = adw::TimedAnimation::new(self, from, to, SLIDE, target);
        animation.set_easing(adw::Easing::EaseOutCubic);
        animation.connect_done(move |_| {
            if let Some(pager) = weak.upgrade() {
                pager.land(to);
            }
        });
        self.imp().animation.replace(Some(animation.clone()));
        animation.play();
    }

    /// At rest, at `to`: -1 and 1 are other pages than before.
    fn land(&self, to: f64) {
        let imp = self.imp();
        imp.animation.take();
        imp.moving.set(false);
        imp.progress.set(0.0);
        let direction = if to <= -0.5 {
            -1
        } else if to >= 0.5 {
            1
        } else {
            0
        };
        if direction != 0 {
            let next = if direction < 0 {
                imp.back.borrow().clone()
            } else {
                imp.forward.borrow().clone()
            };
            if next.is_some() {
                imp.current.replace(next);
            }
        }
        self.tidy();
        if direction != 0
            && let Some(committed) = &*imp.committed.borrow()
        {
            committed(direction);
        }
    }
}
