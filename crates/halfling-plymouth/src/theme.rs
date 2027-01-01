//! The theme's files: the images, the script with the numbers that go with
//! them, and the `.plymouth` file.

use std::fs;
use std::io::Cursor;

use cairo::{Context, Format, ImageSurface};
use halfling_config::Accent;
use halfling_config::logo::{self, Lockup, Scheme};

use crate::art::{self, Rect, Rgb};
use crate::motion;

pub type Error = Box<dyn std::error::Error>;

/// The mark's file, whose rectangles every drawing is made from.
const ICON: &str = include_str!("../../../data/logo/halfling-icon-on-dark.svg");
const SCRIPT: &str = include_str!("theme.script");

/// The mark's height on screen at scale 1, in pixels.
pub const MARK_HEIGHT: u32 = 96;
/// The mark's height in its own units, and in the horizontal lockup's.
const UNITS: f64 = 188.0;
const LOCKUP_UNITS: f64 = 120.0;
/// The scales images are made for.
pub const SCALES: [u32; 3] = [1, 2, 3];
/// The entry box and a bullet at scale 1.
const ENTRY: (u32, u32) = (320, 40);
const BULLET: u32 = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Variant {
    Dark,
    Light,
}

impl Variant {
    pub fn parse(text: &str) -> Result<Self, String> {
        match text {
            "dark" => Ok(Self::Dark),
            "light" => Ok(Self::Light),
            _ => Err(format!("\"{text}\" is not a variant: dark or light")),
        }
    }

    fn scheme(self) -> Scheme {
        match self {
            Self::Dark => Scheme::OnDark,
            Self::Light => Scheme::OnLight,
        }
    }

    /// The wallpaper's near black, or libadwaita's light window.
    pub fn background(self) -> Rgb {
        match self {
            Self::Dark => [0x0b, 0x0c, 0x0f],
            Self::Light => [0xfa, 0xfa, 0xfb],
        }
    }
}

/// The colors and shapes of one theme.
pub struct Look {
    pub variant: Variant,
    pub ink: Rgb,
    pub accent: Rgb,
    /// The mark's tall bar, as the file has it, in this look's ink.
    tall: Rect,
    /// The horizontal lockup, recolored, for its wordmark.
    lockup: Vec<art::Path>,
}

impl Look {
    pub fn new(variant: Variant, accent: Accent) -> Result<Self, Error> {
        let scheme = variant.scheme();
        let svg = logo::recolor(logo::source(Lockup::Horizontal, scheme), scheme, accent)
            .map_err(|fill| format!("the logo has a fill that is not known: {}", fill.0))?;
        let marked = art::rects(&svg).ok_or("the lockup's rectangles cannot be read")?;
        let lockup = art::paths(&svg).ok_or("the lockup's outlines cannot be read")?;
        let ink = marked.first().ok_or("no rectangles")?.fill;
        let accent = marked
            .iter()
            .filter(|r| r.x == 0.0)
            .max_by(|a, b| a.width.total_cmp(&b.width))
            .ok_or("no short bars")?
            .fill;
        let mut tall = art::rects(ICON)
            .and_then(|all| all.into_iter().find(|r| r.x > 0.0))
            .ok_or("the mark has no tall bar")?;
        tall.fill = ink;
        Ok(Self {
            variant,
            ink,
            accent,
            tall,
            lockup,
        })
    }

    fn mix(&self, amount: f64) -> Rgb {
        [0, 1, 2].map(|c| {
            let (from, to) = (f64::from(self.ink[c]), f64::from(self.accent[c]));
            (from + (to - from) * amount).round() as u8
        })
    }

    /// The mark with the column moved up by `offset` slots, `k` pixels to the
    /// unit.
    pub fn draw_mark(&self, cr: &Context, offset: f64, k: f64) -> Result<(), cairo::Error> {
        cr.save()?;
        cr.scale(k, k);
        cr.rectangle(0.0, 0.0, self.tall.x + self.tall.width, UNITS);
        cr.clip();
        for bar in motion::bars(offset) {
            let rect = Rect {
                x: 0.0,
                y: bar.at * motion::PITCH,
                width: bar.width,
                height: motion::BAR_HEIGHT,
                radius: motion::BAR_RADIUS,
                fill: self.mix(bar.accent),
            };
            art::fill_rect(cr, &rect, bar.opacity)?;
        }
        art::fill_rect(cr, &self.tall, 1.0)?;
        cr.restore()
    }

