//! FLAC files (a take's upload), 24-bit as pf-host writes them. Our own encoder from the format's public description
//! (RFC 9639): 4096-sample frames, each channel a constant, verbatim or fixed-predictor subframe (the smallest), its
//! residual Rice-coded in up to 16 partitions. No MD5 (0: "not computed", which the format allows).
// shortcut: no LPC or stereo decorrelation (~10% bigger than `flac -5` on music); upgrade if takes' uploads get slow.
// flacenc (Apache-2.0) was tried first: at 24 bits it wrote frames bigger than verbatim, and a 33 MB broken last frame.
use crate::Error;
use crate::error::check_channels;
use crate::wav::js_round;

pub(crate) const BLOCK: usize = 4096;
const BITS: u32 = 24;
/// `fLaC` and STREAMINFO.
pub(crate) const HEADER: usize = 42;

/// A whole 24-bit FLAC of 1 or 2 channels at `rate` Hz: samples clamped to ±1 (NaN as 0) and rounded, as the 24-bit WAV.
pub fn flac_bytes<C: AsRef<[f32]>>(channels: &[C], rate: u32) -> Result<Vec<u8>, Error> {
    let n = check_channels(channels)?;
    check_rate(rate, n as u64)?;
    let mut w = Bits::default();
    w.out.reserve(n * channels.len() * 2); // ~2 of a sample's 3 bytes
    w.out.extend_from_slice(&header(channels.len(), rate, n as u64));
    for (f, at) in (0..n).step_by(BLOCK).enumerate() {
        frame(&mut w, channels, f as u64, at..n.min(at + BLOCK), rate);
    }
    Ok(w.out)
}

pub(crate) fn check_rate(rate: u32, n: u64) -> Result<(), Error> {
    if !(1..1 << 20).contains(&rate) || n >= 1 << 36 {
        return Err(Error::Unsupported("FLAC rate or length"));
    }
    Ok(())
}

/// `fLaC` and STREAMINFO for `n` samples a channel (0: not known yet, which the format allows).
pub(crate) fn header(channels: usize, rate: u32, n: u64) -> [u8; HEADER] {
    let mut w = Bits::default();
    w.out.extend_from_slice(b"fLaC");
    w.put(1 << 7, 8); // the last metadata block, STREAMINFO
    w.put(34, 24);
    w.put(BLOCK as u64, 16);
    w.put(BLOCK as u64, 16);
    w.put(0, 48); // frame sizes unknown
    w.put(u64::from(rate), 20);
    w.put(channels as u64 - 1, 3);
    w.put(u64::from(BITS - 1), 5);
    w.put(n, 36);
    w.put(0, 64);
    w.put(0, 64); // MD5 not computed
    let mut h = [0; HEADER];
    h.copy_from_slice(&w.out);
    h
}

/// A frame of every channel's `range` (≤ BLOCK samples), as bytes.
pub(crate) fn frame_bytes<C: AsRef<[f32]>>(
    channels: &[C],
    number: u64,
    range: std::ops::Range<usize>,
    rate: u32,
    out: &mut Vec<u8>,
) {
    let mut w = Bits {
        out: std::mem::take(out),
        acc: 0,
        n: 0,
    };
    frame(&mut w, channels, number, range, rate);
    *out = w.out;
}

/// One frame of `range`, each channel's block converted to 24-bit here (not the whole input at once).
fn frame<C: AsRef<[f32]>>(w: &mut Bits, channels: &[C], number: u64, range: std::ops::Range<usize>, rate: u32) {
    let start = w.out.len();
    let len = range.len();
    w.put(0xFFF8, 16); // sync, reserved, fixed block size
    let size = match len {
        BLOCK => 12,
        ..=256 => 6,
        _ => 7,
    };
    w.put(size, 4);
    w.put(
        match rate {
            44100 => 9,
            48000 => 10,
            _ => 0, // STREAMINFO's
        },
        4,
    );
    w.put(channels.len() as u64 - 1, 4); // independent channels
    w.put(0b110 << 1, 4); // 24 bits, reserved
    for b in utf8(number) {
        w.put(u64::from(b), 8);
    }
    match size {
        6 => w.put(len as u64 - 1, 8),
        7 => w.put(len as u64 - 1, 16),
        _ => {}
    }
    let crc = crc8(&w.out[start..]);
    w.put(u64::from(crc), 8);
    let top = f64::from((1 << 23) - 1);
    let mut x = Vec::with_capacity(len);
    for ch in channels {
        x.clear();
        x.extend(ch.as_ref()[range.clone()].iter().map(|&v| {
            if v.is_nan() {
                0
            } else {
                js_round(f64::from(v.clamp(-1.0, 1.0)) * top) as i32
            }
        }));
        subframe(w, &x);
    }
    w.align();
    let crc = crc16(&w.out[start..]);
    w.put(u64::from(crc), 16);
}

