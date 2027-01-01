//! Writes PNGs of the lock and login screens to the directory given: the
//! wallpaper as they draw it, and stand-ins for the widgets over it, placed by
//! the same numbers. Also prints what was measured: the clock's size, the time
//! to draw, and the contrast of the words over the blurred wallpaper. Draws into
//! memory: no display, no window. The stand-ins need the font that halfling is
//! set to by default.
//!
//! `cargo run --release -p halfling-screen --example screen_mockups -- DIR [SEEDS]`

use std::error::Error;
use std::f64::consts::{FRAC_PI_2, PI};
use std::path::PathBuf;
use std::time::Instant;

use gtk::cairo::{self, Context, FontSlant, FontWeight};
use gtk::gdk::gdk_pixbuf::{Colorspace, Pixbuf};
use gtk::gdk::prelude::GdkCairoContextExt as _;
use gtk::glib;
use halfling_config::Accent;
use halfling_screen::generated::constants::BACKGROUND;
use halfling_screen::generated::{self, DEFAULT_SEED, Spec};
use halfling_screen::picture::Canvas;
use halfling_screen::{arrangement, contrast, corner};

const DATE: &str = "Wednesday, September 30";
const TIME: &str = "00:00";
const FONT: &str = "IBM Plex Sans";

fn pixbuf(canvas: &Canvas) -> Pixbuf {
    Pixbuf::from_bytes(
        &glib::Bytes::from(&canvas.data),
        Colorspace::Rgb,
        false,
        8,
        canvas.width as i32,
        canvas.height as i32,
        canvas.width as i32 * 3,
    )
}

fn font(cr: &Context, size: f64, weight: FontWeight) {
    cr.select_font_face(FONT, FontSlant::Normal, weight);
    cr.set_font_size(size);
}

fn white(cr: &Context, opacity: f64) {
    cr.set_source_rgba(1.0, 1.0, 1.0, opacity);
}

fn width_of(cr: &Context, text: &str) -> f64 {
    cr.text_extents(text).map_or(0.0, |e| e.x_advance())
}

/// `text` from `x`, in the middle of a line `high` from `y`.
fn words(cr: &Context, text: &str, x: f64, y: f64, high: f64) {
    let Ok(of) = cr.font_extents() else { return };
    cr.move_to(x, y + (high + of.ascent() - of.descent()) / 2.0);
    let _ = cr.show_text(text);
}

fn centered(cr: &Context, text: &str, middle: f64, y: f64, high: f64) {
    words(cr, text, middle - width_of(cr, text) / 2.0, y, high);
}

fn rounded(cr: &Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w / 2.0).min(h / 2.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -FRAC_PI_2, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, FRAC_PI_2);
    cr.arc(x + r, y + h - r, r, FRAC_PI_2, PI);
    cr.arc(x + r, y + r, r, PI, 3.0 * FRAC_PI_2);
    cr.close_path();
}

fn fill(cr: &Context, x: f64, y: f64, w: f64, h: f64, r: f64, opacity: f64) {
    white(cr, opacity);
    rounded(cr, x, y, w, h, r);
    let _ = cr.fill();
}

fn solid(cr: &Context, color: [u8; 3], x: f64, y: f64, w: f64, h: f64, r: f64) {
    let [red, green, blue] = color.map(|part| f64::from(part) / 255.0);
    cr.set_source_rgb(red, green, blue);
    rounded(cr, x, y, w, h, r);
    let _ = cr.fill();
}

/// The date's line, the time's and the size of both, as the clock's labels are.
const DATE_LINE: f64 = 26.0;
const CLOCK_GAP: f64 = 6.0;
const TIME_LINE: f64 = 125.0;

fn clock_size(cr: &Context) -> (i32, i32) {
    font(cr, 20.0, FontWeight::Bold);
    let date = width_of(cr, DATE);
    font(cr, 96.0, FontWeight::Normal);
    let time = width_of(cr, TIME);
    (
        date.max(time).ceil() as i32,
        (DATE_LINE + CLOCK_GAP + TIME_LINE) as i32,
    )
}

