//! The marks at the bottom of the screen during a sideways swipe that an
//! application's entry turns into keys: the logo's ticks in a row that goes with
//! the fingers, past a white one that stays in the middle. The keys are sent
//! where an accented one meets it. In a swipe that repeats, every place where
//! keys would be sent if the fingers went on is accented all the time, so the
//! row is a steady pattern; in one that sends keys once, only the next place
//! on each side is.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{cairo, glib};
use halfling_config::gestures::{Gestures, SwipeAction, Trigger};
use halfling_niri::gestures::SwipeEvent;
use halfling_screen::generated::constants::BACKGROUND;

use crate::layer::{self, Edge, KeyboardMode, Layer, Zone};

const NAMESPACE: &str = "halfling-swipe";
/// From the bottom of the screen, as the volume popup.
const MARGIN: i32 = 64;
const WIDTH: f64 = 480.0;
const HEIGHT: f64 = 64.0;
/// From one place where keys are sent to the next.
const STEP: f64 = 80.0;
/// Ticks to a step.
const TICKS: i32 = 4;
const TICK_WIDTH: f64 = 12.0;
const TICK_RADIUS: f64 = 3.0;
/// The plain ticks, uneven as the logo's; the first is on the step itself.
const HEIGHTS: [f64; TICKS as usize] = [22.0, 16.0, 12.0, 18.0];
const TARGET_HEIGHT: f64 = 32.0;
const FINGER_HEIGHT: f64 = 44.0;
/// The logo's light ink.
const INK: [u8; 3] = [0xf2, 0xef, 0xe6];
/// Where the row fades out toward its ends, from the middle.
const FADE_FROM: f64 = 170.0;
const FADE_TO: f64 = 226.0;

const APPEAR: f64 = 0.12;
const VANISH: f64 = 0.2;
const PULSE: f64 = 0.3;
/// A swipe of which nothing is heard for so long is not waited for.
const LOST: Duration = Duration::from_secs(20);

/// What an entry does with a swipe. Travel is niri's: negative is the entry's
/// left.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Plan {
    first: f64,
    repeat: Option<f64>,
    /// Which sides send keys.
    left: bool,
    right: bool,
    /// The fingers go the other way than the travel.
    mirrored: bool,
}

impl Plan {
    /// Of the entry niri has named, if it sends keys at all. `natural` is
    /// whether the touchpad scrolls so, which niri's travel goes by.
    fn of(
        gestures: &Gestures,
        entry: Option<&str>,
        app_id: Option<&str>,
        natural: bool,
    ) -> Option<Self> {
        let app = gestures.apps.iter().find(|app| {
            app.enabled
                && Some(app.title().as_str()) == entry
                && app.app_id.as_ref().is_none_or(|wanted| {
                    wanted
                        .regex()
                        .is_ok_and(|regex| app_id.is_some_and(|id| regex.is_match(id)))
                })
        })?;
        let keys = |action: &SwipeAction| matches!(action, SwipeAction::Keys(_));
        let (left, right) = (keys(&app.left), keys(&app.right));
        (left || right).then(|| Self {
            first: app.distance.unwrap_or(gestures.distance).into(),
            repeat: (app.trigger == Trigger::Repeat).then(|| app.repeat_distance.into()),
            left,
            right,
            mirrored: gestures.swap_directions == natural,
        })
    }
}

/// A swipe in steps: wherever keys are sent is a whole number, whatever the
/// distances are.
#[derive(Debug, Clone, PartialEq)]
struct Track {
    plan: Plan,
    /// The travel of the latest trigger, and its step.
    anchor: f64,
    index: i32,
    travel: f64,
    triggers: u32,
}

impl Track {
    fn new(plan: Plan) -> Self {
        Self {
            plan,
            anchor: 0.0,
            index: 0,
            travel: 0.0,
            triggers: 0,
        }
    }

    /// Travel from here to the next trigger, if there can be one.
    fn step(&self) -> Option<f64> {
        if self.triggers == 0 {
            Some(self.plan.first)
        } else {
            self.plan.repeat
        }
    }

