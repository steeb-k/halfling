//! Reading pictures that may be anything at all, and putting one on a screen.
//! Nothing here needs a display, and everything may block or take much memory
//! for a moment: not for the main loop.

use std::cell::Cell;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Read as _};
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::Path;
use std::rc::Rc;

use gtk::gdk::gdk_pixbuf::{Colorspace, InterpType, Pixbuf, PixbufLoader};
use gtk::gdk::{self, prelude::*};
use gtk::glib;
use halfling_config::wallpaper::Fit;

/// What is refused, before it can take much memory or time.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Of the file.
    pub bytes: u64,
    pub side: u32,
    pub pixels: u64,
}

/// For a wallpaper: beyond any camera, short of exhausting the machine.
pub const WALLPAPER: Limits = Limits {
    bytes: 64 << 20,
    side: 32768,
    pixels: 64_000_000,
};

/// What gdk-pixbuf may be asked to read. It has loaders for more, which see
/// little use and are left alone.
const FORMATS: [&str; 7] = ["png", "jpeg", "gif", "tiff", "bmp", "svg", "webp"];

/// File name extensions of pictures.
const EXTENSIONS: [(&str, &str); 10] = [
    ("png", "png"),
    ("jpg", "jpeg"),
    ("jpeg", "jpeg"),
    ("svg", "svg"),
    ("svgz", "svg"),
    ("tif", "tiff"),
    ("tiff", "tiff"),
    ("gif", "gif"),
    ("bmp", "bmp"),
    ("webp", "webp"),
];

/// The extensions of the pictures this machine can read: what gdk-pixbuf has a
/// loader for, of those halfling allows.
pub fn extensions() -> Vec<&'static str> {
    let loaders: Vec<String> = Pixbuf::formats()
        .iter()
        .filter_map(|format| format.name())
        .map(|name| name.to_string())
        .collect();
    EXTENSIONS
        .iter()
        .filter(|(_, format)| loaders.iter().any(|loader| loader == format))
        .map(|(extension, _)| *extension)
        .collect()
}

/// Why a picture is not shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unusable {
    Missing,
    NotAFile,
    TooLarge,
    TooManyPixels,
    Unreadable(String),
    Broken,
    TooSlow,
}

impl fmt::Display for Unusable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => f.write_str("there is no such file"),
            Self::NotAFile => f.write_str("it is not a file"),
            Self::TooLarge => f.write_str("the file is too large"),
            Self::TooManyPixels => f.write_str("the picture has too many pixels"),
            Self::Unreadable(error) => write!(f, "it cannot be read: {error}"),
            Self::Broken => f.write_str("it is not a picture that can be read"),
            Self::TooSlow => f.write_str("it takes too long to draw"),
        }
    }
}

/// What tells one content of a file from another without reading it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Stamp {
    pub size: u64,
    pub modified: (i64, i64),
    pub inode: u64,
}

impl Stamp {
    fn of(found: &fs::Metadata) -> Self {
        Self {
            size: found.len(),
            modified: (found.mtime(), found.mtime_nsec()),
            inode: found.ino(),
        }
    }
}

/// The stamp of the file at `path`, links followed; `None` if there is no
/// ordinary file there.
pub fn stamp(path: &Path) -> Option<Stamp> {
    let found = fs::metadata(path).ok()?;
    found.is_file().then(|| Stamp::of(&found))
}

/// The contents of an ordinary file of at most `most` bytes. A FIFO or a
/// device is refused without waiting on it.
pub fn read_file(path: &Path, most: u64) -> Result<(Vec<u8>, Stamp), Unusable> {
    let failed = |error: io::Error| match error.kind() {
        io::ErrorKind::NotFound => Unusable::Missing,
        _ => Unusable::Unreadable(error.to_string()),
    };
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .map_err(failed)?;
    let found = file.metadata().map_err(failed)?;
    if !found.is_file() {
        return Err(Unusable::NotAFile);
    }
    if found.len() > most {
        return Err(Unusable::TooLarge);
    }
    let mut data = Vec::with_capacity(found.len() as usize);
    // It may grow while it is read.
    file.take(most + 1).read_to_end(&mut data).map_err(failed)?;
    if data.len() as u64 > most {
        return Err(Unusable::TooLarge);
    }
    Ok((data, Stamp::of(&found)))
}

