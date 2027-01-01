//! halfling's own wallpaper, the "bar field": rows of short rounded bars like
//! code seen from far away, mostly dark gray with a few in the accent, fading
//! out toward the top left, and the logo in the bottom right corner.
//!
//! The desktop has it as it is. The lock and login screens have it with the
//! bars softened: blurred less than a picture is and not dimmed, as the field
//! is dark already, and the logo sharp on top.
//!
//! A port of the owner's generator (`data/wallpaper/reference/`), laid out in
//! the output's logical pixels and drawn at its physical ones: a larger or
//! denser screen shows more bars, not larger ones. Needs no display. The same
//! [`Spec`] always draws the same picture.

use gtk::cairo;
use gtk::gdk::prelude::GdkCairoContextExt as _;
use halfling_config::Accent;
use halfling_config::logo::{self, Lockup, Scheme};

use crate::backdrop;
use crate::contrast;
use crate::picture::Canvas;

/// The values the look is made of, with the reference script's names, in
/// logical pixels.
pub mod constants {
    pub const BACKGROUND: [u8; 3] = [0x0b, 0x0c, 0x0f];
    /// Bar grays, picked at random per bar.
    pub const GRAYS: [[u8; 3]; 3] = [[0x1b, 0x1e, 0x24], [0x22, 0x26, 0x2d], [0x2a, 0x2f, 0x37]];

    pub const BAR_HEIGHT: f64 = 12.0;
    /// Distance from one row's top to the next.
    pub const ROW_PITCH: f64 = 26.0;
    /// Horizontal gap between bars in a row.
    pub const BAR_GAP: f64 = 12.0;
    pub const BAR_WIDTHS: [f64; 5] = [40.0, 70.0, 110.0, 160.0, 220.0];
    pub const BAR_RADIUS: f64 = 4.0;
    /// From the bars to the screen's edges, or to a shell bar at one. The
    /// script has 40, 20 and 60: all 16 since 2026-12-31, as the gaps looked
    /// too big. Smaller on small screens, by the factor of the logo's margins.
    pub const TOP_PADDING: f64 = 16.0;
    pub const BOTTOM_PADDING: f64 = 16.0;
    pub const SIDE_PADDING: f64 = 16.0;
    pub const ROW_INDENTS: [f64; 4] = [0.0, 0.0, 40.0, 80.0];
    /// Chance that a slot in a row actually gets a bar.
    pub const FILL_PROBABILITY: f64 = 0.8;
    /// Chance that a row stops early after any bar.
    pub const ROW_BREAK_PROBABILITY: f64 = 0.12;
    /// Share of bars drawn in the accent color.
    pub const ACCENT_PROBABILITY: f64 = 0.07;
    /// Below zero darkens with black, above lightens with white.
    pub const ACCENT_TONE_RANGE: (f64, f64) = (-0.6, 0.25);

    pub const LOGO_WIDTH: f64 = 300.0;
    /// The script has 90 and 80: changed at the owner's request on
    /// 2026-12-31, for a slight and even padding at the corner.
    pub const LOGO_MARGIN_RIGHT: f64 = 40.0;
    pub const LOGO_MARGIN_BOTTOM: f64 = 40.0;
    /// Bars keep this far away from the logo.
    pub const LOGO_CLEAR_X: f64 = 50.0;
    pub const LOGO_CLEAR_Y: f64 = 40.0;
    /// On a small output the logo takes no more of what a bar leaves of the
    /// width than this, and its margins and clear zone shrink with it.
    pub const LOGO_MOST_WIDTH: f64 = 0.3;
    /// But it is not made narrower than this, where it would no longer read.
    pub const LOGO_LEAST_WIDTH: f64 = 150.0;
}

use constants::*;

/// The arrangement the owner ships.
pub use halfling_config::wallpaper::DEFAULT_SEED;

/// Wide enough for the lock and login screens' column of clock and prompt.
const COLUMN: f64 = 400.0;
const SMALLEST_LOGO: f64 = 88.0;

/// Everything a drawing depends on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Spec {
    /// The output's physical pixels.
    pub width: u32,
    pub height: u32,
    /// The output's scale in 120ths, as Wayland gives fractional ones.
    pub scale: u32,
    pub seed: u32,
    pub accent: [u8; 3],
    /// Logical pixels taken from the right and bottom edges by a bar; the
    /// logo's margins are measured inside of them.
    pub right: u16,
    pub bottom: u16,
    /// What a bar takes of the left, top, right and bottom edges, which the
    /// field of bars keeps inside of.
    pub inside: [u16; 4],
    /// The widest the logo gets, in logical pixels; zero for no limit.
    pub logo_limit: u16,
}

impl Spec {
    pub fn new(size: (u32, u32), scale: f64, seed: u32, accent: Accent) -> Self {
        Self {
            width: size.0.max(1),
            height: size.1.max(1),
            scale: (scale * 120.0).round().max(1.0) as u32,
            seed,
            accent: accent.rgb(),
            right: 0,
            bottom: 0,
            inside: [0; 4],
            logo_limit: 0,
        }
    }