    /// Takes what niri says, which may have left something out. Returns
    /// whether keys have been sent since.
    fn advance(&mut self, travel: f64, next: Option<f64>, triggers: u32) -> bool {
        let before = (self.triggers, self.anchor);
        self.travel = travel;
        self.triggers = triggers;
        if triggers == before.0 {
            return false;
        }
        let Plan { first, repeat, .. } = self.plan;
        // niri gives the next trigger on the side the swipe is now.
        self.anchor = match (next, repeat) {
            (Some(next), Some(repeat)) if next > travel => next - repeat,
            (Some(next), Some(repeat)) => next + repeat,
            _ => first.copysign(travel),
        };
        let side = if before.0 == 0 {
            let beyond = repeat.map_or(0.0, |repeat| (self.anchor.abs() - first) / repeat);
            let steps = (1.0 + beyond.round()).max(0.0);
            self.index = steps.copysign(self.anchor) as i32;
            self.anchor
        } else {
            let moved = self.anchor - before.1;
            self.index += repeat.map_or(0, |repeat| (moved / repeat).round() as i32);
            moved
        };
        if side < 0.0 {
            self.plan.left
        } else {
            self.plan.right
        }
    }

    /// Where the fingers are.
    fn position(&self) -> f64 {
        let past = self.travel - self.anchor;
        let part = match self.step() {
            Some(step) => (past / step).clamp(-1.0, 1.0),
            // Nothing more comes: it goes on a little, ever more slowly.
            None => {
                let past = past / self.plan.first;
                0.4 * past / (1.0 + past.abs())
            }
        };
        f64::from(self.index) + part
    }

    /// How much this step is marked, from 0 to 1: whether keys would be sent
    /// there if the fingers went on. In a swipe that repeats, every step ahead
    /// on a side that sends keys is, which includes the ones behind the
    /// fingers on the other side. The step the fingers are on (hit, or where
    /// the swipe began) is the white tick's at rest and grows back into a mark
    /// as they leave it, full when the next trigger makes it a place again, if
    /// going back would send keys. (`position` is continuous across a
    /// trigger: the anchor moves by a step as the index does.) A swipe that
    /// sends keys once has only the next places.
    fn lit(&self, step: i32) -> f64 {
        if self.plan.repeat.is_none() {
            return f64::from(u8::from(self.targets().contains(&Some(step))));
        }
        let Plan { left, right, .. } = self.plan;
        let away = self.position() - f64::from(self.index);
        match step.cmp(&self.index) {
            std::cmp::Ordering::Greater => f64::from(u8::from(right)),
            std::cmp::Ordering::Less => f64::from(u8::from(left)),
            std::cmp::Ordering::Equal => {
                // Going back to it from the right ends with it on the left.
                let sends = if away > 0.0 { left } else { right };
                if sends {
                    away.abs().clamp(0.0, 1.0)
                } else {
                    0.0
                }
            }
        }
    }

    /// Where keys are sent next, to the left and to the right.
    fn targets(&self) -> [Option<i32>; 2] {
        let open = self.step().is_some();
        [
            (open && self.plan.left).then_some(self.index - 1),
            (open && self.plan.right).then_some(self.index + 1),
        ]
    }
}

/// What is drawn.
struct Scene {
    track: Track,
    accent: [u8; 3],
    /// Where keys were last sent, and when by the frame clock, in seconds.
    hit: Option<(i32, Option<f64>)>,
    opacity: f64,
    /// When the swipe ended.
    leaving: bool,
    last_frame: Option<f64>,
}

fn ease(t: f64) -> f64 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

fn tick(cr: &cairo::Context, x: f64, height: f64, rgb: [u8; 3], alpha: f64) {
    let [r, g, b] = rgb.map(|c| f64::from(c) / 255.0);
    cr.set_source_rgba(r, g, b, alpha);
    rounded(
        cr,
        (x - TICK_WIDTH / 2.0, (HEIGHT - height) / 2.0),
        (TICK_WIDTH, height),
        TICK_RADIUS,
    );
}

fn rounded(cr: &cairo::Context, (x, y): (f64, f64), (width, height): (f64, f64), radius: f64) {
    use std::f64::consts::{FRAC_PI_2, PI};
    cr.new_sub_path();
    cr.arc(x + width - radius, y + radius, radius, -FRAC_PI_2, 0.0);
    cr.arc(
        x + width - radius,
        y + height - radius,
        radius,
        0.0,
        FRAC_PI_2,
    );
    cr.arc(x + radius, y + height - radius, radius, FRAC_PI_2, PI);
    cr.arc(x + radius, y + radius, radius, PI, PI + FRAC_PI_2);
    cr.close_path();
    // A failed drawing is only a missing one.
    let _ = cr.fill();
}

