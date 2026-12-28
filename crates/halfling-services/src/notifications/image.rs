//! A picture sent with a notification (the `image-data` hint): checked, and
//! made small before it is kept.

use std::fmt;
use std::rc::Rc;

/// Largest side of a picture as kept.
pub const KEPT: u32 = 128;
/// Largest side accepted.
const MOST: u32 = 8192;

#[derive(Clone, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    /// Eight bits each of red, green, blue and alpha, row after row with
    /// nothing between.
    pub rgba: Rc<[u8]>,
}

impl fmt::Debug for Image {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Image({}x{})", self.width, self.height)
    }
}

/// The fields of the hint, `(iiibiiay)`, as sent.
#[derive(Debug, Clone, Copy)]
pub struct Raw<'a> {
    pub width: i32,
    pub height: i32,
    pub rowstride: i32,
    pub has_alpha: bool,
    pub bits: i32,
    pub channels: i32,
    pub data: &'a [u8],
}

/// `None` if the fields do not describe the data.
pub fn take(raw: Raw) -> Option<Image> {
    let side = |n: i32| u32::try_from(n).ok().filter(|n| (1..=MOST).contains(n));
    let (width, height) = (side(raw.width)?, side(raw.height)?);
    let channels: usize = match (raw.channels, raw.has_alpha) {
        (3, false) => 3,
        (4, true) => 4,
        _ => return None,
    };
    if raw.bits != 8 {
        return None;
    }
    let row = width as usize * channels;
    let stride = usize::try_from(raw.rowstride).ok().filter(|&s| s >= row)?;
    // The last row may stop at its last pixel.
    let needed = stride.checked_mul(height as usize - 1)?.checked_add(row)?;
    if raw.data.len() < needed {
        return None;
    }

    let longest = width.max(height);
    let shrink = |n: u32| {
        if longest <= KEPT {
            n
        } else {
            (u64::from(n) * u64::from(KEPT) / u64::from(longest)).max(1) as u32
        }
    };
    let (kept_width, kept_height) = (shrink(width), shrink(height));
    let mut rgba = Vec::with_capacity(kept_width as usize * kept_height as usize * 4);
    for y in 0..kept_height {
        let from_y = (u64::from(y) * u64::from(height) / u64::from(kept_height)) as usize;
        for x in 0..kept_width {
            let from_x = (u64::from(x) * u64::from(width) / u64::from(kept_width)) as usize;
            let at = from_y * stride + from_x * channels;
            let pixel = &raw.data[at..at + channels];
            rgba.extend_from_slice(&pixel[..3]);
            rgba.push(if channels == 4 { pixel[3] } else { 255 });
        }
    }
    Some(Image {
        width: kept_width,
        height: kept_height,
        rgba: rgba.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(width: i32, height: i32, data: &[u8]) -> Raw<'_> {
        Raw {
            width,
            height,
            rowstride: width.saturating_mul(3),
            has_alpha: false,
            bits: 8,
            channels: 3,
            data,
        }
    }

    #[test]
    fn a_picture_is_copied_with_alpha() {
        let image = take(raw(2, 1, &[1, 2, 3, 4, 5, 6])).unwrap();
        assert_eq!(&*image.rgba, [1, 2, 3, 255, 4, 5, 6, 255]);
        // Padding between rows is dropped, and the last row need not have it.
        let padded = [1, 2, 3, 0, 0, 4, 5, 6];
        let mut given = raw(1, 2, &padded);
        given.rowstride = 5;
        assert_eq!(&*take(given).unwrap().rgba, [1, 2, 3, 255, 4, 5, 6, 255]);
    }

    #[test]
    fn a_large_picture_is_made_small() {
        let data = vec![7; 2000 * 500 * 3];
        let image = take(raw(2000, 500, &data)).unwrap();
        assert_eq!((image.width, image.height), (KEPT, 32));
        assert_eq!(image.rgba.len(), KEPT as usize * 32 * 4);
        let thin = vec![0; 3 * 8192];
        assert_eq!(take(raw(8192, 1, &thin)).unwrap().height, 1);
    }

    #[test]
    fn what_does_not_add_up_is_refused() {
        let data = [0; 12];
        assert!(take(raw(2, 2, &data)).is_some());
        for (width, height) in [
            (3, 2),
            (2, 3),
            (0, 2),
            (2, -1),
            (i32::MAX, i32::MAX),
            (8193, 1),
        ] {
            assert!(
                take(raw(width, height, &data)).is_none(),
                "{width}x{height}"
            );
        }
        let change = |change: fn(&mut Raw)| {
            let mut given = raw(2, 2, &[0; 12]);
            change(&mut given);
            take(given)
        };
        assert!(change(|r| r.rowstride = 5).is_none());
        assert!(change(|r| r.rowstride = -6).is_none());
        assert!(change(|r| r.rowstride = i32::MAX).is_none());
        assert!(change(|r| r.bits = 16).is_none());
        assert!(change(|r| r.channels = 1).is_none());
        assert!(change(|r| r.has_alpha = true).is_none());
    }
}
