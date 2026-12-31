//! Writes PNGs of the generated wallpaper to the directory given, to be looked
//! at. Draws into memory: no display, no window.
//!
//! `cargo run --release -p halfling-screen --example wallpaper_renders -- DIR`

use std::path::PathBuf;
use std::time::Instant;

use gtk::gdk::gdk_pixbuf::{Colorspace, Pixbuf};
use gtk::glib;
use halfling_config::Accent;
use halfling_screen::generated::{self, DEFAULT_SEED, Spec};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out = PathBuf::from(std::env::args_os().nth(1).ok_or("usage: DIRECTORY")?);
    std::fs::create_dir_all(&out)?;
    let amber = Accent::default();
    let blue = Accent::parse("blue")?;
    let spec = |width, height, scale| Spec::new((width, height), scale, DEFAULT_SEED, amber);
    let renders = [
        ("1920x1080-scale1", spec(1920, 1080, 1.0)),
        ("1280x800-scale2", spec(1280, 800, 2.0)),
        (
            "1280x800-scale2-lock",
            spec(1280, 800, 2.0).clear_of_the_prompt(),
        ),
        ("1280x800-scale1", spec(1280, 800, 1.0)),
        ("1920x1200-scale1.25", spec(1920, 1200, 1.25)),
        (
            "1920x1200-scale1.25-bar-bottom",
            spec(1920, 1200, 1.25).reserving((0, 32)),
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
        println!("{name}: {took:?}, {size} bytes");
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