/// The smallest of constant, verbatim and fixed orders 0-4.
fn subframe(w: &mut Bits, x: &[i32]) {
    let sample = |w: &mut Bits, v: i32| w.put(i64::from(v) as u64, BITS);
    if x.iter().all(|&v| v == x[0]) {
        w.put(0, 8); // constant
        sample(w, x[0]);
        return;
    }
    let verbatim = u64::from(BITS) * x.len() as u64;
    let best = (0..=4usize)
        .filter(|&order| x.len() > order)
        .map(|order| {
            let u: Vec<u64> = (order..x.len()).map(|i| zigzag(residual(x, i, order))).collect();
            let rice = Rice::best(&u, x.len(), order);
            (u64::from(BITS) * order as u64 + rice.bits, order, u, rice)
        })
        .min_by_key(|(bits, ..)| *bits);
    match best {
        Some((bits, order, u, rice)) if bits < verbatim => {
            w.put((0b1000 | order as u64) << 1, 8); // fixed, no wasted bits
            for &v in &x[..order] {
                sample(w, v);
            }
            rice.write(w, &u, x.len(), order);
        }
        _ => {
            w.put(0b10, 8); // verbatim
            for &v in x {
                sample(w, v);
            }
        }
    }
}

fn residual(x: &[i32], i: usize, order: usize) -> i64 {
    let x = |k: usize| i64::from(x[k]);
    match order {
        0 => x(i),
        1 => x(i) - x(i - 1),
        2 => x(i) - 2 * x(i - 1) + x(i - 2),
        3 => x(i) - 3 * x(i - 1) + 3 * x(i - 2) - x(i - 3),
        _ => x(i) - 4 * x(i - 1) + 6 * x(i - 2) - 4 * x(i - 3) + x(i - 4),
    }
}

fn zigzag(r: i64) -> u64 {
    ((r << 1) ^ (r >> 63)) as u64
}

/// A residual's Rice coding: its partition order and each partition's parameter, and its size in bits.
struct Rice {
    order: u32,
    params: Vec<u32>,
    bits: u64,
}

impl Rice {
    /// The cheapest partition order (0-4) and parameters for residuals `u` of a block of `n` with `warm` warm-up samples.
    fn best(u: &[u64], n: usize, warm: usize) -> Self {
        let mut best: Option<Rice> = None;
        for order in 0..=4u32 {
            if !n.is_multiple_of(1 << order) || n >> order <= warm {
                break;
            }
            let (mut bits, mut params) = (2 + 4, Vec::new());
            for part in parts(u, n, warm, order) {
                let (k, b) = param(part);
                params.push(k);
                bits += b;
            }
            let wide = params.iter().any(|&k| k > 14);
            bits += params.len() as u64 * if wide { 5 } else { 4 };
            if best.as_ref().is_none_or(|b| bits < b.bits) {
                best = Some(Rice { order, params, bits });
            }
        }
        best.unwrap_or(Rice {
            order: 0,
            params: vec![param(u).0],
            bits: u64::MAX,
        })
    }