impl Scene {
    /// How much is left of the pulse of the latest hit.
    fn pulse(&self, now: f64) -> f64 {
        match self.hit {
            Some((_, Some(since))) => 1.0 - ease((now - since) / PULSE),
            Some((_, None)) => 1.0,
            None => 0.0,
        }
    }

    fn draw(&self, cr: &cairo::Context) {
        let [r, g, b] = BACKGROUND.map(|c| f64::from(c) / 255.0);
        cr.set_source_rgba(r, g, b, 0.88);
        rounded(cr, (0.0, 0.0), (WIDTH, HEIGHT), HEIGHT / 2.0);

        // The row is what the fingers hold: what comes next is on the side they
        // come from.
        let way = if self.track.plan.mirrored { 1.0 } else { -1.0 };
        let middle = self.track.position();
        let place = |step: f64| WIDTH / 2.0 + way * (step - middle) * STEP;
        let pulse = self.pulse(self.last_frame.unwrap_or_default());
        // The last one of a swipe that sends keys once stays lit.
        let done = self.track.step().is_none();
        let reach = (WIDTH / 2.0 / STEP).ceil() + 1.0;
        let ticks = f64::from(TICKS);
        let from = ((middle - reach) * ticks).floor() as i32;
        let to = ((middle + reach) * ticks).ceil() as i32;
        for at in from..=to {
            let x = place(f64::from(at) / ticks);
            let out = ((x - WIDTH / 2.0).abs() - FADE_FROM) / (FADE_TO - FADE_FROM);
            let shown = 1.0 - out.clamp(0.0, 1.0);
            if shown == 0.0 {
                continue;
            }
            let kind = at.rem_euclid(TICKS) as usize;
            let step = (kind == 0).then_some(at / TICKS);
            let is_hit = step.is_some() && self.hit.map(|hit| hit.0) == step;
            let base = step.map_or(0.0, |step| self.track.lit(step));
            let lit = if is_hit && done {
                1.0
            } else if is_hit {
                base.max(pulse)
            } else {
                base
            };
            let plain = HEIGHTS[kind];
            let mut height = plain + (TARGET_HEIGHT - plain) * lit;
            if is_hit {
                height += (HEIGHT - 6.0 - TARGET_HEIGHT) * pulse;
            }
            tick(cr, x, height, INK, 0.24 * shown * (1.0 - lit));
            tick(cr, x, height, self.accent, shown * lit);
        }
        tick(cr, WIDTH / 2.0, FINGER_HEIGHT, INK, 1.0);
    }

    /// Moves what moves by itself on to `now`. False once all is at rest.
    fn animate(&mut self, now: f64) -> bool {
        let passed = self.last_frame.map_or(0.0, |last| now - last).max(0.0);
        self.last_frame = Some(now);
        if let Some((_, since @ None)) = &mut self.hit {
            *since = Some(now);
        }
        let pulsing = self.hit.is_some() && self.pulse(now) > 0.0;
        // The keys just sent are seen before it goes.
        if self.leaving && !pulsing {
            self.opacity = (self.opacity - passed / VANISH).max(0.0);
        } else if !self.leaving {
            self.opacity = (self.opacity + passed / APPEAR).min(1.0);
        }
        pulsing || self.leaving || self.opacity < 1.0
    }
}

struct Surface {
    window: gtk::Window,
    area: gtk::DrawingArea,
    scene: Rc<RefCell<Option<Scene>>>,
    moving: Rc<RefCell<Option<gtk::TickCallbackId>>>,
}

impl Surface {
    fn new() -> Self {
        let window = layer::window(NAMESPACE, Layer::Overlay, KeyboardMode::None, Zone::Clear);
        window.add_css_class("halfling-swipe");
        window.set_title(Some("halfling swipe"));
        window.set_accessible_role(gtk::AccessibleRole::Presentation);
        layer::anchor(&window, &[Edge::Bottom]);
        layer::margin(&window, &[Edge::Bottom], MARGIN);
        // Clicks and touches go to what is below.
        window.connect_realize(|window| {
            if let Some(surface) = window.surface() {
                surface.set_input_region(Some(&cairo::Region::create()));
            }
        });
        let scene: Rc<RefCell<Option<Scene>>> = Rc::default();
        let area = gtk::DrawingArea::new();
        area.set_accessible_role(gtk::AccessibleRole::Presentation);
        area.set_content_width(WIDTH as i32);
        area.set_content_height(HEIGHT as i32);
        let drawn = scene.clone();
        area.set_draw_func(move |_, cr, _, _| {
            if let Some(scene) = &*drawn.borrow() {
                scene.draw(cr);
            }
        });
        window.set_child(Some(&area));
        window.set_application(Some(&relm4::main_application()));
        Self {
            window,
            area,
            scene,
            moving: Rc::default(),
        }
    }