    /// With the logo measured from inside a bar at these edges.
    pub fn reserving(mut self, (right, bottom): (u32, u32)) -> Self {
        self.right = u16::try_from(right).unwrap_or(u16::MAX);
        self.bottom = u16::try_from(bottom).unwrap_or(u16::MAX);
        self
    }

    /// For the desktop, under a shell bar: logo and field both keep out of
    /// the left, top, right and bottom logical pixels it takes.
    pub fn beside_bar(mut self, edges: [u32; 4]) -> Self {
        self.inside = edges.map(|edge| u16::try_from(edge).unwrap_or(u16::MAX));
        self.reserving((edges[2], edges[3]))
    }

    /// For the lock and login screens: where the output is too narrow for the
    /// logo to stand beside the clock and the prompt, it is made smaller. Its
    /// distance from the corner stays the desktop's.
    pub fn clear_of_the_prompt(mut self) -> Self {
        let usable = f64::from(self.width) / self.factor() - f64::from(self.right);
        let beside = (f64::from(self.width) / self.factor() - COLUMN) / 2.0;
        let desktop = logo_width(usable);
        let margin = LOGO_MARGIN_RIGHT * desktop / LOGO_WIDTH;
        let widest = (beside - f64::from(self.right) - margin).max(SMALLEST_LOGO);
        if widest < desktop {
            self.logo_limit = widest as u16;
        }
        self
    }

    fn factor(&self) -> f64 {
        f64::from(self.scale) / 120.0
    }
}

/// A rectangle in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// One bar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stripe {
    pub at: Rect,
    pub color: [u8; 3],
    pub opacity: f64,
    pub accented: bool,
}

/// What is to be drawn, in logical pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    pub bars: Vec<Stripe>,
    pub logo: Rect,
    /// No bar reaches to the right of its left edge and below its top.
    pub clear: (f64, f64),
}

/// The random sequence the owner's script draws from (Python's `random`: the
/// Mersenne Twister, seeded with a whole number), so that an arrangement is the
/// same one here as there.
struct Random {
    state: [u32; 624],
    at: usize,
}

impl Random {
    fn new(seed: u32) -> Self {
        let mut state = [0u32; 624];
        state[0] = 19_650_218;
        for i in 1..624 {
            let last = state[i - 1] ^ (state[i - 1] >> 30);
            state[i] = 1_812_433_253u32.wrapping_mul(last).wrapping_add(i as u32);
        }
        // The reference's seeding by an array, here of the one number.
        let mut i = 1;
        let mix = |state: &mut [u32; 624], i: &mut usize, by: u32, add: u32| {
            let last = state[*i - 1] ^ (state[*i - 1] >> 30);
            state[*i] = (state[*i] ^ last.wrapping_mul(by)).wrapping_add(add);
            *i += 1;
            if *i >= 624 {
                state[0] = state[623];
                *i = 1;
            }
        };
        for _ in 0..624 {
            mix(&mut state, &mut i, 1_664_525, seed);
        }
        for _ in 0..623 {
            let back = (i as u32).wrapping_neg();
            mix(&mut state, &mut i, 1_566_083_941, back);
        }
        state[0] = 0x8000_0000;
        Self { state, at: 624 }
    }

    fn next(&mut self) -> u32 {
        if self.at >= 624 {
            for i in 0..624 {
                let y = (self.state[i] & 0x8000_0000) | (self.state[(i + 1) % 624] & 0x7fff_ffff);
                let turned = (y >> 1) ^ ((y & 1) * 0x9908_b0df);
                self.state[i] = self.state[(i + 397) % 624] ^ turned;
            }
            self.at = 0;
        }
        let mut y = self.state[self.at];
        self.at += 1;
        y ^= y >> 11;
        y ^= (y << 7) & 0x9d2c_5680;
        y ^= (y << 15) & 0xefc6_0000;
        y ^ (y >> 18)
    }

    /// From zero up to one.
    fn unit(&mut self) -> f64 {
        let (high, low) = (self.next() >> 5, self.next() >> 6);
        (f64::from(high) * 67_108_864.0 + f64::from(low)) / 9_007_199_254_740_992.0
    }

    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        let bits = usize::BITS - items.len().leading_zeros();
        loop {
            let index = (self.next() >> (32 - bits)) as usize;
            if let Some(item) = items.get(index) {
                return *item;
            }
        }
    }
}

/// The accent under white or black at the tone's opacity.
pub fn accent_tone(accent: [u8; 3], tone: f64) -> [u8; 3] {
    if tone.abs() <= 0.08 {
        return accent;
    }
    let over = if tone > 0.0 { 255.0 } else { 0.0 };
    accent.map(|c| (f64::from(c) + (over - f64::from(c)) * tone.abs()).round() as u8)
}

