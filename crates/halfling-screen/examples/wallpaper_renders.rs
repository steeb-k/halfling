//! Writes PNGs of the generated wallpaper as the desktop has it to the
//! directory given, to be looked at. The lock and login screens are drawn by
//! `screen_mockups`. Draws into memory: no display, no window.
//!
//! `cargo run --release -p halfling-screen --example wallpaper_renders -- DIR`

use std::path::PathBuf;
use std::time::Instant;

use gtk::gdk::gdk_pixbuf::{Colorspace, Pixbuf};
use gtk::glib;
use halfling_config::Accent;
use halfling_screen::generated::{self, DEFAULT_SEED, Spec};
use halfling_screen::picture::Canvas;

/// A plain strip where the shell's bar would be.
fn shell_bar(canvas: &mut Canvas, spec: &Spec) {
    let factor = f64::from(spec.scale) / 120.0;
    let [left, top, right, bottom] = spec
        .inside
        .map(|edge| (f64::from(edge) * factor).round() as u32);
    let (width, height) = (canvas.width, canvas.height);
    for (at, pixel) in canvas.data.as_chunks_mut::<3>().0.iter_mut().enumerate() {
        let (x, y) = (at as u32 % width, at as u32 / width);
        if x < left || y < top || x >= width - right || y >= height - bottom {
            *pixel = [0x2e, 0x2e, 0x32];
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out = PathBuf::from(std::env::args_os().nth(1).ok_or("usage: DIRECTORY")?);
    std::fs::create_dir_all(&out)?;
    let amber = Accent::default();
    let blue = Accent::parse("blue")?;
    let spec = |width, height, scale| Spec::new((width, height), scale, DEFAULT_SEED, amber);
    let renders = [
        ("1920x1080-scale1", spec(1920, 1080, 1.0)),
        ("1280x800-scale2", spec(1280, 800, 2.0)),
        ("1280x800-scale1", spec(1280, 800, 1.0)),
        ("1920x1200-scale1.25", spec(1920, 1200, 1.25)),
        (
            "1920x1200-scale1.25-bar-bottom",
            spec(1920, 1200, 1.25).beside_bar([0, 0, 0, 32]),
        ),
        (
            "1920x1080-scale1-bar-top",
            spec(1920, 1080, 1.0).beside_bar([0, 32, 0, 0]),
        ),
        (
            "1920x1080-scale1-bar-left",
            spec(1920, 1080, 1.0).beside_bar([32, 0, 0, 0]),
        ),
        (
            "1920x1080-scale1-bar-right",
            spec(1920, 1080, 1.0).beside_bar([0, 0, 32, 0]),
        ),
        (
            "1280x800-scale2-bar-top",
            spec(1280, 800, 2.0).beside_bar([0, 32, 0, 0]),
        ),
        ("2560x1440-scale1", spec(2560, 1440, 1.0)),
        ("3840x2160-scale2", spec(3840, 2160, 2.0)),
        ("3440x1440-scale1", spec(3440, 1440, 1.0)),
        (
            "1920x1080-scale1-blue",
            Spec::new((1920, 1080), 1.0, DEFAULT_SEED, blue),
        ),
        (
            "1920x1080-scale1-seed7",
            Spec::new((1920, 1080), 1.0, 7, amber),
        ),
    ];
    for (name, spec) in renders {
        let started = Instant::now();
        let canvas = generated::render(&spec).ok_or("cannot draw: is there an SVG loader?")?;
        let took = started.elapsed();
        let mut canvas = canvas;
        shell_bar(&mut canvas, &spec);
        let pixbuf = Pixbuf::from_bytes(
            &glib::Bytes::from(&canvas.data),
            Colorspace::Rgb,
            false,
            8,
            canvas.width as i32,
            canvas.height as i32,
            canvas.width as i32 * 3,
        );
        let file = out.join(format!("{name}.png"));
        pixbuf.savev(&file, "png", &[("compression", "9")])?;
        let size = std::fs::metadata(&file)?.len();
        let bars = generated::layout(&spec).bars.len();
        println!("{name}: {took:?}, {size} bytes, {bars} bars");
    }
    // Drawn several times over, for a steadier time.
    let large = spec(3840, 2160, 2.0);
    let started = Instant::now();
    for _ in 0..10 {
        generated::render(&large).ok_or("cannot draw")?;
    }
    println!("3840x2160 mean of 10: {:?}", started.elapsed() / 10);
    Ok(())
}