fn clock(cr: &Context, (x, y, w, h): (f64, f64, f64, f64), size: (i32, i32)) {
    let Ok(()) = cr.save() else { return };
    cr.translate(x, y);
    cr.scale(w / f64::from(size.0), h / f64::from(size.1));
    let middle = f64::from(size.0) / 2.0;
    white(cr, 1.0);
    font(cr, 20.0, FontWeight::Bold);
    centered(cr, DATE, middle, 0.0, DATE_LINE);
    cr.select_font_face(
        &format!("{FONT} Light"),
        FontSlant::Normal,
        FontWeight::Normal,
    );
    cr.set_font_size(96.0);
    centered(cr, TIME, middle, DATE_LINE + CLOCK_GAP, TIME_LINE);
    let _ = cr.restore();
}

#[derive(Clone, Copy, PartialEq)]
enum Screen {
    Lock,
    Login,
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Rest,
    Open,
    WrongPassword,
}

/// The column under the clock, from `top`.
fn login_column(cr: &Context, screen: Screen, state: State, width: f64, top: f64) {
    let middle = width / 2.0;
    // The lock screen's prompt has a margin of its own.
    let mut y = top + 24.0;
    white(cr, 0.22);
    cr.new_sub_path();
    cr.arc(middle, y + 48.0, 48.0, 0.0, 2.0 * PI);
    let _ = cr.fill();
    white(cr, 1.0);
    font(cr, 36.0, FontWeight::Bold);
    centered(cr, "S", middle, y, 96.0);
    y += 96.0 + 12.0;
    font(cr, 17.0, FontWeight::Bold);
    centered(cr, "steeb", middle, y, 23.0);
    y += 23.0 + 12.0;
    // Solid, with libadwaita's ring in the accent, as it has the focus.
    solid(cr, contrast::ENTRY, middle - 160.0, y, 320.0, 34.0, 6.0);
    let [r, g, b] = Accent::default().rgb().map(|part| f64::from(part) / 255.0);
    cr.set_source_rgba(r, g, b, 0.5);
    cr.set_line_width(2.0);
    rounded(cr, middle - 159.0, y + 1.0, 318.0, 32.0, 5.0);
    let _ = cr.stroke();
    font(cr, 14.5, FontWeight::Normal);
    white(cr, contrast::DIM_TEXT);
    words(cr, "Password", middle - 148.0, y, 34.0);
    y += 34.0 + 12.0;
    if state == State::WrongPassword {
        let message = "Sorry, that password is wrong";
        font(cr, 14.5, FontWeight::Normal);
        let wide = width_of(cr, message) + 16.0;
        let [r, g, b] = BACKGROUND.map(|part| f64::from(part) / 255.0);
        cr.set_source_rgba(r, g, b, contrast::MESSAGE_BACKING);
        rounded(cr, middle - wide / 2.0, y, wide, 20.0, 10.0);
        let _ = cr.fill();
        let [r, g, b] = contrast::ERROR.map(|part| f64::from(part) / 255.0);
        cr.set_source_rgb(r, g, b);
        centered(cr, message, middle, y, 20.0);
        y += 32.0;
    }
    if screen == Screen::Login {
        y += 6.0;
        let (left, row) = (middle - 160.0, 44.0);
        solid(cr, [0x1c, 0x1d, 0x20], left, y, 320.0, row * 2.0, 12.0);
        fill(cr, left, y, 320.0, row, 12.0, 0.08);
        for (at, name) in ["steeb", "Guest"].into_iter().enumerate() {
            let line = y + row * at as f64;
            white(cr, 0.22);
            cr.new_sub_path();
            cr.arc(left + 28.0, line + row / 2.0, 16.0, 0.0, 2.0 * PI);
            let _ = cr.fill();
            white(cr, 1.0);
            font(cr, 14.5, FontWeight::Normal);
            words(cr, name, left + 56.0, line, row);
        }
        y += row * 2.0 + 6.0;
        white(cr, 1.0);
        font(cr, 14.5, FontWeight::Bold);
        centered(cr, "Not listed?", middle, y, 34.0);
    }
}

fn power_icon(cr: &Context, x: f64, y: f64) {
    white(cr, 1.0);
    cr.set_line_width(2.0);
    cr.new_sub_path();
    cr.arc(x, y + 1.0, 7.0, -FRAC_PI_2 + 0.6, 3.0 * FRAC_PI_2 - 0.6);
    let _ = cr.stroke();
    cr.move_to(x, y - 9.0);
    cr.line_to(x, y);
    let _ = cr.stroke();
}