    /// One drawing of the animation at `scale`. All have the same size.
    pub fn frame(&self, frame: u32, scale: u32) -> Result<ImageSurface, Error> {
        let (width, height) = mark_size(scale);
        let surface = surface(width, height)?;
        let cr = Context::new(&surface)?;
        self.draw_mark(&cr, motion::offset(frame), unit(scale))?;
        drop(cr);
        Ok(surface)
    }

    /// The wordmark, and where it goes from the mark's left edge, placed as in
    /// the horizontal lockup.
    pub fn wordmark(&self, scale: u32) -> Result<(ImageSurface, u32), Error> {
        let k = f64::from(MARK_HEIGHT * scale) / LOCKUP_UNITS;
        let measure = Context::new(surface(1, 1)?)?;
        measure.scale(k, k);
        let (mut left, mut right) = (f64::MAX, 0.0_f64);
        for path in &self.lockup {
            for segment in &path.segments {
                let (x, control) = match *segment {
                    art::Segment::Move(x, _) | art::Segment::Line(x, _) => (x, x),
                    art::Segment::Quad(c, _, x, _) => (x, c),
                    art::Segment::Close => continue,
                };
                left = left.min(x.min(control));
                right = right.max(x.max(control));
            }
        }
        let from = (left * k).floor();
        let width = ((right * k).ceil() - from) as u32;
        let surface = surface(width, MARK_HEIGHT * scale)?;
        let cr = Context::new(&surface)?;
        cr.translate(-from, 0.0);
        cr.scale(k, k);
        for path in &self.lockup {
            art::fill_path(&cr, path)?;
        }
        drop(cr);
        Ok((surface, from as u32))
    }

    /// Where a passphrase's bullets and an answer's text go.
    pub fn entry(&self, scale: u32) -> Result<ImageSurface, Error> {
        let (width, height) = (ENTRY.0 * scale, ENTRY.1 * scale);
        let surface = surface(width, height)?;
        let cr = Context::new(&surface)?;
        let line = f64::from(scale) * 1.5;
        art::rounded(
            &cr,
            line / 2.0,
            line / 2.0,
            f64::from(width) - line,
            f64::from(height) - line,
            f64::from(10 * scale),
        );
        art::set_color(&cr, self.ink, 0.07);
        cr.fill_preserve()?;
        art::set_color(&cr, self.ink, 0.45);
        cr.set_line_width(line);
        cr.stroke()?;
        drop(cr);
        Ok(surface)
    }

    pub fn bullet(&self, scale: u32) -> Result<ImageSurface, Error> {
        let side = BULLET * scale;
        let surface = surface(side, side)?;
        let cr = Context::new(&surface)?;
        let half = f64::from(side) / 2.0;
        cr.arc(half, half, half, 0.0, std::f64::consts::TAU);
        art::set_color(&cr, self.ink, 1.0);
        cr.fill()?;
        drop(cr);
        Ok(surface)
    }

    /// Every file of the theme, as `(name, content)`. `directory` is where it
    /// will be installed.
    pub fn files(&self, name: &str, directory: &str) -> Result<Vec<(String, Vec<u8>)>, Error> {
        let mut files = Vec::new();
        let mut word_at = String::new();
        let mut word_width = String::new();
        for scale in SCALES {
            for frame in 0..motion::FRAMES {
                files.push((
                    format!("mark-{scale}-{frame}.png"),
                    png(&self.frame(frame, scale)?)?,
                ));
            }
            let (word, at) = self.wordmark(scale)?;
            word_at += &format!("word_at[{scale}] = {at};\n");
            word_width += &format!("word_width[{scale}] = {};\n", word.width());
            files.push((format!("word-{scale}.png"), png(&word)?));
            files.push((format!("entry-{scale}.png"), png(&self.entry(scale)?)?));
            files.push((format!("bullet-{scale}.png"), png(&self.bullet(scale)?)?));
        }
        files.push((format!("{name}.script"), self.script(&(word_at + &word_width)).into()));
        files.push((
            format!("{name}.plymouth"),
            self.descriptor(name, directory).into(),
        ));
        Ok(files)
    }

