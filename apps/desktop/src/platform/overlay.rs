//! The taskbar's unread overlay picture (Windows): a red disc, with the count in white. Drawn here, pixel by pixel, so
//! it needs no font or image file; the Windows half hands the pixels to the taskbar.
#![allow(clippy::many_single_char_names)] // pixel maths: x, y, r, w, h
use super::Badge;

/// The overlay's side in pixels (the taskbar shows it at 16 logical px, sharper on a dense screen).
pub const SIDE: i32 = 32;

/// Digits as 3×5 pixel rows, one bit a pixel (the top row's left pixel is bit 2).
const DIGITS: [[u8; 5]; 10] = [
    [7, 5, 5, 5, 7],
    [2, 6, 2, 2, 7],
    [7, 1, 7, 4, 7],
    [7, 1, 7, 1, 7],
    [5, 5, 7, 1, 1],
    [7, 4, 7, 1, 7],
    [7, 4, 7, 5, 7],
    [7, 1, 1, 1, 1],
    [7, 5, 7, 5, 7],
    [7, 5, 7, 1, 7],
];

/// RGBA pixels (`SIDE` × `SIDE`) of `badge`'s overlay, or `None` for nothing unread. A count over 99 reads 99.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn rgba(badge: Badge) -> Option<Vec<u8>> {
    let digits: Vec<usize> = match badge {
        Badge::None => return None,
        Badge::Dot => vec![],
        Badge::Count(n) => n
            .clamp(1, 99)
            .to_string()
            .bytes()
            .map(|b| usize::from(b - b'0'))
            .collect(),
    };
    let side = SIDE as usize;
    let mut px = vec![0u8; side * side * 4];
    let (c, r) = (SIDE as f32 / 2.0, if digits.is_empty() { 10.0 } else { 15.5 });
    for y in 0..side {
        for x in 0..side {
            let d = ((x as f32 + 0.5 - c).powi(2) + (y as f32 + 0.5 - c).powi(2)).sqrt();
            let a = (r - d + 0.5).clamp(0.0, 1.0); // a soft edge
            let i = (y * side + x) * 4;
            px[i..i + 4].copy_from_slice(&[0xed, 0x42, 0x45, (a * 255.0) as u8]);
        }
    }
    let scale = if digits.len() == 1 { 4 } else { 3 };
    let (w, h) = ((digits.len() * 4).saturating_sub(1) * scale, 5 * scale); // a pixel between digits
    let (x0, y0) = ((side - w) / 2, (side - h) / 2);
    for (k, d) in digits.iter().enumerate() {
        for (row, bits) in DIGITS[*d].iter().enumerate() {
            for col in 0..3 {
                if bits & (4 >> col) == 0 {
                    continue;
                }
                for dy in 0..scale {
                    for dx in 0..scale {
                        let (x, y) = (x0 + (k * 4 + col) * scale + dx, y0 + row * scale + dy);
                        let i = (y * side + x) * 4;
                        px[i..i + 4].copy_from_slice(&[255, 255, 255, 255]);
                    }
                }
            }
        }
    }
    Some(px)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(px: &[u8], x: usize, y: usize) -> [u8; 4] {
        let i = (y * SIDE as usize + x) * 4;
        [px[i], px[i + 1], px[i + 2], px[i + 3]]
    }

    fn whites(px: &[u8]) -> usize {
        px.chunks(4).filter(|p| p == &[255, 255, 255, 255]).count()
    }

    #[test]
    fn nothing_unread_has_no_overlay() {
        assert!(rgba(Badge::None).is_none());
    }

    #[test]
    fn a_dot_is_a_red_disc() {
        let px = rgba(Badge::Dot).unwrap_or_default();
        assert_eq!(px.len(), (SIDE * SIDE * 4) as usize);
        assert_eq!(at(&px, 16, 16), [0xed, 0x42, 0x45, 255]);
        assert_eq!(at(&px, 0, 0)[3], 0, "the corners are clear");
        assert_eq!(whites(&px), 0);
    }

    #[test]
    fn a_count_is_drawn_in_white() {
        let one = rgba(Badge::Count(1)).unwrap_or_default();
        let eleven = rgba(Badge::Count(11)).unwrap_or_default();
        assert!(whites(&one) > 0);
        assert!(whites(&eleven) > 0 && whites(&eleven) != whites(&one));
        assert_eq!(rgba(Badge::Count(500)), rgba(Badge::Count(99)), "past 99 it reads 99");
        // every digit fits inside the disc
        for n in [8, 88, 99] {
            let px = rgba(Badge::Count(n)).unwrap_or_default();
            assert_eq!(at(&px, 0, 0)[3], 0, "{n}: the corner stays clear");
            assert_eq!(at(&px, 31, 31)[3], 0, "{n}");
        }
    }
}