/// The corner's row, and the keyboard layout where a narrow screen has it.
/// Returns the row's left edge.
fn corner_row(cr: &Context, screen: Screen, (width, height): (f64, f64)) -> f64 {
    let narrow = corner::is_narrow(width as i32);
    let (spacing, side) = (
        f64::from(corner::spacing(narrow)),
        f64::from(corner::side(narrow)),
    );
    let (top, target) = (f64::from(corner::TOP), f64::from(corner::TARGET));
    let mut x = width - side - target;
    solid(cr, contrast::ENTRY, x, top, target, target, target / 2.0);
    power_icon(cr, x + target / 2.0, top + target / 2.0);
    font(cr, 14.5, FontWeight::Normal);
    match screen {
        Screen::Lock => {
            let text = "87%";
            x -= spacing + width_of(cr, text);
            white(cr, 1.0);
            words(cr, text, x, top, target);
            x -= 22.0;
            let middle = top + target / 2.0;
            cr.set_line_width(1.5);
            rounded(cr, x + 3.0, middle - 7.0, 10.0, 15.0, 2.0);
            let _ = cr.stroke();
            cr.rectangle(x + 5.0, middle - 4.0, 6.0, 10.0);
            cr.rectangle(x + 6.0, middle - 9.0, 4.0, 2.0);
            let _ = cr.fill();
        }
        Screen::Login => {
            let name = "halfling";
            let wide = width_of(cr, name) + 46.0;
            x -= spacing + wide;
            solid(cr, contrast::ENTRY, x, top, wide, target, 6.0);
            white(cr, 1.0);
            words(cr, name, x + 12.0, top, target);
            cr.move_to(x + wide - 22.0, top + target / 2.0 - 2.0);
            cr.line_to(x + wide - 17.0, top + target / 2.0 + 3.0);
            cr.line_to(x + wide - 12.0, top + target / 2.0 - 2.0);
            cr.set_line_width(1.5);
            let _ = cr.stroke();
        }
    }
    let layout = "English (US)";
    white(cr, 1.0);
    if narrow {
        words(cr, layout, 24.0, height - 32.0 - 20.0, 20.0);
    } else {
        x -= spacing + width_of(cr, layout);
        words(cr, layout, x, top, target);
    }
    x
}