/// A decoded picture, perhaps smaller than it is.
#[derive(Debug)]
pub struct Decoded {
    pub pixbuf: Pixbuf,
    /// The picture's own size, turned as it is to be seen.
    pub natural: (u32, u32),
}

/// How large to decode a picture of this size, as a factor; the flag says it
/// is drawn from shapes and loses nothing by growing.
pub type ScaleFor = Box<dyn Fn(u32, u32, bool) -> f64>;

fn fits(limits: Limits, width: u32, height: u32) -> bool {
    width <= limits.side
        && height <= limits.side
        && u64::from(width) * u64::from(height) <= limits.pixels
}

/// The largest factor that keeps a picture of this size inside the limits.
fn most_scale(limits: Limits, width: u32, height: u32) -> f64 {
    let (width, height) = (f64::from(width), f64::from(height));
    (limits.pixels as f64 / (width * height))
        .sqrt()
        .min(f64::from(limits.side) / width.max(height))
}

/// Decodes `data`, going by what is in it. `svg` says that the name promises
/// an SVG, which cannot always be told from its start.
pub fn decode(
    data: &[u8],
    svg: bool,
    limits: Limits,
    scale: ScaleFor,
) -> Result<Decoded, Unusable> {
    let scale = Rc::new(scale);
    let first = load(PixbufLoader::new(), data, limits, scale.clone());
    match first {
        Err(Unusable::Broken) if svg => match PixbufLoader::with_type("svg") {
            Ok(loader) => load(loader, data, limits, scale),
            Err(_) => Err(Unusable::Broken),
        },
        other => other,
    }
}

fn load(
    loader: PixbufLoader,
    data: &[u8],
    limits: Limits,
    scale: Rc<ScaleFor>,
) -> Result<Decoded, Unusable> {
    let refused: Rc<Cell<Option<bool>>> = Rc::default();
    let natural: Rc<Cell<(u32, u32)>> = Rc::default();
    let (stop, seen) = (refused.clone(), natural.clone());
    loader.connect_size_prepared(move |loader, width, height| {
        let (width, height) = (width.max(0) as u32, height.max(0) as u32);
        let format = loader.format().and_then(|format| format.name());
        let format = format.as_deref().unwrap_or_default();
        // No size stops the loading before the pixels are made room for.
        if !FORMATS.contains(&format) {
            stop.set(Some(false));
            loader.set_size(0, 0);
            return;
        }
        if width == 0 || height == 0 || !fits(limits, width, height) {
            stop.set(Some(true));
            loader.set_size(0, 0);
            return;
        }
        seen.set((width, height));
        let vector = format == "svg";
        let mut factor = scale(width, height, vector);
        // These can ask to be turned a quarter.
        if matches!(format, "jpeg" | "tiff") {
            factor = factor.max(scale(height, width, vector));
        }
        let factor = if vector {
            factor.min(most_scale(limits, width, height))
        } else {
            factor.min(1.0)
        };
        let side = |side: u32| ((f64::from(side) * factor).ceil() as i32).max(1);
        loader.set_size(side(width), side(height));
    });
    // In pieces, so that a refusal ends it early.
    let mut written = Ok(());
    for piece in data.chunks(64 * 1024) {
        written = loader.write(piece);
        if written.is_err() || refused.get().is_some() {
            break;
        }
    }
    // Closed whatever came of writing.
    let closed = loader.close();
    match refused.get() {
        Some(true) => return Err(Unusable::TooManyPixels),
        Some(false) => return Err(Unusable::Broken),
        None => {}
    }
    // A picture cut short is not shown.
    written.map_err(|_| Unusable::Broken)?;
    closed.map_err(|_| Unusable::Broken)?;
    // gdk-pixbuf gives out as much as there is of a file cut short.
    let format = loader.format().and_then(|format| format.name());
    if !complete(format.as_deref().unwrap_or_default(), data) {
        return Err(Unusable::Broken);
    }
    // For an animation this is the first frame.
    let pixbuf = loader.pixbuf().ok_or(Unusable::Broken)?;
    let mut natural = natural.get();
    let turned = pixbuf
        .option("orientation")
        .is_some_and(|value| matches!(value.as_str(), "5" | "6" | "7" | "8"));
    if turned {
        natural = (natural.1, natural.0);
    }
    let pixbuf = pixbuf
        .apply_embedded_orientation()
        .ok_or(Unusable::Broken)?;
    Ok(Decoded { pixbuf, natural })
}