/// How wide the desktop's logo is where a bar leaves `usable` of the width.
/// Its margins and clear zone are in proportion to it.
fn logo_width(usable: f64) -> f64 {
    let wide = (usable * LOGO_MOST_WIDTH).clamp(LOGO_LEAST_WIDTH, LOGO_WIDTH);
    // Where even the least would not fit.
    wide.min(usable / 2.0).max(1.0)
}

/// The distances that set the field and the logo in from the edges.
#[derive(Debug, Clone, Copy)]
struct Insets {
    side: f64,
    top: f64,
    bottom: f64,
    /// The logo's, from the right and from the bottom.
    logo: (f64, f64),
    /// Rows a little further apart, so that the first and the last are at the
    /// padding exactly. The script has them at their pitch from the top, the
    /// last wherever that gets to.
    fitted: bool,
}

const INSETS: Insets = Insets {
    side: SIDE_PADDING,
    top: TOP_PADDING,
    bottom: BOTTOM_PADDING,
    logo: (LOGO_MARGIN_RIGHT, LOGO_MARGIN_BOTTOM),
    fitted: true,
};

/// Where the logo goes on a screen of this logical size, and how far bars stay
/// from it.
fn logo_place(spec: &Spec, insets: Insets, width: f64, height: f64) -> (Rect, (f64, f64)) {
    let desktop = logo_width(width - f64::from(spec.right));
    let wide = match spec.logo_limit {
        0 => desktop,
        limit => desktop.min(f64::from(limit)),
    };
    // The distance from the corner goes with the desktop's logo, the clear
    // zone with this one.
    let (from, shrunk) = (desktop / LOGO_WIDTH, wide / LOGO_WIDTH);
    let svg = logo::source(Lockup::Horizontal, Scheme::OnDark);
    let (across, down) = logo::size(svg).unwrap_or((4.0, 1.0));
    let high = wide * down / across;
    let at = Rect {
        x: width - f64::from(spec.right) - insets.logo.0 * from - wide,
        y: height - f64::from(spec.bottom) - insets.logo.1 * from - high,
        width: wide,
        height: high,
    };
    let clear = (at.x - LOGO_CLEAR_X * shrunk, at.y - LOGO_CLEAR_Y * shrunk);
    (at, clear)
}

/// The top of each row, from `top` to where a bar still ends by `bottom`.
fn row_tops(top: f64, bottom: f64, fitted: bool) -> Vec<f64> {
    let room = bottom - BAR_HEIGHT - top;
    if room < 0.0 {
        return Vec::new();
    }
    let gaps = (room / ROW_PITCH).floor();
    let pitch = if fitted && gaps > 0.0 {
        room / gaps
    } else {
        ROW_PITCH
    };
    (0..=gaps as u32)
        .map(|row| top + f64::from(row) * pitch)
        .collect()
}

pub fn layout(spec: &Spec) -> Layout {
    arrange(spec, INSETS)
}

fn arrange(spec: &Spec, insets: Insets) -> Layout {
    let (width, height) = (
        f64::from(spec.width) / spec.factor(),
        f64::from(spec.height) / spec.factor(),
    );
    let (logo, clear) = logo_place(spec, insets, width, height);
    let mut random = Random::new(spec.seed);
    let [inside_left, inside_top, inside_right, inside_bottom] = spec.inside.map(f64::from);
    // Smaller on a small screen, as the logo's margins are.
    let small = logo_width(width - f64::from(spec.right)) / LOGO_WIDTH;
    let left = inside_left + insets.side * small;
    let right = width - inside_right - insets.side * small;
    let top = inside_top + insets.top * small;
    let bottom = height - inside_bottom - insets.bottom * small;
    // The script goes by where a row starts: it may end past its padding.
    let bottom = if insets.fitted {
        bottom
    } else {
        bottom + BAR_HEIGHT - 1e-6
    };
    let mut bars = Vec::new();
    for y in row_tops(top, bottom, insets.fitted) {
        let mut x = left + random.pick(&ROW_INDENTS);
        while x < right - 30.0 {
            let wide = random.pick(&BAR_WIDTHS).min(right - x).round();
            // The fade: nothing at the top left, full toward the bottom right,
            // in proportion to the screen.
            let diagonal = (x / width) * 0.6 + (y / height) * 0.4;
            let opacity = ((diagonal - 0.15) * 1.5).clamp(0.0, 1.0);
            let near_logo = x + wide > clear.0 && y + BAR_HEIGHT > clear.1;
            if !near_logo && random.unit() < FILL_PROBABILITY && opacity > 0.03 {
                let accented = random.unit() < ACCENT_PROBABILITY;
                let color = if accented {
                    let (from, to) = ACCENT_TONE_RANGE;
                    accent_tone(spec.accent, from + random.unit() * (to - from))
                } else {
                    random.pick(&GRAYS)
                };
                let at = Rect {
                    x,
                    y,
                    width: wide,
                    height: BAR_HEIGHT,
                };
                bars.push(Stripe {
                    at,
                    color,
                    opacity,
                    accented,
                });
            }
            x += wide + BAR_GAP;
            if random.unit() < ROW_BREAK_PROBABILITY {
                break;
            }
        }
    }
    Layout { bars, logo, clear }
}