    fn script(&self, words: &str) -> String {
        let float = |color: Rgb| {
            // Plymouth cuts 255 times this down to a whole number.
            color
                .map(|c| format!("{:.5}", ((f64::from(c) + 0.5) / 255.0).min(1.0)))
                .join(", ")
        };
        let mark = mark_size(1);
        let values = [
            ("@BACKGROUND@", float(self.variant.background())),
            ("@INK@", float(self.ink)),
            ("@ACCENT@", float(self.accent)),
            ("@WORDS@", words.trim_end().to_owned()),
            ("@MARK_WIDTH@", mark.0.to_string()),
            ("@MARK_HEIGHT@", mark.1.to_string()),
            ("@ENTRY_WIDTH@", ENTRY.0.to_string()),
            ("@ENTRY_HEIGHT@", ENTRY.1.to_string()),
            ("@BULLET@", BULLET.to_string()),
            ("@FRAMES@", motion::FRAMES.to_string()),
            ("@REACH@", motion::REACH.to_string()),
            ("@STEPS@", motion::STEPS.to_string()),
            ("@REST_TICKS@", motion::REST_TICKS.to_string()),
            ("@STEP_TICKS@", motion::STEP_TICKS.to_string()),
            ("@MOVE_TICKS@", motion::MOVE_TICKS.to_string()),
            ("@LOOP_TICKS@", motion::LOOP_TICKS.to_string()),
            ("@TICKS_PER_SECOND@", motion::TICKS_PER_SECOND.to_string()),
        ];
        values
            .iter()
            .fold(SCRIPT.to_owned(), |text, (key, value)| {
                text.replace(key, value)
            })
    }

    fn descriptor(&self, name: &str, directory: &str) -> String {
        let [r, g, b] = self.variant.background();
        let [ir, ig, ib] = self.ink;
        // Escape shows the boot messages inside the theme: in its colors, and
        // larger than Plymouth's 10 points, as the theme may draw at scale 1 on
        // a dense screen.
        format!(
            "[Plymouth Theme]\n\
             Name={name}\n\
             Description=halfling's logo, with the slide of the H moving\n\
             ModuleName=script\n\
             \n\
             [script]\n\
             ImageDir={directory}\n\
             ScriptFile={directory}/{name}.script\n\
             MonospaceFont=monospace 13\n\
             ConsoleLogTextColor=0x{ir:02x}{ig:02x}{ib:02x}ff\n\
             ConsoleLogBackgroundColor=0x{r:02x}{g:02x}{b:02x}ff\n"
        )
    }

    /// Writes the theme into `directory`, and returns its size in bytes.
    pub fn write(
        &self,
        name: &str,
        directory: &std::path::Path,
        installed: &str,
    ) -> Result<usize, Error> {
        fs::create_dir_all(directory)?;
        let mut total = 0;
        for (file, content) in self.files(name, installed)? {
            total += content.len();
            fs::write(directory.join(file), content)?;
        }
        Ok(total)
    }
}

/// Pixels to the mark's unit at `scale`.
pub fn unit(scale: u32) -> f64 {
    f64::from(MARK_HEIGHT * scale) / UNITS
}

/// The size of every frame at `scale`.
pub fn mark_size(scale: u32) -> (u32, u32) {
    ((160.0 * unit(scale)).ceil() as u32, MARK_HEIGHT * scale)
}

pub fn surface(width: u32, height: u32) -> Result<ImageSurface, cairo::Error> {
    ImageSurface::create(Format::ARgb32, width as i32, height as i32)
}

