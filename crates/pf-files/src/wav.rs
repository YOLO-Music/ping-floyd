//! WAV files as today's Export writes them (`desktop/export-file.ts`): 16-bit with TPDF dither or 24-bit PCM, the
//! 44-byte header, channels interleaved.
use crate::Error;
use crate::error::check_channels;

/// A PCM file's sample size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Depth {
    /// 16-bit, with ±1 LSB triangular dither.
    Int16,
    /// 24-bit, rounded.
    Int24,
}

impl Depth {
    pub(crate) fn bits(self) -> u16 {
        match self {
            Depth::Int16 => 16,
            Depth::Int24 => 24,
        }
    }
}

/// At most ±1 (no normalizing: Export says "Export clipped"), NaN as silence; in place, before any encoder.
pub fn clamp<C: AsMut<[f32]>>(channels: &mut [C]) {
    for x in channels.iter_mut().flat_map(|c| c.as_mut().iter_mut()) {
        // `x || 0`: NaN and -0 become 0
        *x = if x.is_nan() || *x == 0.0 {
            0.0
        } else {
            x.clamp(-1.0, 1.0)
        };
    }
}

/// A PCM WAV's 44-byte header for `size` bytes of data (also a take's, rewritten as it grows).
pub fn wav_header(size: u32, channels: u16, depth: Depth, rate: u32) -> [u8; 44] {
    let bytes = depth.bits() / 8;
    let mut h = [0; 44];
    let mut at = 0;
    let mut put = |b: &[u8]| {
        h[at..at + b.len()].copy_from_slice(b);
        at += b.len();
    };
    put(b"RIFF");
    // shortcut: RIFF can't describe >4 GiB; takes that long write a wrong size, split takes if anyone records 4 h
    put(&36u32.saturating_add(size).to_le_bytes());
    put(b"WAVEfmt ");
    put(&16u32.to_le_bytes());
    put(&1u16.to_le_bytes());
    put(&channels.to_le_bytes());
    put(&rate.to_le_bytes());
    put(&rate.wrapping_mul(u32::from(channels * bytes)).to_le_bytes());
    put(&(channels * bytes).to_le_bytes());
    put(&depth.bits().to_le_bytes());
    put(b"data");
    put(&size.to_le_bytes());
    h
}

/// A whole WAV of clamped channels (see [`clamp`]) at `rate`. `rand` gives uniform [0, 1) numbers for the 16-bit
/// dither ([`dither`] is one).
pub fn wav_bytes<C: AsRef<[f32]>>(
    channels: &[C],
    depth: Depth,
    rate: u32,
    rand: &mut dyn FnMut() -> f64,
) -> Result<Vec<u8>, Error> {
    let n = check_channels(channels)?;
    let bytes = usize::from(depth.bits() / 8);
    let size = u32::try_from(n * channels.len() * bytes)
        .ok()
        .filter(|s| *s <= u32::MAX - 36)
        .ok_or(Error::Unsupported("WAV over 4 GB"))?;
    let mut b = Vec::with_capacity(44 + size as usize);
    b.extend_from_slice(&wav_header(size, channels.len() as u16, depth, rate));
    let top = f64::from((1 << (depth.bits() - 1)) - 1);
    for i in 0..n {
        for c in channels {
            let x = f64::from(c.as_ref()[i]) * top;
            let x = if depth == Depth::Int16 { x + rand() - rand() } else { x };
            let v = js_round(x).clamp(-top - 1.0, top) as i32; // the dither can pass full scale
            b.extend_from_slice(&v.to_le_bytes()[..bytes]);
        }
    }
    Ok(b)
}

/// JavaScript's `Math.round`: halves go up (-2.5 to -2), so the bytes match today's.
pub(crate) fn js_round(x: f64) -> f64 {
    let r = x.floor();
    if x - r >= 0.5 { r + 1.0 } else { r }
}

/// Uniform [0, 1) numbers for [`wav_bytes`]' dither (xorshift64*): noise, not secrets.
pub fn dither() -> impl FnMut() -> f64 {
    let mut s: u64 = 0x9E37_79B9_7F4A_7C15;
    move || {
        s ^= s >> 12;
        s ^= s << 25;
        s ^= s >> 27;
        (s.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1u64 << 53) as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounds_as_javascript_and_dithers_in_range() {
        assert_eq!(
            [
                js_round(-2.5),
                js_round(2.5),
                js_round(-0.5),
                js_round(0.499_999_999_999_999_94)
            ],
            [-2.0, 3.0, 0.0, 0.0]
        );
        let mut d = dither();
        assert!((0..10_000).map(|_| d()).all(|x| (0.0..1.0).contains(&x)));
    }
}