fn mockup(
    background: &Canvas,
    scale: f64,
    screen: Screen,
    state: State,
) -> Result<Pixbuf, Box<dyn Error>> {
    let (across, down) = (background.width as i32, background.height as i32);
    let mut surface = cairo::ImageSurface::create(cairo::Format::ARgb32, across, down)?;
    {
        let cr = Context::new(&surface)?;
        cr.set_source_pixbuf(&pixbuf(background), 0.0, 0.0);
        cr.paint()?;
        cr.scale(scale, scale);
        let (width, height) = (f64::from(across) / scale, f64::from(down) / scale);
        let size = clock_size(&cr);
        let below = match screen {
            Screen::Lock => 24 + 96 + 12 + 23 + 12 + 34,
            Screen::Login => 24 + 96 + 12 + 23 + 12 + 34 + 18 + 88 + 6 + 34,
        };
        let at = arrangement(size, below, (width as i32, height as i32));
        if state == State::Rest {
            clock(&cr, at.rest, size);
        } else {
            clock(&cr, at.open, size);
            login_column(&cr, screen, state, width, f64::from(at.below));
        }
        corner_row(&cr, screen, (width, height));
    }
    surface.flush();
    let stride = surface.stride() as usize;
    let pixels = surface.data()?;
    let mut data = Vec::with_capacity((across * down * 3) as usize);
    for row in pixels.chunks(stride) {
        for pixel in row[..across as usize * 4].as_chunks::<4>().0 {
            let [b, g, r, _] = u32::from_ne_bytes(*pixel).to_le_bytes();
            data.extend([r, g, b]);
        }
    }
    Ok(pixbuf(&Canvas {
        width: across as u32,
        height: down as u32,
        data,
    }))
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut arguments = std::env::args_os().skip(1);
    let out = PathBuf::from(arguments.next().ok_or("usage: DIRECTORY [SEEDS]")?);
    let seeds: u32 = match arguments.next() {
        Some(count) => count.to_string_lossy().parse()?,
        None => 0,
    };
    std::fs::create_dir_all(&out)?;
    let amber = Accent::default();
    for (name, size, scale) in [
        ("640x400", (1280, 800), 2.0),
        ("1280x800", (1280, 800), 1.0),
        ("1920x1080", (1920, 1080), 1.0),
    ] {
        let spec = Spec::new(size, scale, DEFAULT_SEED, amber).clear_of_the_prompt();
        let background = generated::render_blurred(&spec).ok_or("cannot draw")?;
        let logo = generated::layout(&spec).logo;
        println!("{name}: logo {logo:?}");
        for (screen, who) in [(Screen::Lock, "lock"), (Screen::Login, "login")] {
            for (state, what) in [
                (State::Rest, "rest"),
                (State::Open, "active"),
                (State::WrongPassword, "wrong-password"),
            ] {
                let file = out.join(format!("{who}-{name}-{what}.png"));
                mockup(&background, scale, screen, state)?.savev(&file, "png", &[])?;
            }
        }
    }

    let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 8, 8)?;
    println!("clock: {:?}", clock_size(&Context::new(&surface)?));

    for (name, size, scale) in [
        ("1280x800@2", (1280, 800), 2.0),
        ("1920x1080@1", (1920, 1080), 1.0),
        ("3840x2160@2", (3840, 2160), 2.0),
    ] {
        let spec = Spec::new(size, scale, DEFAULT_SEED, amber);
        for (what, draw) in [
            ("desktop", generated::render as fn(&Spec) -> Option<Canvas>),
            ("blurred", generated::render_blurred),
        ] {
            let started = Instant::now();
            for _ in 0..20 {
                draw(&spec).ok_or("cannot draw")?;
            }
            println!("{name} {what}: mean of 20 {:?}", started.elapsed() / 20);
        }
    }

    println!("placeholder in the entry: {:.2}", contrast::placeholder());
    let ratio = contrast::ratio;
    for name in ["amber", "#f9f06b", "#0047ff"] {
        let accent = Accent::parse(name)?;
        let small = |seed| Spec::new((1280, 800), 2.0, seed, accent).clear_of_the_prompt();
        let field = generated::blurred_field(&small(DEFAULT_SEED)).ok_or("cannot draw")?;
        let (white, error) = contrast::worst(&field.data);
        println!("{name}, default arrangement: white {white:.2}, error {error:.2}");
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8)) as u32;
        let (mut white, mut error, mut lightest) = (f64::MAX, f64::MAX, 0.0f64);
        std::thread::scope(|scope| {
            let parts: Vec<_> = (0..threads)
                .map(|part| {
                    scope.spawn(move || {
                        let mut found = (f64::MAX, f64::MAX, 0.0f64);
                        for seed in (part..seeds).step_by(threads as usize) {
                            let field = generated::blurred_field(&small(seed))?;
                            let (white, error) = contrast::worst(&field.data);
                            let light = field
                                .data
                                .as_chunks::<3>()
                                .0
                                .iter()
                                .map(|&pixel| contrast::luminance(pixel))
                                .fold(0.0, f64::max);
                            found = (found.0.min(white), found.1.min(error), found.2.max(light));
                        }
                        Some(found)
                    })
                })
                .collect();
            for part in parts {
                if let Ok(Some(found)) = part.join() {
                    (white, error) = (white.min(found.0), error.min(found.1));
                    lightest = lightest.max(found.2);
                }
            }
        });
        if seeds > 0 {
            println!(
                "{name}, worst of {seeds}: white {white:.2}, error {error:.2}, lightest {lightest:.4}"
            );
        }
        // The controls drawn in the accent.
        let rgb = accent.rgb();
        let text = if accent.is_light() {
            [0; 3]
        } else {
            contrast::WHITE
        };
        let ring = contrast::over(rgb, 0.5, contrast::ENTRY);
        println!(
            "{name}: button label {:.2}, focus ring on the entry {:.2}, button against the lightest field {:.2}",
            ratio(text, rgb),
            ratio(ring, contrast::ENTRY),
            (contrast::luminance(rgb) + 0.05).max(lightest + 0.05)
                / (contrast::luminance(rgb) + 0.05).min(lightest + 0.05),
        );
    }
    Ok(())
}