/// A bar's left, top, width and height on the physical pixel grid: edges on
/// whole pixels, and every bar equally high.
pub fn snapped(at: Rect, factor: f64) -> (i32, i32, i32, i32) {
    let on = |value: f64| (value * factor).round() as i32;
    let (left, top) = (on(at.x), on(at.y));
    let width = (on(at.x + at.width) - left).max(1);
    (left, top, width, on(at.height).max(1))
}

fn rounded(cr: &cairo::Context, (x, y, w, h): (i32, i32, i32, i32), radius: f64) {
    use std::f64::consts::{FRAC_PI_2, PI};
    let (x, y, w, h) = (f64::from(x), f64::from(y), f64::from(w), f64::from(h));
    let r = radius.min(w / 2.0).min(h / 2.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -FRAC_PI_2, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, FRAC_PI_2);
    cr.arc(x + r, y + h - r, r, FRAC_PI_2, PI);
    cr.arc(x + r, y + r, r, PI, 3.0 * FRAC_PI_2);
    cr.close_path();
}

fn set_color(cr: &cairo::Context, [r, g, b]: [u8; 3], alpha: f64) {
    let part = |c: u8| f64::from(c) / 255.0;
    cr.set_source_rgba(part(r), part(g), part(b), alpha);
}

/// The background and the bars, in physical pixels.
fn paint_field(cr: &cairo::Context, spec: &Spec, layout: &Layout) -> Option<()> {
    set_color(cr, BACKGROUND, 1.0);
    cr.paint().ok()?;
    let factor = spec.factor();
    for bar in &layout.bars {
        set_color(cr, bar.color, bar.opacity);
        rounded(cr, snapped(bar.at, factor), BAR_RADIUS * factor);
        cr.fill().ok()?;
    }
    Some(())
}

fn paint_logo(cr: &cairo::Context, spec: &Spec, layout: &Layout) -> Option<()> {
    let (left, top, width, _) = snapped(layout.logo, spec.factor());
    let svg = logo::source(Lockup::Horizontal, Scheme::OnDark);
    let svg = logo::recolor(svg, Scheme::OnDark, Accent::Custom(spec.accent)).ok()?;
    let drawn = crate::logo::rasterize(&svg, width as u32)?;
    cr.set_source_pixbuf(&drawn, f64::from(left), f64::from(top));
    cr.paint().ok()
}

/// A surface's physical pixels, from its logical size and its scale.
pub fn physical((width, height): (i32, i32), scale: f64) -> (u32, u32) {
    let side = |logical: i32| (f64::from(logical) * scale).round().max(1.0) as u32;
    (side(width), side(height))
}

/// What `paint` draws on a surface of this size.
fn canvas(
    width: u32,
    height: u32,
    paint: impl FnOnce(&cairo::Context) -> Option<()>,
) -> Option<Canvas> {
    let mut surface = cairo::ImageSurface::create(
        cairo::Format::Rgb24,
        i32::try_from(width).ok()?,
        i32::try_from(height).ok()?,
    )
    .ok()?;
    {
        let cr = cairo::Context::new(&surface).ok()?;
        paint(&cr)?;
    }
    surface.flush();
    let stride = usize::try_from(surface.stride()).ok()?;
    let pixels = surface.data().ok()?;
    let row = width as usize;
    let mut data = vec![0; row * height as usize * 3];
    for (from, to) in pixels.chunks(stride).zip(data.chunks_mut(row * 3)) {
        for (pixel, rgb) in from
            .as_chunks::<4>()
            .0
            .iter()
            .zip(to.as_chunks_mut::<3>().0)
        {
            let [b, g, r, _] = u32::from_ne_bytes(*pixel).to_le_bytes();
            *rgb = [r, g, b];
        }
    }
    Some(Canvas {
        width,
        height,
        data,
    })
}

/// A copy of `small` as a surface of cairo's.
fn surface_of(small: &Canvas) -> Option<cairo::ImageSurface> {
    let (width, height) = (
        i32::try_from(small.width).ok()?,
        i32::try_from(small.height).ok()?,
    );
    let mut surface = cairo::ImageSurface::create(cairo::Format::Rgb24, width, height).ok()?;
    let stride = usize::try_from(surface.stride()).ok()?;
    {
        let mut pixels = surface.data().ok()?;
        let rows = small.data.chunks(small.width as usize * 3);
        for (from, to) in rows.zip(pixels.chunks_mut(stride)) {
            for (rgb, pixel) in from
                .as_chunks::<3>()
                .0
                .iter()
                .zip(to.as_chunks_mut::<4>().0)
            {
                let [r, g, b] = *rgb;
                *pixel = u32::from_le_bytes([b, g, r, 0]).to_ne_bytes();
            }
        }
    }
    Some(surface)
}

/// Draws it. `None` without an SVG loader for the logo, or without the memory.
pub fn render(spec: &Spec) -> Option<Canvas> {
    let layout = layout(spec);
    canvas(spec.width, spec.height, |cr| {
        paint_field(cr, spec, &layout)?;
        paint_logo(cr, spec, &layout)
    })
}