pub fn png(surface: &ImageSurface) -> Result<Vec<u8>, Error> {
    let mut out = Cursor::new(Vec::new());
    surface.write_to_png(&mut out)?;
    Ok(out.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    const VARIANTS: [Variant; 2] = [Variant::Dark, Variant::Light];

    fn pixels(mut surface: ImageSurface) -> Vec<u8> {
        surface.flush();
        surface.data().unwrap().to_vec()
    }

    fn amber(variant: Variant) -> Look {
        Look::new(variant, Accent::default()).unwrap()
    }

    /// The file's rectangles, drawn one after another as it lists them.
    fn static_mark(look: &Look, k: f64, width: u32, height: u32) -> ImageSurface {
        let surface = surface(width, height).unwrap();
        let cr = Context::new(&surface).unwrap();
        cr.scale(k, k);
        for mut rect in art::rects(ICON).unwrap() {
            let orange = rect.fill == [0xf5, 0xa5, 0x24];
            rect.fill = if orange { look.accent } else { look.ink };
            art::fill_rect(&cr, &rect, 1.0).unwrap();
        }
        drop(cr);
        surface
    }

    #[test]
    fn the_rest_frame_is_the_owners_mark() {
        for variant in VARIANTS {
            let look = amber(variant);
            for scale in SCALES {
                let (width, height) = mark_size(scale);
                assert_eq!(
                    pixels(look.frame(0, scale).unwrap()),
                    pixels(static_mark(&look, unit(scale), width, height)),
                    "{variant:?} at {scale}"
                );
            }
        }
    }

    /// And that is the file as an SVG renderer draws it, but for antialiasing.
    #[test]
    fn the_mark_is_as_librsvg_draws_it() {
        let k = 4.0;
        let (width, height) = (640, 752);
        let mine = pixels(static_mark(&amber(Variant::Dark), k, width, height));
        let theirs = halfling_screen::logo::rasterize(ICON, width).expect("an SVG loader");
        assert_eq!(theirs.height(), height as i32);
        let bytes = theirs.read_pixel_bytes();
        let mut off = 0;
        for y in 0..height as usize {
            for x in 0..width as usize {
                let alpha = mine[(y * width as usize + x) * 4 + 3];
                let other = bytes[y * theirs.rowstride() as usize + x * 4 + 3];
                off += usize::from(alpha.abs_diff(other) > 64);
            }
        }
        assert!(off < 200, "{off} pixels differ");
    }

    #[test]
    fn nothing_but_the_middle_bar_touches_the_tall_one_on_screen() {
        let look = amber(Variant::Dark);
        for scale in SCALES {
            let k = unit(scale);
            // The column of pixels just left of the tall bar.
            let x = (102.0 * k).floor() as usize - 1;
            for frame in 0..motion::FRAMES {
                let surface = look.frame(frame, scale).unwrap();
                let stride = surface.stride() as usize;
                let data = pixels(surface);
                for y in 0..mark_size(scale).1 as usize {
                    if data[y * stride + x * 4 + 3] > 0 {
                        // Only where the middle slot is, give or take the
                        // bar's passing through it.
                        let at = (y as f64 + 0.5) / k;
                        assert!((66.0..=122.0).contains(&at), "frame {frame}: {at}");
                    }
                }
            }
        }
    }

    #[test]
    fn frames_have_one_size_and_are_the_same_every_time() {
        let look = amber(Variant::Dark);
        for scale in SCALES {
            for frame in 0..motion::FRAMES {
                let drawn = look.frame(frame, scale).unwrap();
                assert_eq!(
                    (drawn.width() as u32, drawn.height() as u32),
                    mark_size(scale)
                );
            }
        }
        assert_eq!(
            look.files("halfling", "/there").unwrap(),
            amber(Variant::Dark).files("halfling", "/there").unwrap()
        );
    }

    #[test]
    fn the_accent_is_put_in_and_shaded_on_light() {
        assert_eq!(amber(Variant::Dark).accent, [0xf5, 0xa5, 0x24]);
        assert_eq!(amber(Variant::Dark).ink, [0xec, 0xea, 0xe4]);
        assert_eq!(amber(Variant::Light).accent, [0xb8, 0x6e, 0x00]);
        assert_eq!(amber(Variant::Light).ink, [0x11, 0x13, 0x17]);
        for text in ["blue", "#12c0a0"] {
            let accent = Accent::parse(text).unwrap();
            let dark = Look::new(Variant::Dark, accent).unwrap();
            let light = Look::new(Variant::Light, accent).unwrap();
            assert_eq!(dark.accent, accent.rgb());
            assert_eq!(light.accent, accent.graphic_color());
            assert_ne!(
                pixels(dark.frame(0, 2).unwrap()),
                pixels(amber(Variant::Dark).frame(0, 2).unwrap())
            );
        }
    }

    /// The theme goes into the initrd.
    #[test]
    fn the_theme_is_small() {
        for variant in VARIANTS {
            let files = amber(variant).files("halfling", "/there").unwrap();
            let total: usize = files.iter().map(|(_, content)| content.len()).sum();
            assert!(total < 1_000_000, "{variant:?}: {total} bytes");
        }
    }

    #[test]
    fn the_script_has_every_number() {
        let files = amber(Variant::Dark)
            .files("halfling", "/there")
            .unwrap();
        let text = |name: &str| {
            let (_, content) = files.iter().find(|(file, _)| file == name).unwrap();
            String::from_utf8(content.clone()).unwrap()
        };
        let script = text("halfling.script");
        assert!(!script.contains('@'), "a number was not filled in");
        // The password's characters are only ever counted: the one callback
        // that is handed them is not used.
        assert!(!script.contains("SetDisplayPromptFunction"));
        assert!(!script.contains("SetKeyboardInputFunction"));
        assert!(!script.contains("SetValidateInputFunction"));
        assert!(text("halfling.plymouth").contains("ScriptFile=/there/halfling.script\n"));
    }
}