/// Whether the end of the picture is there, for the two formats whose end is
/// easy to find. Data may follow it, as some cameras write.
fn complete(format: &str, data: &[u8]) -> bool {
    let last = |mark: &[u8]| data.windows(mark.len()).rposition(|found| found == mark);
    match format {
        "png" => last(b"IEND").is_some(),
        // The end of the image comes after the last start of its data.
        "jpeg" => last(&[0xff, 0xda])
            .is_some_and(|start| data[start..].windows(2).any(|found| found == [0xff, 0xd9])),
        _ => true,
    }
}

/// Where a picture goes on a screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    /// Screen pixels per picture pixel.
    pub scale: (f64, f64),
    /// Where the picture's corner is, which may be off the screen.
    pub origin: (f64, f64),
    /// The part of the screen the picture covers: left, top, width, height.
    pub area: (u32, u32, u32, u32),
    /// That part is repeated over the whole screen.
    pub tile: bool,
}

/// Places a picture of `image` pixels on a screen of `screen` pixels. `zoom`
/// is what one picture pixel takes up where the fit keeps the picture's own
/// size: 1, or less in a small preview of a screen.
pub fn place(fit: Fit, image: (u32, u32), screen: (u32, u32), zoom: f64) -> Placement {
    let (width, height) = (f64::from(image.0.max(1)), f64::from(image.1.max(1)));
    let (across, down) = (f64::from(screen.0), f64::from(screen.1));
    let scale = match fit {
        Fit::Fill => {
            let s = (across / width).max(down / height);
            (s, s)
        }
        Fit::Fit => {
            let s = (across / width).min(down / height);
            (s, s)
        }
        Fit::Stretch => (across / width, down / height),
        Fit::Center | Fit::Tile => (zoom, zoom),
    };
    let (w, h) = (width * scale.0, height * scale.1);
    let origin = match fit {
        Fit::Tile => (0.0, 0.0),
        // On a whole pixel, so that nothing is blurred.
        _ => (((across - w) / 2.0).floor(), ((down - h) / 2.0).floor()),
    };
    let span = |from: f64, length: f64, limit: u32| {
        let limit = f64::from(limit);
        let start = from.clamp(0.0, limit - 1.0);
        let end = (from + length).round().clamp(start + 1.0, limit);
        (start as u32, (end - start) as u32)
    };
    let (left, wide) = span(origin.0, w, screen.0);
    let (top, high) = span(origin.1, h, screen.1);
    let area = match fit {
        // Exactly the screen, whatever the rounding.
        Fit::Fill | Fit::Stretch => (0, 0, screen.0, screen.1),
        _ => (left, top, wide, high),
    };
    Placement {
        scale,
        origin,
        area,
        tile: fit == Fit::Tile,
    }
}

/// Opaque pixels, three bytes each, without padding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Canvas {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

impl Canvas {
    pub fn plain(width: u32, height: u32, color: [u8; 3]) -> Self {
        let data = color.repeat(width as usize * height as usize);
        Self {
            width,
            height,
            data,
        }
    }

    pub fn texture(&self) -> gdk::Texture {
        gdk::MemoryTexture::new(
            self.width as i32,
            self.height as i32,
            gdk::MemoryFormat::R8g8b8,
            &glib::Bytes::from(&self.data),
            self.width as usize * 3,
        )
        .upcast()
    }

