//! Looking at the splash without booting it: an animated PNG made from full
//! screens, and a sheet of every frame.

use std::fs;
use std::path::Path;

use cairo::{Context, ImageSurface};

use crate::art;
use crate::motion;
use crate::theme::{Error, Look, mark_size, png, surface};

fn crc(data: &[u8]) -> u32 {
    !data.iter().fold(!0_u32, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |c, _| {
            (c >> 1) ^ (0xedb8_8320 & 0_u32.wrapping_sub(c & 1))
        })
    })
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend((data.len() as u32).to_be_bytes());
    let from = out.len();
    out.extend(kind);
    out.extend(data);
    let crc = crc(&out[from..]);
    out.extend(crc.to_be_bytes());
}

/// The chunks of a PNG file.
fn chunks(png: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    let mut rest = png.get(8..).unwrap_or_default();
    std::iter::from_fn(move || {
        let length = u32::from_be_bytes(rest.get(..4)?.try_into().ok()?) as usize;
        let kind = rest.get(4..8)?;
        let data = rest.get(8..8 + length)?;
        rest = rest.get(12 + length..)?;
        Some((kind, data))
    })
}

/// An animation that loops, from PNG files of one size and kind, each shown
/// for its number of milliseconds.
pub fn apng(frames: &[(Vec<u8>, u16)]) -> Option<Vec<u8>> {
    let (first, _) = frames.first()?;
    let header = chunks(first).find(|(kind, _)| *kind == b"IHDR")?.1;
    let (width, height) = (header.get(..4)?, header.get(4..8)?);
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(&mut out, b"IHDR", header);
    let mut control = (frames.len() as u32).to_be_bytes().to_vec();
    control.extend(0_u32.to_be_bytes());
    chunk(&mut out, b"acTL", &control);
    let mut sequence = 0_u32;
    for (index, (png, delay)) in frames.iter().enumerate() {
        if chunks(png).find(|(kind, _)| *kind == b"IHDR")?.1 != header {
            return None;
        }
        let mut control = sequence.to_be_bytes().to_vec();
        control.extend(width);
        control.extend(height);
        control.extend([0; 8]);
        control.extend(delay.to_be_bytes());
        control.extend(1000_u16.to_be_bytes());
        control.extend([0, 0]);
        chunk(&mut out, b"fcTL", &control);
        sequence += 1;
        for (_, data) in chunks(png).filter(|(kind, _)| *kind == b"IDAT") {
            if index == 0 {
                chunk(&mut out, b"IDAT", data);
            } else {
                let mut numbered = sequence.to_be_bytes().to_vec();
                numbered.extend(data);
                chunk(&mut out, b"fdAT", &numbered);
                sequence += 1;
            }
        }
    }
    chunk(&mut out, b"IEND", &[]);
    Some(out)
}

/// Every drawing at scale 2, in order, each with its number.
pub fn contact_sheet(look: &Look) -> Result<ImageSurface, Error> {
    const ACROSS: u32 = 7;
    const SCALE: u32 = 2;
    let (width, height) = mark_size(SCALE);
    let (cell_w, cell_h) = (width + 40, height + 56);
    let sheet = surface(cell_w * ACROSS, cell_h * motion::FRAMES.div_ceil(ACROSS))?;
    let cr = Context::new(&sheet)?;
    art::set_color(&cr, look.variant.background(), 1.0);
    cr.paint()?;
    cr.set_font_size(16.0);
    for frame in 0..motion::FRAMES {
        let x = f64::from(frame % ACROSS * cell_w + 20);
        let y = f64::from(frame / ACROSS * cell_h + 16);
        cr.set_source_surface(look.frame(frame, SCALE)?, x, y)?;
        cr.paint()?;
        art::set_color(&cr, look.ink, 0.6);
        cr.move_to(x, y + f64::from(height) + 24.0);
        cr.show_text(&frame.to_string())?;
    }
    drop(cr);
    Ok(sheet)
}

/// Reads `FILE MILLISECONDS` lines of `list`, and writes the animation.
pub fn animate(list: &Path, out: &Path) -> Result<usize, Error> {
    let mut frames = Vec::new();
    for line in fs::read_to_string(list)?.lines() {
        let (file, delay) = line.rsplit_once(' ').ok_or("FILE MILLISECONDS")?;
        frames.push((fs::read(file)?, delay.parse()?));
    }
    let data = apng(&frames).ok_or("the frames are not PNGs of one size and kind")?;
    fs::write(out, &data)?;
    Ok(data.len())
}

/// The sheet, to a file.
pub fn write_sheet(look: &Look, out: &Path) -> Result<(), Error> {
    fs::write(out, png(&contact_sheet(look)?)?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_checksum_is_pngs() {
        // Of every PNG's last chunk.
        assert_eq!(crc(b"IEND"), 0xae42_6082);
    }

    #[test]
    fn frames_become_an_animation() {
        let frame = png(&surface(4, 4).unwrap()).unwrap();
        let moving = apng(&[(frame.clone(), 40), (frame, 40)]).unwrap();
        let kinds: Vec<_> = chunks(&moving).map(|(kind, _)| kind).collect();
        let wanted: [&[u8]; 6] = [b"IHDR", b"acTL", b"fcTL", b"IDAT", b"fcTL", b"fdAT"];
        assert_eq!(&kinds[..6], &wanted);
        assert!(apng(&[]).is_none());
    }
}