/// Logical pixels to a side of a pixel of the softened field.
const SOFT_PIXEL: f64 = 2.0;
/// The box blurs over it: together about a Gaussian with a deviation of half
/// the radius.
const SOFT_RADII: [usize; 3] = [2, 2, 3];
/// The most light a pixel of the softened field has, as WCAG's relative
/// luminance, so that white words keep 4.5 to 1 over it wherever they are. The
/// grays are far below; only the brightest accent bars reach it.
pub const LUMINANCE_CEILING: f64 = 0.17;

/// Takes the light above [`LUMINANCE_CEILING`] out of a color, keeping its hue.
fn capped(canvas: &mut Canvas) {
    let linear: [f64; 256] = std::array::from_fn(|part| contrast::linear(part as u8));
    for pixel in canvas.data.as_chunks_mut::<3>().0 {
        let [r, g, b] = pixel.map(|part| linear[usize::from(part)]);
        let light = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        if light > LUMINANCE_CEILING {
            let by = LUMINANCE_CEILING / light;
            // Rounded down, so as to stay under.
            *pixel = [r, g, b].map(|part| {
                linear
                    .partition_point(|&value| value <= part * by)
                    .saturating_sub(1) as u8
            });
        }
    }
}

/// The bars alone as the lock and login screens have them, a pixel to two
/// logical ones: softened, and no brighter than words can be read on.
pub fn blurred_field(spec: &Spec) -> Option<Canvas> {
    let factor = SOFT_PIXEL * spec.factor();
    let side = |physical: u32| (f64::from(physical) / factor).round().max(1.0) as u32;
    let (width, height) = (side(spec.width), side(spec.height));
    let layout = layout(spec);
    let mut small = canvas(width, height, |cr| {
        cr.scale(1.0 / factor, 1.0 / factor);
        paint_field(cr, spec, &layout)
    })?;
    backdrop::blur(&mut small, &SOFT_RADII);
    capped(&mut small);
    Some(small)
}