    fn of(pixbuf: &Pixbuf) -> Self {
        let (width, height) = (pixbuf.width() as usize, pixbuf.height() as usize);
        let stride = pixbuf.rowstride() as usize;
        let bytes = pixbuf.read_pixel_bytes();
        let mut data = Vec::with_capacity(width * height * 3);
        for row in bytes.chunks(stride).take(height) {
            data.extend_from_slice(&row[..width * 3]);
        }
        Self {
            width: width as u32,
            height: height as u32,
            data,
        }
    }
}

/// Draws the picture onto a screen's worth of `color`. `None` if there is no
/// memory for it.
pub fn compose(
    picture: &Decoded,
    fit: Fit,
    screen: (u32, u32),
    color: [u8; 3],
    zoom: f64,
) -> Option<Canvas> {
    let (across, down) = (screen.0.max(1), screen.1.max(1));
    let target = Pixbuf::new(Colorspace::Rgb, false, 8, across as i32, down as i32)?;
    let [r, g, b] = color;
    target.fill(u32::from_be_bytes([r, g, b, 0xff]));
    let placed = place(fit, picture.natural, (across, down), zoom);
    let source = &picture.pixbuf;
    // From the decoded pixels, which may be fewer than the picture's own.
    let per_pixel =
        |scale: f64, natural: u32, decoded: i32| scale * f64::from(natural) / f64::from(decoded);
    let (left, top, wide, high) = placed.area;
    source.composite(
        &target,
        left as i32,
        top as i32,
        wide as i32,
        high as i32,
        placed.origin.0,
        placed.origin.1,
        per_pixel(placed.scale.0, picture.natural.0, source.width()),
        per_pixel(placed.scale.1, picture.natural.1, source.height()),
        InterpType::Bilinear,
        255,
    );
    if placed.tile {
        // What is there is copied, twice as much each time.
        let mut done = wide;
        while done < across {
            let more = done.min(across - done);
            target.copy_area(0, 0, more as i32, high as i32, &target, done as i32, 0);
            done += more;
        }
        let mut done = high;
        while done < down {
            let more = done.min(down - done);
            target.copy_area(0, 0, across as i32, more as i32, &target, 0, done as i32);
            done += more;
        }
    }
    Some(Canvas::of(&target))
}

