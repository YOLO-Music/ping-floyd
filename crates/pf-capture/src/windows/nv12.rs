//! CPU BGRA→NV12 for machines without a GPU video processor (#1050): integer maths, nearest-neighbour scale,
//! 2×2 chroma average. Rows are plain slice loops the compiler can vectorise; nothing allocates per frame.
#![allow(clippy::chunks_exact_to_as_chunks)] // runtime-length slices; the pairs are zipped, not destructured

/// Which YCbCr matrix (limited range) to encode with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Matrix {
    Bt601,
    #[allow(dead_code)] // receivers assume 601 for an untagged frame; kept for tagged output
    Bt709,
}

impl Matrix {
    /// Q8 coefficients: Y row, Cb row, Cr row, each `[r, g, b]`.
    const fn q8(self) -> [[i32; 3]; 3] {
        match self {
            Self::Bt601 => [[66, 129, 25], [-38, -74, 112], [112, -94, -18]],
            Self::Bt709 => [[47, 157, 16], [-26, -86, 112], [112, -102, -10]],
        }
    }
}

#[inline]
fn dot(c: [i32; 3], r: i32, g: i32, b: i32, bias: i32) -> u8 {
    (((c[0] * r + c[1] * g + c[2] * b + 128) >> 8) + bias).clamp(0, 255) as u8
}

/// Reusable per-capture scratch: the source column for every output column.
#[derive(Default)]
pub(super) struct Scratch {
    cols: Vec<u32>,
}

/// Converts the top-left `src_w`×`src_h` of a BGRA image (`src_stride` bytes per row) to a tightly packed
/// NV12 frame of `dst_w`×`dst_h` (both even) in `dst` (`dst_w * dst_h * 3 / 2` bytes).
pub(super) fn bgra_to_nv12(
    scratch: &mut Scratch,
    src: &[u8],
    src_stride: usize,
    (src_w, src_h): (u32, u32),
    (dst_w, dst_h): (u32, u32),
    matrix: Matrix,
    dst: &mut [u8],
) {
    let [cy, cu, cv] = matrix.q8();
    let (dw, dh) = (dst_w as usize, dst_h as usize);
    debug_assert!(dw % 2 == 0 && dh % 2 == 0 && dst.len() >= dw * dh * 3 / 2);
    scratch.cols.clear(); // allocates only when the output width grows
    scratch
        .cols
        .extend((0..dst_w).map(|x| (u64::from(x) * u64::from(src_w) / u64::from(dst_w)) as u32 * 4));
    let (y_plane, uv_plane) = dst.split_at_mut(dw * dh);
    let src_row = |y: usize| {
        let sy = (y as u64 * u64::from(src_h) / u64::from(dst_h)) as usize;
        &src[sy * src_stride..]
    };
    for (pair, uv) in uv_plane.chunks_exact_mut(dw).take(dh / 2).enumerate() {
        let (top, bottom) = y_plane[pair * 2 * dw..(pair * 2 + 2) * dw].split_at_mut(dw);
        let (r0, r1) = (src_row(pair * 2), src_row(pair * 2 + 1));
        for (((x2, uv), y0), y1) in scratch
            .cols
            .chunks_exact(2)
            .zip(uv.chunks_exact_mut(2))
            .zip(top.chunks_exact_mut(2))
            .zip(bottom.chunks_exact_mut(2))
        {
            let (mut r, mut g, mut b) = (0, 0, 0);
            for (row, out) in [(r0, &mut *y0), (r1, &mut *y1)] {
                for (&col, y) in x2.iter().zip(out) {
                    let p = &row[col as usize..col as usize + 3];
                    let (pb, pg, pr) = (i32::from(p[0]), i32::from(p[1]), i32::from(p[2]));
                    *y = dot(cy, pr, pg, pb, 16);
                    (r, g, b) = (r + pr, g + pg, b + pb);
                }
            }
            // average of four, rounded
            let (r, g, b) = ((r + 2) >> 2, (g + 2) >> 2, (b + 2) >> 2);
            uv[0] = dot(cu, r, g, b, 128);
            uv[1] = dot(cv, r, g, b, 128);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32, bgra: [u8; 4]) -> Vec<u8> {
        bgra.iter().copied().cycle().take((w * h * 4) as usize).collect()
    }

    fn convert(src: &[u8], s: (u32, u32), d: (u32, u32), m: Matrix) -> Vec<u8> {
        let mut out = vec![0; (d.0 * d.1 * 3 / 2) as usize];
        bgra_to_nv12(&mut Scratch::default(), src, s.0 as usize * 4, s, d, m, &mut out);
        out
    }

    /// (Y, U, V) of one solid colour.
    fn yuv(rgb: [u8; 3], m: Matrix) -> (u8, u8, u8) {
        let out = convert(&solid(4, 4, [rgb[2], rgb[1], rgb[0], 255]), (4, 4), (4, 4), m);
        (out[0], out[16], out[17])
    }

    #[test]
    fn bt601_known_colours() {
        let m = Matrix::Bt601;
        assert_eq!(yuv([0, 0, 0], m), (16, 128, 128));
        assert_eq!(yuv([255, 255, 255], m), (235, 128, 128));
        assert_eq!(yuv([255, 0, 0], m), (82, 90, 240));
        assert_eq!(yuv([0, 255, 0], m), (144, 54, 34));
        assert_eq!(yuv([0, 0, 255], m), (41, 240, 110));
    }

    #[test]
    fn bt709_known_colours() {
        let m = Matrix::Bt709;
        assert_eq!(yuv([0, 0, 0], m), (16, 128, 128));
        assert_eq!(yuv([255, 255, 255], m), (235, 128, 128));
        assert_eq!(yuv([255, 0, 0], m), (63, 102, 240));
        assert_eq!(yuv([0, 255, 0], m), (172, 42, 26));
        assert_eq!(yuv([0, 0, 255], m), (32, 240, 118));
    }

    #[test]
    fn scales_down_and_keeps_layout() {
        // left half white, right half black: 8×4 → 4×2
        let mut src = solid(8, 4, [0, 0, 0, 255]);
        for row in src.chunks_exact_mut(32) {
            row[..16].fill(255);
        }
        let out = convert(&src, (8, 4), (4, 2), Matrix::Bt601);
        assert_eq!(&out[..8], &[235, 235, 16, 16, 235, 235, 16, 16]);
        assert_eq!(out.len(), 12);
        assert!(out[8..].iter().all(|&c| c == 128));
    }

    #[test]
    fn respects_source_stride() {
        // 2×2 image inside a 4-pixel-wide row: padding must not leak in
        let mut src = vec![0u8; 4 * 4 * 2];
        for row in 0..2 {
            src[row * 16..row * 16 + 8].fill(255);
        }
        let mut out = [0; 6];
        bgra_to_nv12(
            &mut Scratch::default(),
            &src,
            16,
            (2, 2),
            (2, 2),
            Matrix::Bt601,
            &mut out,
        );
        assert_eq!(out[..4], [235; 4]);
    }
}
