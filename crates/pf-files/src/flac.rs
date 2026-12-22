//! FLAC files (a take's upload), 24-bit as pf-host writes them, or 16-bit with dither (a bounce, about half the size). Our own encoder from the format's public description
//! (RFC 9639): 4096-sample frames, each channel a constant, verbatim or fixed-predictor subframe (the smallest), its
//! residual Rice-coded in up to 16 partitions. No MD5 (0: "not computed", which the format allows).
// shortcut: no LPC or stereo decorrelation (~10% bigger than `flac -5` on music); upgrade if takes' uploads get slow.
// flacenc (Apache-2.0) was tried first: at 24 bits it wrote frames bigger than verbatim, and a 33 MB broken last frame.
use crate::Error;
use crate::error::check_channels;
use crate::wav::{Depth, js_round};

const BLOCK: usize = 4096;

/// A whole 24-bit FLAC of 1 or 2 channels at `rate` Hz: samples clamped to ±1 (NaN as 0) and rounded, as the 24-bit WAV.
pub fn flac_bytes<C: AsRef<[f32]>>(channels: &[C], rate: u32) -> Result<Vec<u8>, Error> {
    whole(channels, rate, Depth::Int24, &mut || 0.0)
}

/// [`flac_bytes`] at 16 bits, with the 16-bit WAV's dither (`rand`: [`crate::dither`]).
pub fn flac_bytes_16<C: AsRef<[f32]>>(
    channels: &[C],
    rate: u32,
    rand: &mut dyn FnMut() -> f64,
) -> Result<Vec<u8>, Error> {
    whole(channels, rate, Depth::Int16, rand)
}

fn whole<C: AsRef<[f32]>>(
    channels: &[C],
    rate: u32,
    depth: Depth,
    rand: &mut dyn FnMut() -> f64,
) -> Result<Vec<u8>, Error> {
    let n = check_channels(channels)?;
    if !(1..1 << 20).contains(&rate) || n as u64 >= 1 << 36 {
        return Err(Error::Unsupported("FLAC rate or length"));
    }
    let mut w = Bits::default();
    w.out.reserve(n * channels.len() * 2); // ~2 of a sample's 3 bytes
    head(&mut w, rate, channels.len(), n as u64, depth);
    for (f, at) in (0..n).step_by(BLOCK).enumerate() {
        frame(&mut w, channels, f as u64, at..n.min(at + BLOCK), rate, (depth, rand));
    }
    Ok(w.out)
}

/// "fLaC" and STREAMINFO for `n` samples (0: not known, which decoders read to the end).
fn head(w: &mut Bits, rate: u32, channels: usize, n: u64, depth: Depth) {
    w.out.extend_from_slice(b"fLaC");
    w.put(1 << 7, 8); // the last metadata block, STREAMINFO
    w.put(34, 24);
    w.put(BLOCK as u64, 16);
    w.put(BLOCK as u64, 16);
    w.put(0, 48); // frame sizes unknown
    w.out.extend_from_slice(&info(rate, channels, n, depth));
    w.put(0, 64);
    w.put(0, 64); // MD5 not computed
}

/// STREAMINFO's rate, channels, bits and length: the 8 bytes at [`FLAC_LENGTH_AT`].
fn info(rate: u32, channels: usize, n: u64, depth: Depth) -> [u8; 8] {
    let bits = u64::from(depth.bits());
    let v = (u64::from(rate) << 44) | ((channels as u64 - 1) << 41) | ((bits - 1) << 36) | (n & ((1 << 36) - 1));
    v.to_be_bytes()
}

/// Where a file's length sits: [`FlacStream::finish`]'s bytes go there.
pub const FLAC_LENGTH_AT: u64 = 18;

/// The frames a FLAC's STREAMINFO says it holds: a take cut off mid-write has every whole frame it wrote.
pub fn flac_length(path: &std::path::Path) -> Option<u64> {
    use std::io::{Read, Seek, SeekFrom};
    let mut head = [0u8; 8];
    let mut f = std::fs::File::open(path).ok()?;
    f.seek(SeekFrom::Start(FLAC_LENGTH_AT)).ok()?;
    f.read_exact(&mut head).ok()?;
    Some(u64::from_be_bytes(head) & ((1 << 36) - 1))
}

/// A 24-bit FLAC written as it records (a take): frames as their samples come, so a crash keeps all but the last
/// frame, and the length written over [`FLAC_LENGTH_AT`] as it grows ([`FlacStream::length`]) and at the end.
pub struct FlacStream {
    rate: u32,
    held: Vec<Vec<f32>>,
    frames: u64,
    total: u64,
}

impl FlacStream {
    /// 1 or 2 channels at `rate` Hz.
    pub fn new(channels: usize, rate: u32) -> Result<Self, Error> {
        if !(1..=2).contains(&channels) || !(1..1 << 20).contains(&rate) {
            return Err(Error::Unsupported("FLAC rate or channels"));
        }
        Ok(Self {
            rate,
            held: vec![Vec::with_capacity(BLOCK); channels],
            frames: 0,
            total: 0,
        })
    }

    /// The file's first bytes.
    pub fn head(&self) -> Vec<u8> {
        let mut w = Bits::default();
        head(&mut w, self.rate, self.held.len(), 0, Depth::Int24);
        w.out
    }