/// A screen showing the file at `path`, and the stamp of what was read. The
/// canvas has the screen's size whatever the file's.
pub fn render(
    path: &Path,
    fit: Fit,
    screen: (u32, u32),
    color: [u8; 3],
    zoom: f64,
) -> Result<(Canvas, Stamp), Unusable> {
    let (data, stamp) = read_file(path, WALLPAPER.bytes)?;
    let svg = path.extension().is_some_and(|extension| {
        extension.eq_ignore_ascii_case("svg") || extension.eq_ignore_ascii_case("svgz")
    });
    let picture = decode(
        &data,
        svg,
        WALLPAPER,
        Box::new(move |width, height, _| {
            let placed = place(fit, (width, height), screen, zoom);
            placed.scale.0.max(placed.scale.1)
        }),
    )?;
    drop(data);
    let canvas = compose(&picture, fit, screen, color, zoom).ok_or(Unusable::TooManyPixels)?;
    Ok((canvas, stamp))
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::PathBuf;

    use super::*;

    pub(crate) struct Temp(pub PathBuf);

    impl Temp {
        pub(crate) fn new(name: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("halfling-picture-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const RED: [u8; 3] = [255, 0, 0];
    const BLUE: [u8; 3] = [0, 0, 255];

    fn png(width: u32, height: u32) -> Vec<u8> {
        let pixbuf = Pixbuf::new(Colorspace::Rgb, false, 8, width as i32, height as i32).unwrap();
        pixbuf.fill(0xff00_00ff);
        pixbuf.save_to_bufferv("png", &[]).unwrap()
    }

    fn at(canvas: &Canvas, x: u32, y: u32) -> [u8; 3] {
        let start = ((y * canvas.width + x) * 3) as usize;
        canvas.data[start..start + 3].try_into().unwrap()
    }

    #[test]
    fn fill_covers_and_crops_from_the_center() {
        let placed = place(Fit::Fill, (300, 100), (101, 77), 1.0);
        assert_eq!(placed.scale, (0.77, 0.77));
        assert_eq!(placed.area, (0, 0, 101, 77));
        assert_eq!(placed.origin, (-65.0, 0.0));
        let tall = place(Fit::Fill, (33, 99), (1281, 801), 1.0);
        assert_eq!(tall.area, (0, 0, 1281, 801));
        assert!(tall.origin.1 < 0.0 && tall.origin.0 == 0.0);
    }

    #[test]
    fn fit_shows_it_whole() {
        let placed = place(Fit::Fit, (300, 100), (101, 77), 1.0);
        assert_eq!(placed.area, (0, 21, 101, 34));
        let placed = place(Fit::Fit, (10, 1000), (1281, 801), 1.0);
        assert_eq!((placed.area.1, placed.area.3), (0, 801));
        assert_eq!((placed.area.0, placed.area.2), (636, 8));
        // Very thin pictures keep a pixel.
        let placed = place(Fit::Fit, (1, 30000), (100, 100), 1.0);
        assert!(placed.area.2 >= 1);
    }

    #[test]
    fn stretch_center_and_tile() {
        let placed = place(Fit::Stretch, (3, 7), (99, 71), 1.0);
        assert_eq!(placed.scale, (33.0, 71.0 / 7.0));
        assert_eq!(placed.area, (0, 0, 99, 71));
        let small = place(Fit::Center, (10, 5), (101, 77), 1.0);
        assert_eq!(small.area, (45, 36, 10, 5));
        let large = place(Fit::Center, (500, 500), (101, 77), 1.0);
        assert_eq!((large.area, large.scale), ((0, 0, 101, 77), (1.0, 1.0)));
        assert!(large.origin.0 < 0.0);
        let tiled = place(Fit::Tile, (10, 5), (101, 77), 1.0);
        assert!(tiled.tile);
        assert_eq!(tiled.area, (0, 0, 10, 5));
        assert_eq!(place(Fit::Tile, (10, 6), (101, 77), 0.5).area, (0, 0, 5, 3));
    }

    #[test]
    fn every_fit_gives_a_screen_of_the_screens_size() {
        let dir = Temp::new("fits");
        let file = dir.0.join("red.png");
        fs::write(&file, png(30, 10)).unwrap();
        for fit in Fit::ALL {
            for screen in [(1, 1), (33, 17), (640, 401), (21, 90)] {
                let (canvas, _) = render(&file, fit, screen, BLUE, 1.0).unwrap();
                assert_eq!((canvas.width, canvas.height), screen, "{fit:?}");
                assert_eq!(canvas.data.len() as u32, screen.0 * screen.1 * 3);
            }
        }
        let (fit, _) = render(&file, Fit::Fit, (60, 60), BLUE, 1.0).unwrap();
        assert_eq!((at(&fit, 30, 2), at(&fit, 30, 30)), (BLUE, RED));
        let (fill, _) = render(&file, Fit::Fill, (60, 60), BLUE, 1.0).unwrap();
        assert_eq!((at(&fill, 0, 0), at(&fill, 59, 59)), (RED, RED));
        let (center, _) = render(&file, Fit::Center, (60, 60), BLUE, 1.0).unwrap();
        assert_eq!((at(&center, 14, 30), at(&center, 15, 30)), (BLUE, RED));
        let (tile, _) = render(&file, Fit::Tile, (101, 77), BLUE, 1.0).unwrap();
        assert!(tile.data.chunks(3).all(|pixel| pixel == RED));
    }

    #[test]
    fn hostile_files_are_refused() {
        let dir = Temp::new("hostile");
        let write = |name: &str, data: &[u8]| {
            let path = dir.0.join(name);
            fs::write(&path, data).unwrap();
            path
        };
        let show = |path: &Path| render(path, Fit::Fill, (64, 64), BLUE, 1.0).map(|_| ());
        let good = png(64, 64);
        assert_eq!(show(&write("good.png", &good)), Ok(()));
        // What is in it counts, not its name.
        assert_eq!(show(&write("mislabeled.jpg", &good)), Ok(()));
        for (name, data) in [
            ("empty.png", &[][..]),
            ("cut.png", &good[..good.len() / 2]),
            ("header.png", &good[..24]),
            ("text.png", b"not a picture at all"),
            ("page.svg", b"<html></html>"),
            (
                "other.png",
                b"/* XPM */\nstatic char *x[] = {\"1 1 1 1\",\"a c red\",\"a\"};",
            ),
        ] {
            assert_eq!(show(&write(name, data)), Err(Unusable::Broken), "{name}");
        }
        let photo = Pixbuf::new(Colorspace::Rgb, false, 8, 64, 64).unwrap();
        photo.fill(0x1234_56ff);
        let jpeg = photo.save_to_bufferv("jpeg", &[]).unwrap();
        assert_eq!(show(&write("good.jpg", &jpeg)), Ok(()));
        let cut = &jpeg[..jpeg.len() - 8];
        assert_eq!(show(&write("cut.jpg", cut)), Err(Unusable::Broken));
        // 30000 wide is allowed while the whole stays in bounds.
        let wide = write("wide.png", &png(30000, 4));
        assert_eq!(show(&wide), Ok(()));
        // A header that promises far more than is there.
        let mut bomb = good.clone();
        bomb[16..20].copy_from_slice(&30000u32.to_be_bytes());
        bomb[20..24].copy_from_slice(&30000u32.to_be_bytes());
        let checksum = crc(&bomb[12..29]);
        bomb[29..33].copy_from_slice(&checksum.to_be_bytes());
        assert_eq!(
            show(&write("bomb.png", &bomb)),
            Err(Unusable::TooManyPixels)
        );

        assert_eq!(show(&dir.0.join("gone.png")), Err(Unusable::Missing));
        assert_eq!(show(&dir.0), Err(Unusable::NotAFile));
        let fifo = dir.0.join("fifo.png");
        let made = std::process::Command::new("mkfifo").arg(&fifo).status();
        if made.is_ok_and(|status| status.success()) {
            assert_eq!(show(&fifo), Err(Unusable::NotAFile));
        }
        let huge = dir.0.join("huge.png");
        fs::File::create(&huge)
            .unwrap()
            .set_len(WALLPAPER.bytes + 1)
            .unwrap();
        assert_eq!(show(&huge), Err(Unusable::TooLarge));
    }

    /// PNG's checksum of a chunk.
    fn crc(data: &[u8]) -> u32 {
        let mut crc = !0u32;
        for &byte in data {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xedb8_8320 & (crc & 1).wrapping_neg());
            }
        }
        !crc
    }

    /// The package's tests run with the loader; elsewhere it may be missing.
    #[test]
    fn webp_is_read_where_there_is_a_loader() {
        if !extensions().contains(&"webp") {
            assert!(std::env::var_os("HALFLING_NEEDS_WEBP").is_none());
            return;
        }
        let dir = Temp::new("webp");
        let good: &[u8] = b"RIFF\x1c\x00\x00\x00WEBPVP8L\x0f\x00\x00\x00/\x08\x80\x01\x00\x07\x10\xfd\x8f\xfe\x07\x22\xa2\xff\x01\x00";
        for (name, data, shown) in [
            ("red.webp", good, true),
            ("cut.webp", &good[..good.len() - 4], false),
            ("header.webp", &good[..16], false),
        ] {
            let path = dir.0.join(name);
            fs::write(&path, data).unwrap();
            let found = render(&path, Fit::Fill, (18, 14), BLUE, 1.0);
            assert_eq!(found.is_ok(), shown, "{name}");
            if let Ok((canvas, _)) = found {
                assert_eq!(at(&canvas, 9, 7), RED);
            }
        }
    }

    #[test]
    fn the_extensions_are_of_loaders_that_are_there() {
        let found = extensions();
        assert!(
            found.contains(&"png") && found.contains(&"jpg"),
            "{found:?}"
        );
    }
}