    fn write(&self, w: &mut Bits, u: &[u64], n: usize, warm: usize) {
        let wide = self.params.iter().any(|&k| k > 14);
        w.put(u64::from(wide), 2); // RICE or RICE2 (5-bit parameters)
        w.put(u64::from(self.order), 4);
        for (part, &k) in parts(u, n, warm, self.order).zip(&self.params) {
            w.put(u64::from(k), if wide { 5 } else { 4 });
            for &v in part {
                w.zeros(v >> k);
                w.put(1, 1);
                w.put(v, k);
            }
        }
    }
}

/// The residuals of each of 2^order partitions (the first is short by the warm-up samples).
fn parts(u: &[u64], n: usize, warm: usize, order: u32) -> impl Iterator<Item = &[u64]> {
    let each = n >> order;
    (0..1usize << order).map(move |p| &u[(p * each).saturating_sub(warm)..((p + 1) * each - warm)])
}

/// The best Rice parameter for `u` (tried around log2 of its mean) and its bits.
fn param(u: &[u64]) -> (u32, u64) {
    let cost = |k: u32| u.iter().map(|&v| (v >> k) + 1 + u64::from(k)).sum::<u64>();
    let mean = u.iter().sum::<u64>() / (u.len() as u64).max(1);
    let k0 = if mean > 0 { mean.ilog2() } else { 0 };
    (k0.saturating_sub(1)..=(k0 + 1).min(30))
        .map(|k| (k, cost(k)))
        .min_by_key(|&(_, b)| b)
        .unwrap_or((0, 0))
}

/// The frame number as FLAC writes it: UTF-8's scheme stretched to 36 bits.
fn utf8(v: u64) -> Vec<u8> {
    if v < 0x80 {
        return vec![v as u8];
    }
    let len = [0x7FF, 0xFFFF, 0x1F_FFFF, 0x3FF_FFFF, 0x7FFF_FFFF]
        .iter()
        .position(|&m| v <= m)
        .map_or(7, |i| i + 2);
    let mut out = vec![0u8; len];
    let mut v = v;
    for b in out[1..].iter_mut().rev() {
        *b = 0x80 | (v & 0x3F) as u8;
        v >>= 6;
    }
    out[0] = (0xFF00u16 >> len) as u8 | v as u8;
    out
}

fn crc8(b: &[u8]) -> u8 {
    b.iter().fold(0u8, |mut c, &x| {
        c ^= x;
        for _ in 0..8 {
            c = if c & 0x80 == 0 { c << 1 } else { (c << 1) ^ 0x07 };
        }
        c
    })
}

fn crc16(b: &[u8]) -> u16 {
    b.iter().fold(0u16, |mut c, &x| {
        c ^= u16::from(x) << 8;
        for _ in 0..8 {
            c = if c & 0x8000 == 0 { c << 1 } else { (c << 1) ^ 0x8005 };
        }
        c
    })
}

/// MSB-first bits into bytes.
#[derive(Default)]
struct Bits {
    out: Vec<u8>,
    acc: u64,
    n: u32,
}

impl Bits {
    /// The low `bits` (≤ 32) of `v`.
    fn put(&mut self, v: u64, bits: u32) {
        if bits > 32 {
            self.put(v >> 32, bits - 32);
            self.put(v, 32);
            return;
        }
        self.acc = (self.acc << bits) | (v & ((1 << bits) - 1));
        self.n += bits;
        while self.n >= 8 {
            self.n -= 8;
            self.out.push((self.acc >> self.n) as u8);
        }
    }
    fn zeros(&mut self, mut k: u64) {
        while k >= 32 {
            self.put(0, 32);
            k -= 32;
        }
        self.put(0, k as u32);
    }
    fn align(&mut self) {
        if self.n > 0 {
            self.put(0, 8 - self.n);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_numbers_and_crcs_as_the_spec_says() {
        assert_eq!(utf8(0x7F), [0x7F]);
        assert_eq!(utf8(0x80), [0xC2, 0x80]);
        assert_eq!(utf8(0x20AC), [0xE2, 0x82, 0xAC]); // "€"
        assert_eq!(crc8(b"123456789"), 0xF4); // CRC-8 (poly 0x07) check value
        assert_eq!(crc16(b"123456789"), 0xFEE8); // CRC-16/UMTS (poly 0x8005) check value
    }
}
