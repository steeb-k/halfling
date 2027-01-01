//! The owner's shapes, read from the supplied SVG files and drawn with cairo:
//! rounded rectangles for the mark, and the straight and quadratic segments
//! the wordmark's outlines are made of.

use std::f64::consts::{FRAC_PI_2, PI};

use cairo::Context;

pub type Rgb = [u8; 3];

/// A `<rect>` of the file, in its units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub radius: f64,
    pub fill: Rgb,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Segment {
    Move(f64, f64),
    Line(f64, f64),
    Quad(f64, f64, f64, f64),
    Close,
}

/// A `<path>` of the file.
#[derive(Debug, Clone, PartialEq)]
pub struct Path {
    pub segments: Vec<Segment>,
    pub fill: Rgb,
}

/// The value of `name` in the text of one element.
fn attribute<'a>(element: &'a str, name: &str) -> Option<&'a str> {
    let from = element.find(&format!(" {name}=\""))? + name.len() + 3;
    let length = element[from..].find('"')?;
    Some(&element[from..from + length])
}

fn color(text: &str) -> Option<Rgb> {
    let hex = text.strip_prefix('#').filter(|hex| hex.len() == 6)?;
    let [_, r, g, b] = u32::from_str_radix(hex, 16).ok()?.to_be_bytes();
    Some([r, g, b])
}

fn elements<'a>(svg: &'a str, tag: &'a str) -> impl Iterator<Item = &'a str> {
    svg.split('<')
        .filter_map(move |part| part.strip_prefix(tag))
        .filter(|rest| rest.starts_with(' '))
        .map(|rest| rest.split('>').next().unwrap_or(rest))
}

/// Every `<rect>`, in file order; `None` if one cannot be read.
pub fn rects(svg: &str) -> Option<Vec<Rect>> {
    elements(svg, "rect")
        .map(|element| {
            let number = |name| attribute(element, name)?.parse::<f64>().ok();
            Some(Rect {
                x: number("x")?,
                y: number("y")?,
                width: number("width")?,
                height: number("height")?,
                radius: number("rx")?,
                fill: color(attribute(element, "fill")?)?,
            })
        })
        .collect()
}

/// Every `<path>`, in file order; `None` if one uses more than `M L H V Q Z`.
pub fn paths(svg: &str) -> Option<Vec<Path>> {
    elements(svg, "path")
        .map(|element| {
            Some(Path {
                fill: color(attribute(element, "fill")?)?,
                segments: segments(attribute(element, "d")?)?,
            })
        })
        .collect()
}

fn segments(data: &str) -> Option<Vec<Segment>> {
    let mut out = Vec::new();
    let mut at = (0.0, 0.0);
    let mut start = (0.0, 0.0);
    let mut rest = data.trim_start();
    let mut command = ' ';
    while let Some(first) = rest.chars().next() {
        if first.is_ascii_alphabetic() {
            command = first;
            rest = rest[1..].trim_start();
            if command == 'Z' {
                out.push(Segment::Close);
                at = start;
                continue;
            }
        }
        let mut number = || {
            let length = rest
                .char_indices()
                .find(|&(at, c)| !(c.is_ascii_digit() || c == '.' || (c == '-' && at == 0)))
                .map_or(rest.len(), |(at, _)| at);
            let value = rest[..length].parse::<f64>().ok();
            rest = rest[length..].trim_start_matches([' ', ',']);
            value
        };
        match command {
            'M' => {
                at = (number()?, number()?);
                start = at;
                out.push(Segment::Move(at.0, at.1));
                // Further pairs after a move are lines.
                command = 'L';
            }
            'L' => {
                at = (number()?, number()?);
                out.push(Segment::Line(at.0, at.1));
            }
            'H' => {
                at.0 = number()?;
                out.push(Segment::Line(at.0, at.1));
            }
            'V' => {
                at.1 = number()?;
                out.push(Segment::Line(at.0, at.1));
            }
            'Q' => {
                let control = (number()?, number()?);
                at = (number()?, number()?);
                out.push(Segment::Quad(control.0, control.1, at.0, at.1));
            }
            _ => return None,
        }
    }
    Some(out)
}

pub fn set_color(cr: &Context, [r, g, b]: Rgb, opacity: f64) {
    cr.set_source_rgba(
        f64::from(r) / 255.0,
        f64::from(g) / 255.0,
        f64::from(b) / 255.0,
        opacity,
    );
}

/// The outline of a rounded rectangle, added to the path.
pub fn rounded(cr: &Context, x: f64, y: f64, width: f64, height: f64, radius: f64) {
    let radius = radius.min(width / 2.0).min(height / 2.0).max(0.0);
    let (right, bottom) = (x + width, y + height);
    cr.new_sub_path();
    cr.arc(right - radius, y + radius, radius, -FRAC_PI_2, 0.0);
    cr.arc(right - radius, bottom - radius, radius, 0.0, FRAC_PI_2);
    cr.arc(x + radius, bottom - radius, radius, FRAC_PI_2, PI);
    cr.arc(x + radius, y + radius, radius, PI, PI + FRAC_PI_2);
    cr.close_path();
}

pub fn fill_rect(cr: &Context, rect: &Rect, opacity: f64) -> Result<(), cairo::Error> {
    set_color(cr, rect.fill, opacity);
    rounded(cr, rect.x, rect.y, rect.width, rect.height, rect.radius);
    cr.fill()
}

pub fn fill_path(cr: &Context, path: &Path) -> Result<(), cairo::Error> {
    set_color(cr, path.fill, 1.0);
    let mut at = (0.0, 0.0);
    for segment in &path.segments {
        match *segment {
            Segment::Move(x, y) => {
                cr.move_to(x, y);
                at = (x, y);
            }
            Segment::Line(x, y) => {
                cr.line_to(x, y);
                at = (x, y);
            }
            Segment::Quad(cx, cy, x, y) => {
                // cairo has cubics only.
                let toward = |from: f64, to: f64| from + (to - from) * 2.0 / 3.0;
                cr.curve_to(
                    toward(at.0, cx),
                    toward(at.1, cy),
                    toward(x, cx),
                    toward(y, cy),
                    x,
                    y,
                );
                at = (x, y);
            }
            Segment::Close => cr.close_path(),
        }
    }
    cr.fill()
}