    fn hide(&self) {
        if let Some(moving) = self.moving.take() {
            moving.remove();
        }
        self.scene.replace(None);
        self.window.set_visible(false);
    }

    /// Draws every frame for as long as something moves by itself.
    fn animate(&self) {
        if !gtk::Settings::default().is_none_or(|s| s.is_gtk_enable_animations()) {
            let leaving = {
                let mut scene = self.scene.borrow_mut();
                let Some(scene) = &mut *scene else { return };
                scene.opacity = 1.0;
                // Lit without the pulse.
                scene.hit = scene.hit.map(|(at, _)| (at, Some(f64::NEG_INFINITY)));
                scene.leaving
            };
            self.area.set_opacity(1.0);
            self.area.queue_draw();
            if leaving {
                self.hide();
            }
            return;
        }
        if self.moving.borrow().is_some() {
            return;
        }
        if let Some(scene) = &mut *self.scene.borrow_mut() {
            scene.last_frame = None;
        }
        let (scene, moving, window) = (
            self.scene.clone(),
            self.moving.clone(),
            self.window.downgrade(),
        );
        let id = self.area.add_tick_callback(move |area, clock| {
            let now = clock.frame_time() as f64 / 1e6;
            let (goes_on, gone) = match &mut *scene.borrow_mut() {
                Some(scene) => {
                    let goes_on = scene.animate(now);
                    area.set_opacity(scene.opacity);
                    (goes_on, scene.leaving && scene.opacity == 0.0)
                }
                None => (false, true),
            };
            area.queue_draw();
            if goes_on && !gone {
                return glib::ControlFlow::Continue;
            }
            // It is removed by what it returns.
            moving.borrow_mut().take();
            if gone {
                scene.replace(None);
                if let Some(window) = window.upgrade() {
                    window.set_visible(false);
                }
            }
            glib::ControlFlow::Break
        });
        self.moving.replace(Some(id));
    }
}

/// The marks, shown by what niri says of a swipe.
#[derive(Default)]
pub struct Marks {
    /// Made at the first use, then kept.
    surface: Option<Surface>,
    /// Ends a swipe whose end was missed.
    lost: Rc<RefCell<Option<glib::SourceId>>>,
}

impl Marks {
    pub fn hear(
        &mut self,
        event: &SwipeEvent,
        gestures: &Gestures,
        natural: bool,
        accent: [u8; 3],
    ) {
        match event {
            SwipeEvent::AppSwipeBegan { app_id, entry, .. } => {
                self.hide();
                let plan = Plan::of(gestures, entry.as_deref(), app_id.as_deref(), natural);
                let Some(plan) = plan.filter(|_| gestures.indicator) else {
                    return;
                };
                let surface = self.surface.get_or_insert_with(Surface::new);
                surface.area.set_opacity(0.0);
                surface.scene.replace(Some(Scene {
                    track: Track::new(plan),
                    accent,
                    hit: None,
                    opacity: 0.0,
                    leaving: false,
                    last_frame: None,
                }));
                // No monitor is set, so niri puts it on the focused output,
                // where the window is.
                surface.window.present();
                surface.animate();
                self.wait();
            }
            SwipeEvent::AppSwipeProgressed {
                travel,
                next,
                triggers,
            } => {
                let Some(surface) = &self.surface else { return };
                let hit = {
                    let mut scene = surface.scene.borrow_mut();
                    let Some(scene) = scene.as_mut().filter(|scene| !scene.leaving) else {
                        return;
                    };
                    let hit = scene.track.advance(*travel, *next, *triggers);
                    if hit {
                        scene.hit = Some((scene.track.index, None));
                    }
                    hit
                };
                surface.area.queue_draw();
                if hit {
                    surface.animate();
                }
                self.wait();
            }
            SwipeEvent::AppSwipeEnded { .. } => {
                self.stop_waiting();
                let Some(surface) = &self.surface else { return };
                if let Some(scene) = &mut *surface.scene.borrow_mut() {
                    scene.leaving = true;
                } else {
                    return;
                }
                surface.animate();
            }
        }
    }