    /// Adds samples, a slice per channel (the shortest sets how many); gives the bytes of the frames now whole.
    pub fn push(&mut self, channels: &[&[f32]]) -> Vec<u8> {
        let n = channels.iter().map(|c| c.len()).min().unwrap_or(0);
        let mut w = Bits::default();
        let mut at = 0;
        while at < n {
            let take = (BLOCK - self.held[0].len()).min(n - at);
            for (h, c) in self.held.iter_mut().zip(channels.iter().cycle()) {
                h.extend_from_slice(&c[at..at + take]);
            }
            at += take;
            if self.held[0].len() == BLOCK {
                self.frame(&mut w);
            }
        }
        w.out
    }

    /// The last (short) frame's bytes, and the 8 bytes to write at [`FLAC_LENGTH_AT`].
    pub fn finish(&mut self) -> (Vec<u8>, [u8; 8]) {
        let mut w = Bits::default();
        if !self.held[0].is_empty() {
            self.frame(&mut w);
        }
        (w.out, self.length())
    }

    /// The 8 bytes to write at [`FLAC_LENGTH_AT`] for the frames given so far.
    pub fn length(&self) -> [u8; 8] {
        info(self.rate, self.held.len(), self.total, Depth::Int24)
    }

    fn frame(&mut self, w: &mut Bits) {
        let len = self.held[0].len();
        frame(
            w,
            &self.held,
            self.frames,
            0..len,
            self.rate,
            (Depth::Int24, &mut || 0.0),
        );
        self.frames += 1;
        self.total += len as u64;
        for h in &mut self.held {
            h.clear();
        }
    }
}

/// One frame of `range`, each channel's block converted to `depth` here (not the whole input at once); its dither from
/// `rand`.
fn frame<C: AsRef<[f32]>>(
    w: &mut Bits,
    channels: &[C],
    number: u64,
    range: std::ops::Range<usize>,
    rate: u32,
    (depth, rand): (Depth, &mut dyn FnMut() -> f64),
) {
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
    let size_code = match depth {
        Depth::Int16 => 0b100,
        Depth::Int24 => 0b110,
    };
    w.put(size_code << 1, 4); // and a reserved bit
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
    let top = f64::from((1 << (depth.bits() - 1)) - 1);
    let mut x = Vec::with_capacity(len);
    for ch in channels {
        x.clear();
        x.extend(ch.as_ref()[range.clone()].iter().map(|&v| {
            let x = if v.is_nan() {
                0.0
            } else {
                f64::from(v.clamp(-1.0, 1.0)) * top
            };
            let x = if depth == Depth::Int16 { x + rand() - rand() } else { x };
            js_round(x).clamp(-top - 1.0, top) as i32 // the dither can pass full scale
        }));
        subframe(w, &x, u32::from(depth.bits()));
    }
    w.align();
    let crc = crc16(&w.out[start..]);
    w.put(u64::from(crc), 16);
}

/// The smallest of constant, verbatim and fixed orders 0-4, for samples of `size` bits.
fn subframe(w: &mut Bits, x: &[i32], size: u32) {
    let sample = |w: &mut Bits, v: i32| w.put(i64::from(v) as u64, size);
    if x.iter().all(|&v| v == x[0]) {
        w.put(0, 8); // constant
        sample(w, x[0]);
        return;
    }
    let verbatim = u64::from(size) * x.len() as u64;
    let best = (0..=4usize)
        .filter(|&order| x.len() > order)
        .map(|order| {
            let u: Vec<u64> = (order..x.len()).map(|i| zigzag(residual(x, i, order))).collect();
            let rice = Rice::best(&u, x.len(), order);
            (u64::from(size) * order as u64 + rice.bits, order, u, rice)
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

#[cfg(test)]
mod stream_tests {
    use super::*;

    /// Streamed in odd pieces and patched, it is the whole-buffer file byte for byte; unpatched it still decodes.
    #[test]
    fn a_streamed_flac_equals_the_whole_one() {
        let l: Vec<f32> = (0..10_000).map(|i| (i as f32 * 0.01).sin() * 0.5).collect();
        let r: Vec<f32> = l.iter().map(|x| -x).collect();
        let whole = flac_bytes(&[&l, &r], 48_000).unwrap();
        let mut s = FlacStream::new(2, 48_000).unwrap();
        let mut file = s.head();
        for piece in [0..1, 1..4_097, 4_097..9_000, 9_000..10_000] {
            file.extend(s.push(&[&l[piece.clone()], &r[piece]]));
        }
        let cut = file.clone();
        let (last, length) = s.finish();
        file.extend(last);
        file[FLAC_LENGTH_AT as usize..FLAC_LENGTH_AT as usize + 8].copy_from_slice(&length);
        assert_eq!(file, whole);
        // a crash: no last frame, no length; what was written reads back
        let got = crate::decode(cut, Some("flac")).unwrap();
        assert_eq!(got.samples.len(), 2 * 8_192);
        // mono: one slice
        let mut m = FlacStream::new(1, 48_000).unwrap();
        let mut one = m.head();
        one.extend(m.push(&[&l]));
        let (last, length) = m.finish();
        one.extend(last);
        one[18..26].copy_from_slice(&length);
        assert_eq!(one, flac_bytes(&[&l], 48_000).unwrap());
    }
}