/// For the lock and login screens: [`blurred_field`] at the screen's size, and
/// over it the logo, sharp, where the desktop has it.
pub fn render_blurred(spec: &Spec) -> Option<Canvas> {
    let small = blurred_field(spec)?;
    let soft = surface_of(&small)?;
    let layout = layout(spec);
    canvas(spec.width, spec.height, |cr| {
        cr.save().ok()?;
        cr.scale(
            f64::from(spec.width) / f64::from(small.width),
            f64::from(spec.height) / f64::from(small.height),
        );
        cr.set_source_surface(&soft, 0.0, 0.0).ok()?;
        cr.source().set_filter(cairo::Filter::Bilinear);
        cr.source().set_extend(cairo::Extend::Pad);
        cr.paint().ok()?;
        cr.restore().ok()?;
        paint_logo(cr, spec, &layout)
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use gtk::gdk::gdk_pixbuf::{Colorspace, Pixbuf};

    use super::*;

    fn spec(width: u32, height: u32, scale: f64) -> Spec {
        Spec::new((width, height), scale, DEFAULT_SEED, Accent::default())
    }

    fn rows(layout: &Layout) -> usize {
        let mut rows: Vec<i64> = layout.bars.iter().map(|b| b.at.y as i64).collect();
        rows.dedup();
        rows.len()
    }

    #[test]
    fn the_same_spec_gives_the_same_picture_and_a_seed_another() {
        let one = spec(1920, 1080, 1.0);
        assert_eq!(layout(&one), layout(&one));
        assert_eq!(render(&spec(320, 200, 1.0)), render(&spec(320, 200, 1.0)));
        let other = Spec { seed: 4, ..one };
        assert_ne!(layout(&one).bars, layout(&other).bars);
        // The accent changes colors alone.
        let blue = Spec {
            accent: [0, 0, 255],
            ..one
        };
        let at = |spec: &Spec| layout(spec).bars.iter().map(|b| b.at).collect::<Vec<_>>();
        assert_eq!(at(&one), at(&blue));
    }

    #[test]
    fn density_follows_logical_size_and_not_scale() {
        // The same logical size at three scales.
        let one = layout(&spec(1920, 1080, 1.0));
        assert_eq!(layout(&spec(3840, 2160, 2.0)), one);
        assert_eq!(layout(&spec(2400, 1350, 1.25)), one);
        let larger = layout(&spec(2560, 1440, 1.0));
        let smaller = layout(&spec(1280, 800, 2.0));
        assert!(rows(&larger) > rows(&one) && rows(&one) > rows(&smaller));
        assert!(larger.bars.len() > one.bars.len());
        assert!(one.bars.len() > smaller.bars.len());
        assert!(one.bars.iter().all(|b| b.at.height == BAR_HEIGHT));
        // At 1920x1080 the units are the reference's.
        assert_eq!((one.logo.width, one.logo.x), (300.0, 1580.0));
    }

    #[test]
    fn edges_are_on_whole_pixels() {
        let at = Rect {
            x: 61.0,
            y: 40.0,
            width: 110.0,
            height: BAR_HEIGHT,
        };
        assert_eq!(snapped(at, 1.0), (61, 40, 110, 12));
        assert_eq!(snapped(at, 1.25), (76, 50, 138, 15));
        assert_eq!(snapped(at, 2.0), (122, 80, 220, 24));
        // A straight edge is one color to its last pixel.
        let spec = spec(1500, 900, 1.25);
        let canvas = render(&spec).unwrap();
        let layout = layout(&spec);
        let bars = layout.bars.iter();
        let bar = bars.max_by(|a, b| a.opacity.total_cmp(&b.opacity)).unwrap();
        let (x, y, w, h) = snapped(bar.at, 1.25);
        let pixel = |x: i32, y: i32| {
            let at = (y as usize * canvas.width as usize + x as usize) * 3;
            canvas.data[at..at + 3].to_vec()
        };
        let inside = pixel(x + w / 2, y + h / 2);
        assert_eq!(pixel(x + w / 2, y), inside);
        assert_eq!(pixel(x + w / 2, y + h - 1), inside);
        assert_eq!(pixel(x, y + h / 2), inside);
        assert_eq!(pixel(x + w / 2, y - 1), BACKGROUND);
        assert_eq!(pixel(x - 1, y + h / 2), BACKGROUND);
    }

    fn sizes() -> Vec<Spec> {
        [
            (1280, 800, 2.0),
            (1280, 800, 1.0),
            (1920, 1200, 1.25),
            (1920, 1080, 1.0),
            (2560, 1440, 1.0),
            (3840, 2160, 2.0),
            (3440, 1440, 1.0),
            (1080, 1920, 1.0),
            (400, 300, 1.0),
        ]
        .into_iter()
        .map(|(w, h, s)| spec(w, h, s))
        .collect()
    }

    #[test]
    fn the_logo_is_bottom_right_and_no_bar_is_near_it() {
        for plain in sizes() {
            for reserved in [(0, 0), (32, 0), (0, 32), (32, 32), (48, 64)] {
                let spec = plain.reserving(reserved);
                let layout = layout(&spec);
                let width = f64::from(spec.width) / spec.factor();
                let height = f64::from(spec.height) / spec.factor();
                let logo = layout.logo;
                let shrunk = logo.width / LOGO_WIDTH;
                let usable = width - f64::from(reserved.0);
                if usable >= LOGO_WIDTH / LOGO_MOST_WIDTH {
                    assert_eq!(logo.width, LOGO_WIDTH, "{spec:?}");
                } else {
                    assert!(logo.width < LOGO_WIDTH, "{spec:?}");
                    assert!(logo.width >= LOGO_LEAST_WIDTH, "{spec:?}");
                    let most = (usable * LOGO_MOST_WIDTH).max(LOGO_LEAST_WIDTH);
                    assert!(logo.width <= most + 1e-9, "{spec:?}");
                }
                let clear_x = logo.x - layout.clear.0;
                let clear_y = logo.y - layout.clear.1;
                assert!((clear_x - LOGO_CLEAR_X * shrunk).abs() < 1e-9);
                assert!((clear_y - LOGO_CLEAR_Y * shrunk).abs() < 1e-9);
                let right = width - f64::from(reserved.0) - (logo.x + logo.width);
                let below = height - f64::from(reserved.1) - (logo.y + logo.height);
                assert!((right - LOGO_MARGIN_RIGHT * shrunk).abs() < 1e-9);
                assert!((below - LOGO_MARGIN_BOTTOM * shrunk).abs() < 1e-9);
                assert!(logo.x >= 0.0 && logo.y >= 0.0, "{spec:?}");
                for bar in &layout.bars {
                    let at = bar.at;
                    assert!(
                        at.x + at.width <= layout.clear.0 || at.y + at.height <= layout.clear.1,
                        "{spec:?} {at:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_small_screens_logo_stays_in_the_corner() {
        // The VM's 640x400: everything about the logo at the same factor.
        let layout = layout(&spec(1280, 800, 2.0));
        let logo = layout.logo;
        assert_eq!((logo.width, logo.x), (192.0, 640.0 - 25.6 - 192.0));
        assert!((400.0 - (logo.y + logo.height) - 25.6).abs() < 1e-9);
        assert!((logo.x - layout.clear.0 - 32.0).abs() < 1e-9);
        assert!((logo.y - layout.clear.1 - 25.6).abs() < 1e-9);
        // The smallest it gets, and on next to no screen at all it still fits.
        assert_eq!(logo_width(480.0), LOGO_LEAST_WIDTH);
        assert_eq!(logo_width(200.0), 100.0);
    }

    #[test]
    fn the_lock_screens_logo_keeps_to_the_side() {
        // Wide enough: the same picture as the desktop's.
        let wide = spec(1920, 1080, 1.0);
        assert_eq!(wide.clear_of_the_prompt(), wide);
        for narrow in [spec(1280, 800, 2.0), spec(1024, 768, 1.0)] {
            let kept = narrow.clear_of_the_prompt();
            let width = f64::from(kept.width) / kept.factor();
            let logo = layout(&kept).logo;
            assert!(logo.width >= SMALLEST_LOGO && logo.width < LOGO_WIDTH);
            assert!(logo.x >= width / 2.0 + COLUMN / 2.0 - 1.0, "{logo:?}");
        }
    }

    #[test]
    fn the_sequence_is_the_scripts() {
        // random.Random(3).random(), twice.
        let mut random = Random::new(3);
        assert_eq!(random.unit(), 0.23796462709189137);
        assert_eq!(random.unit(), 0.5442292252959519);
    }

    #[test]
    fn accent_tones() {
        let amber = Accent::default().rgb();
        assert_eq!(accent_tone(amber, 0.05), amber);
        assert_eq!(accent_tone([100, 100, 100], 0.2), [131, 131, 131]);
        assert_eq!(accent_tone([100, 100, 100], -0.5), [50, 50, 50]);
        let layout = layout(&spec(3840, 2160, 1.0));
        let share =
            layout.bars.iter().filter(|b| b.accented).count() as f64 / layout.bars.len() as f64;
        assert!((0.04..0.11).contains(&share), "{share}");
        for bar in &layout.bars {
            assert_eq!(!bar.accented, GRAYS.contains(&bar.color));
        }
    }

    /// The logo's left, top and width, and its distance from the right and
    /// bottom edges, on the desktop and on the lock and login screens.
    #[test]
    fn the_logos_rectangle_at_each_size() {
        for (size, scale, desktop, screens) in [
            ((1280, 800), 2.0, (192.0, 25.6), (94.0, 25.6)),
            ((1280, 800), 1.0, (300.0, 40.0), (300.0, 40.0)),
            ((1920, 1080), 1.0, (300.0, 40.0), (300.0, 40.0)),
        ] {
            let plain = spec(size.0, size.1, scale);
            for (spec, (wide, margin)) in [(plain, desktop), (plain.clear_of_the_prompt(), screens)]
            {
                let logo = layout(&spec).logo;
                let (width, height) = (
                    f64::from(spec.width) / scale,
                    f64::from(spec.height) / scale,
                );
                assert_eq!(logo.width, wide, "{spec:?}");
                assert!((width - logo.x - logo.width - margin).abs() < 1e-9);
                assert!((height - logo.y - logo.height - margin).abs() < 1e-9);
            }
        }
    }

    /// The owner's script at 1920x1080 (`data/wallpaper/reference/`), as x, y,
    /// width, color and opacity of each bar. With its paddings and margins the
    /// port gives its 220 bars; halfling's own differ in those numbers, and in
    /// the rows being fitted between the paddings.
    #[test]
    fn with_the_scripts_insets_the_bars_are_the_owners_scripts() {
        let script = Insets {
            side: 60.0,
            top: 40.0,
            bottom: 20.0,
            logo: (90.0, 80.0),
            fitted: false,
        };
        let ours: Vec<String> = arrange(&spec(1920, 1080, 1.0), script)
            .bars
            .iter()
            .map(|bar| {
                let [r, g, b] = bar.color;
                let color = if bar.accented {
                    "accent".into()
                } else {
                    format!("#{r:02x}{g:02x}{b:02x}")
                };
                let at = bar.at;
                format!("{} {} {} {color} {:.2}", at.x, at.y, at.width, bar.opacity)
            })
            .collect();
        let owners: Vec<&str> = include_str!("../tests/owners-bars-1920x1080.txt")
            .lines()
            .collect();
        assert_eq!(owners.len(), 220);
        assert_eq!(ours, owners);
    }

    /// 16 from every edge, or from a shell bar there: the first and last row
    /// exactly, no bar outside, and up to 1920 wide some bar at the right side.
    #[test]
    fn the_field_is_16_from_the_edges_and_a_bar() {
        let mut bars = vec![[0; 4]];
        for edge in 0..4 {
            let mut one = [0; 4];
            one[edge] = 32;
            bars.push(one);
        }
        for plain in sizes() {
            for &edges in &bars {
                let spec = plain.beside_bar(edges);
                let width = f64::from(spec.width) / spec.factor();
                let height = f64::from(spec.height) / spec.factor();
                let small = logo_width(width - f64::from(edges[2])) / LOGO_WIDTH;
                let pad = SIDE_PADDING * small;
                let [left, top, right, bottom] = edges.map(f64::from);
                let layout = layout(&spec);
                for bar in &layout.bars {
                    let at = bar.at;
                    assert!(at.x >= left + pad - 1e-9, "{spec:?} {at:?}");
                    assert!(at.x + at.width <= width - right - pad + 0.5);
                    assert!(at.y >= top + pad - 1e-9);
                    assert!(at.y + at.height <= height - bottom - pad + 1e-9);
                }
                let rows = row_tops(top + pad, height - bottom - pad, true);
                assert!((rows[0] - top - pad).abs() < 1e-9);
                let last = rows[rows.len() - 1] + BAR_HEIGHT;
                assert!((height - bottom - pad - last).abs() < 1e-9);
                let pitch = rows[1] - rows[0];
                assert!((ROW_PITCH..ROW_PITCH + 2.5).contains(&pitch), "{pitch}");
                // Rows end where they like, and on the widest screens all of
                // them may before the edge.
                let reaches = layout
                    .bars
                    .iter()
                    .any(|b| width - right - pad - b.at.x - b.at.width < 30.0);
                assert!(reaches || width > 1920.0, "{spec:?}");
            }
        }
    }

    #[test]
    fn blurred_the_bars_are_soft_and_the_logo_is_not() {
        let spec = spec(1280, 800, 1.0);
        let sharp = render(&spec).unwrap();
        let soft = render_blurred(&spec).unwrap();
        assert_eq!((soft.width, soft.height), (sharp.width, sharp.height));
        let (left, top, width, height) = snapped(layout(&spec).logo, 1.0);
        let pixel = |canvas: &Canvas, x: i32, y: i32| {
            let at = (y as usize * canvas.width as usize + x as usize) * 3;
            [canvas.data[at], canvas.data[at + 1], canvas.data[at + 2]]
        };
        // The logo's own pixels are as on the desktop, undimmed.
        let mut solid = 0;
        for y in top..top + height {
            for x in left..left + width {
                let drawn = pixel(&sharp, x, y);
                // Opaque, not an edge: the wordmark's white.
                if drawn.iter().all(|&part| part > 225) {
                    assert!(pixel(&soft, x, y)[0].abs_diff(drawn[0]) <= 2);
                    solid += 1;
                }
            }
        }
        assert!(solid > 1000, "{solid}");
        // Elsewhere no edge is crisp, but the rows are still there: down the
        // screen the light comes and goes with them.
        let sharpest = |canvas: &Canvas| {
            let mut most = 0;
            for y in 0..799 {
                for x in 0..1279 {
                    if x >= left - 1 && y >= top - 1 && x <= left + width && y <= top + height {
                        continue;
                    }
                    let here = pixel(canvas, x, y);
                    for next in [pixel(canvas, x + 1, y), pixel(canvas, x, y + 1)] {
                        most = most.max(here[0].abs_diff(next[0]));
                    }
                }
            }
            most
        };
        let (crisp, softened) = (sharpest(&sharp), sharpest(&soft));
        assert!(crisp > 100, "{crisp}");
        assert!(softened <= 20, "{softened}");
        let bar = layout(&spec)
            .bars
            .into_iter()
            .filter(|bar| bar.accented)
            .max_by(|a, b| a.opacity.total_cmp(&b.opacity))
            .unwrap();
        let (x, y, w, h) = snapped(bar.at, 1.0);
        let middle = pixel(&soft, x + w / 2, y + h / 2)[0];
        // Between this row and the next.
        let between = pixel(&soft, x + w / 2, y + h + 7)[0];
        assert!(middle > between + 30, "{middle} {between}");
    }

    /// Whatever the accent, no pixel of the softened field is lighter than the
    /// ceiling, white included.
    #[test]
    fn the_softened_field_is_never_too_light_for_white_words() {
        for accent in [[255; 3], [245, 165, 36], [249, 240, 107], [0, 71, 255]] {
            let spec = Spec {
                accent,
                ..spec(1920, 1080, 1.0)
            };
            let field = blurred_field(&spec).unwrap();
            for &pixel in field.data.as_chunks::<3>().0 {
                assert!(contrast::luminance(pixel) <= LUMINANCE_CEILING, "{pixel:?}");
            }
        }
        const { assert!(1.05 / (LUMINANCE_CEILING + 0.05) >= 4.5) }
    }

    /// One small drawing, kept beside the test. `HALFLING_UPDATE_GOLDEN=1`
    /// draws it anew.
    #[test]
    fn the_small_picture_is_as_kept() {
        let golden = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/wallpaper-480x300.png");
        let drawn = render(&spec(480, 300, 1.0)).unwrap();
        if std::env::var_os("HALFLING_UPDATE_GOLDEN").is_some() {
            std::fs::create_dir_all(golden.parent().unwrap()).unwrap();
            let pixbuf = Pixbuf::from_mut_slice(
                drawn.data.clone(),
                Colorspace::Rgb,
                false,
                8,
                480,
                300,
                480 * 3,
            );
            pixbuf.savev(&golden, "png", &[]).unwrap();
        }
        let kept = Pixbuf::from_file(&golden).unwrap();
        assert_eq!((kept.width(), kept.height()), (480, 300));
        let kept = kept.read_pixel_bytes();
        // Curved edges may differ by a little from one library to the next.
        let far = drawn
            .data
            .iter()
            .zip(kept.iter())
            .filter(|(a, b)| a.abs_diff(**b) > 3)
            .count();
        assert!(
            far < drawn.data.len() / 500,
            "{far} of {}",
            drawn.data.len()
        );
    }
}