    pub fn hide(&mut self) {
        self.stop_waiting();
        if let Some(surface) = &self.surface {
            surface.hide();
        }
    }

    fn wait(&self) {
        self.stop_waiting();
        let Some(surface) = &self.surface else { return };
        let (window, scene) = (surface.window.downgrade(), surface.scene.clone());
        let lost = self.lost.clone();
        let source = glib::timeout_add_local_once(LOST, move || {
            // The source is gone once this runs, and must not be removed.
            lost.borrow_mut().take();
            scene.replace(None);
            if let Some(window) = window.upgrade() {
                window.set_visible(false);
            }
        });
        self.lost.replace(Some(source));
    }

    fn stop_waiting(&self) {
        if let Some(source) = self.lost.take() {
            source.remove();
        }
    }
}

#[cfg(test)]
mod tests {
    use halfling_config::gestures::GestureApp;

    use super::*;

    const PLAN: Plan = Plan {
        first: 100.0,
        repeat: Some(50.0),
        left: true,
        right: true,
        mirrored: false,
    };

    #[test]
    fn the_row_has_a_whole_step_wherever_keys_are_sent() {
        let mut track = Track::new(PLAN);
        assert_eq!(track.targets(), [Some(-1), Some(1)]);
        assert!(!track.advance(50.0, Some(100.0), 0));
        assert_eq!(track.position(), 0.5);
        // As niri counts: past 100, then 150.
        assert!(track.advance(110.0, Some(150.0), 1));
        assert_eq!((track.index, track.position()), (1, 1.2));
        assert_eq!(track.targets(), [Some(0), Some(2)]);
        // Back a little: the next is now on the other side.
        assert!(!track.advance(75.0, Some(50.0), 1));
        assert_eq!((track.index, track.position()), (1, 0.5));
        assert!(track.advance(50.0, Some(100.0), 2));
        assert_eq!((track.index, track.position()), (0, 0.0));
    }

    #[test]
    fn several_at_once_and_missed_events_are_counted() {
        let mut track = Track::new(PLAN);
        assert!(track.advance(-210.0, Some(-250.0), 3));
        assert_eq!((track.index, track.position()), (-3, -3.2));
        assert!(track.advance(-320.0, Some(-350.0), 5));
        assert_eq!((track.index, track.position()), (-5, -5.4));
    }

    #[test]
    fn a_swipe_that_sends_keys_once_has_no_further_place() {
        let mut track = Track::new(Plan {
            repeat: None,
            ..PLAN
        });
        assert!(track.advance(-105.0, None, 1));
        assert_eq!(track.index, -1);
        assert_eq!(track.targets(), [None, None]);
        assert!(!track.advance(-5000.0, None, 1));
        assert!((-1.4..-1.3).contains(&track.position()));
    }

    #[test]
    fn a_side_without_keys_has_no_place() {
        let mut track = Track::new(Plan {
            left: false,
            ..PLAN
        });
        assert_eq!(track.targets(), [None, Some(1)]);
        assert!(!track.advance(-100.0, Some(-50.0), 1));
        assert!(track.advance(-50.0, Some(0.0), 2));
    }

    fn lit_around(track: &Track, from: i32, to: i32) -> Vec<i32> {
        (from..=to).filter(|&step| track.lit(step) >= 1.0).collect()
    }

    #[test]
    fn no_mark_jumps_across_a_trigger() {
        let mut track = Track::new(PLAN);
        let mut before: Option<Vec<f64>> = None;
        let mut last_index = track.index;
        let mut last = track.index;
        // As niri counts: the first trigger at 100, then every 50.
        let (mut at, mut triggers) = (0.0_f64, 0);
        // Right past several triggers, then back past more.
        let path = (0..=1200)
            .map(|i| f64::from(i) / 4.0)
            .chain((0..=1200).map(|i| 300.0 - f64::from(i) / 4.0));
        for travel in path {
            let reach = if triggers == 0 { 100.0 } else { 50.0 };
            if (travel - at).abs() >= reach {
                at = if triggers == 0 {
                    reach.copysign(travel)
                } else {
                    at + 50.0_f64.copysign(travel - at)
                };
                triggers += 1;
            }
            let next = if travel > at { at + 50.0 } else { at - 50.0 };
            track.advance(travel, Some(next), triggers);
            let now: Vec<f64> = (-8..=10).map(|step| track.lit(step)).collect();
            let hit = (track.index != last).then_some(track.index);
            last = track.index;
            if let Some(before) = &before {
                for (step, (a, b)) in (-8..=10).zip(before.iter().zip(&now)) {
                    // The step just hit has its pulse, which is drawn with the scene.
                    if hit == Some(step) {
                        continue;
                    }
                    assert!((a - b).abs() < 0.1, "{a} to {b} at {travel}");
                }
            }
            before = Some(now);
            last_index = last_index.max(track.index);
        }
        assert!(last_index >= 4);
    }

    #[test]
    fn a_repeating_swipe_lights_every_place_on_both_sides() {
        let mut track = Track::new(PLAN);
        // Before the first trigger: all but where the fingers began.
        assert_eq!(lit_around(&track, -3, 3), [-3, -2, -1, 1, 2, 3]);
        assert!(track.advance(110.0, Some(150.0), 1));
        assert_eq!(track.index, 1);
        assert_eq!(lit_around(&track, -2, 4), [-2, -1, 0, 2, 3, 4]);
        assert!(track.advance(160.0, Some(200.0), 2));
        assert!(track.advance(210.0, Some(250.0), 3));
        assert_eq!(track.index, 3);
        assert_eq!(lit_around(&track, 0, 5), [0, 1, 2, 4, 5]);
        // Reversing: the one behind is hit, and the one just left is lit.
        assert!(track.advance(150.0, Some(200.0), 4));
        assert_eq!(track.index, 2);
        assert_eq!(lit_around(&track, 0, 5), [0, 1, 3, 4, 5]);
    }

    #[test]
    fn a_repeating_swipe_of_one_side_lights_only_that_side() {
        let mut track = Track::new(Plan {
            left: false,
            ..PLAN
        });
        assert_eq!(lit_around(&track, -3, 3), [1, 2, 3]);
        assert!(track.advance(110.0, Some(150.0), 1));
        assert_eq!(lit_around(&track, -3, 4), [2, 3, 4]);
        let track = Track::new(Plan {
            right: false,
            ..PLAN
        });
        assert_eq!(lit_around(&track, -3, 3), [-3, -2, -1]);
    }

    #[test]
    fn a_swipe_that_sends_keys_once_lights_only_the_next_places() {
        let mut track = Track::new(Plan {
            repeat: None,
            ..PLAN
        });
        assert_eq!(lit_around(&track, -3, 3), [-1, 1]);
        assert!(track.advance(-105.0, None, 1));
        assert!(lit_around(&track, -3, 3).is_empty());
    }

    #[test]
    fn only_entries_that_send_keys_have_marks() {
        let mut gestures = Gestures::default();
        let plan = |gestures: &Gestures, entry: &str, id: &str, natural| {
            Plan::of(gestures, Some(entry), Some(id), natural)
        };
        let browser = plan(&gestures, "Web Browsers", "firefox", true).unwrap();
        assert!(browser.left && browser.right && browser.repeat.is_some());
        assert!(!browser.mirrored);
        assert!(
            plan(&gestures, "Web Browsers", "firefox", false)
                .unwrap()
                .mirrored
        );
        assert!(
            plan(
                &gestures,
                "halfling-test-area",
                "dev.halfling.Settings",
                true
            )
            .is_none()
        );
        gestures.swap_directions = true;
        assert!(
            plan(&gestures, "Web Browsers", "firefox", true)
                .unwrap()
                .mirrored
        );
        gestures.apps = vec![GestureApp {
            name: "Own".into(),
            right: SwipeAction::Nothing,
            ..GestureApp::default()
        }];
        assert!(plan(&gestures, "Own", "anything", true).is_none());
        gestures.apps[0].left = SwipeAction::Keys("Alt+Left".into());
        gestures.apps[0].distance = Some(40);
        let own = plan(&gestures, "Own", "anything", true).unwrap();
        assert_eq!(
            (own.left, own.right, own.first, own.repeat),
            (true, false, 40.0, None)
        );
        gestures.apps[0].enabled = false;
        assert!(plan(&gestures, "Own", "anything", true).is_none());
    }
}
