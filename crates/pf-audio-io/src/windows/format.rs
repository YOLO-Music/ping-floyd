//! Device sample formats, and which buffer sizes a device can really deliver.

use std::num::NonZeroU32;

use pf_audio::BufferSize;

/// Every size the engine offers (ADR-013).
const SIZES: [BufferSize; 3] = [BufferSize::F64, BufferSize::F128, BufferSize::F256];

/// A device's own fixed period: as one of [`SIZES`] when it is one, else [`BufferSize::Device`].
fn own(frames: u32) -> Option<BufferSize> {
    let n = NonZeroU32::new(frames)?;
    Some(
        SIZES
            .into_iter()
            .find(|b| b.frames() == frames as usize)
            .unwrap_or(BufferSize::Device(n)),
    )
}

/// One sample as a device stores it, little-endian.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SampleFormat {
    F32,
    I16,
    /// Packed in 3 bytes.
    I24,
    /// 32-bit, also 24 valid bits left-justified in 32 (WASAPI's 24-in-32).
    I32,
}

impl SampleFormat {
    pub(crate) const fn bytes(self) -> usize {
        match self {
            Self::I16 => 2,
            Self::I24 => 3,
            Self::F32 | Self::I32 => 4,
        }
    }

    /// Reads channel `channel` of `channels` interleaved from `src` into `dst`, one frame per sample.
    pub(crate) fn decode(self, src: &[u8], channels: usize, channel: usize, dst: &mut [f32]) {
        let n = self.bytes();
        for (d, frame) in dst.iter_mut().zip(src.chunks_exact(n * channels)) {
            let s = &frame[channel * n..channel * n + n];
            *d = match self {
                Self::F32 => f32::from_le_bytes([s[0], s[1], s[2], s[3]]),
                Self::I16 => f32::from(i16::from_le_bytes([s[0], s[1]])) / 32_768.0,
                Self::I24 => i32::from_le_bytes([0, s[0], s[1], s[2]]) as f32 / 2_147_483_648.0,
                Self::I32 => i32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f32 / 2_147_483_648.0,
            };
        }
    }

    /// Writes `src` into channel `channel` of `channels` interleaved in `dst`; integers saturate at ±1.
    pub(crate) fn encode(self, src: &[f32], dst: &mut [u8], channels: usize, channel: usize) {
        let n = self.bytes();
        for (s, frame) in src.iter().zip(dst.chunks_exact_mut(n * channels)) {
            let d = &mut frame[channel * n..channel * n + n];
            let x = f64::from(s.clamp(-1.0, 1.0));
            match self {
                Self::F32 => d.copy_from_slice(&s.to_le_bytes()),
                Self::I16 => d.copy_from_slice(&((x * 32_767.0).round() as i16).to_le_bytes()),
                Self::I24 => d.copy_from_slice(&((x * 8_388_607.0).round() as i32).to_le_bytes()[..3]),
                Self::I32 => d.copy_from_slice(&((x * 2_147_483_647.0).round() as i32).to_le_bytes()),
            }
        }
    }
}

/// `frames` at `rate` in WASAPI's 100 ns units, rounded.
pub(crate) fn hns(frames: usize, rate: u32) -> i64 {
    (i64::from(frames as u32) * 10_000_000 + i64::from(rate) / 2) / i64::from(rate)
}

/// Sizes a WASAPI shared low-latency stream can run: `IAudioClient3` takes a period from `min` to
/// `max` frames in steps of `fundamental`, and always the device's `default` period (M0a: a
/// Focusrite offers only 480, so that is all it lists).
pub(crate) fn shared_sizes(default: u32, fundamental: u32, min: u32, max: u32) -> Vec<BufferSize> {
    let mut sizes: Vec<BufferSize> = SIZES
        .into_iter()
        .filter(|b| {
            let f = b.frames() as u32;
            fundamental > 0 && (min..=max).contains(&f) && f.is_multiple_of(fundamental)
        })
        .collect();
    if let Some(own) = own(default).filter(|b| !sizes.contains(b)) {
        sizes.push(own);
        sizes.sort_by_key(|b| b.frames());
    }
    sizes
}

/// Sizes a WASAPI exclusive stream can run at `rate`: any period at least the device's minimum.
pub(crate) fn exclusive_sizes(min_period_hns: i64, rate: u32) -> Vec<BufferSize> {
    SIZES
        .into_iter()
        .filter(|b| hns(b.frames(), rate) >= min_period_hns)
        .collect()
}

/// The sizes an exclusive stream runs at the first of `rates` (the engine's), and the rates every
/// one of them runs at: a period of the same frames is shorter at a higher rate.
pub(crate) fn exclusive_modes(min_period_hns: i64, rates: &[u32]) -> (Vec<u32>, Vec<BufferSize>) {
    let sizes = rates
        .first()
        .map_or_else(Vec::new, |&r| exclusive_sizes(min_period_hns, r));
    let rates = rates
        .iter()
        .copied()
        .filter(|&r| sizes.iter().all(|b| hns(b.frames(), r) >= min_period_hns))
        .collect();
    (rates, sizes)
}

/// Sizes an ASIO driver offers: `granularity` -1 means powers of two from `min` to `max`, 0 (or
/// `min == max`) only `preferred`, the driver's own period, else steps of it from `min` (the ASIO SDK's
/// `getBufferSize`).
#[cfg_attr(not(feature = "asio"), allow(dead_code))]
pub(crate) fn asio_sizes(min: i32, max: i32, preferred: i32, granularity: i32) -> Vec<BufferSize> {
    if granularity == 0 || min == max {
        // one size only: the driver's own period, whatever it is
        return u32::try_from(preferred).ok().and_then(own).into_iter().collect();
    }
    SIZES
        .into_iter()
        .filter(|b| {
            let f = i32::from(b.frames() as u16);
            match granularity {
                -1 => (min..=max).contains(&f),
                g if g > 0 => (min..=max).contains(&f) && (f - min) % g == 0,
                _ => false,
            }
        })
        .collect()
}

#[cfg(test)]
#[allow(clippy::float_cmp)] // exact values are the point
mod tests {
    use super::*;
    use pf_audio::BufferSize::{F64, F128, F256};

    #[test]
    fn every_format_round_trips_through_its_bytes() {
        let src = [0.0, 0.5, -0.5, 0.999, -1.0];
        for f in [
            SampleFormat::F32,
            SampleFormat::I16,
            SampleFormat::I24,
            SampleFormat::I32,
        ] {
            // two channels interleaved; ours is channel 1, channel 0 stays zero
            let mut bytes = vec![0u8; src.len() * 2 * f.bytes()];
            f.encode(&src, &mut bytes, 2, 1);
            let (mut back, mut other) = ([9.0f32; 5], [9.0f32; 5]);
            f.decode(&bytes, 2, 1, &mut back);
            f.decode(&bytes, 2, 0, &mut other);
            assert_eq!(other, [0.0; 5], "{f:?}");
            let tolerance = [0.0, 1.0 / 16_384.0, 1.0 / 4_000_000.0, 1e-7][f as usize];
            for (a, b) in src.iter().zip(back) {
                assert!((a - b).abs() <= tolerance, "{f:?}: {a} came back as {b}");
            }
        }
    }

    #[test]
    fn integers_saturate_and_keep_their_sign() {
        let mut b = [0u8; 3];
        SampleFormat::I24.encode(&[4.0], &mut b, 1, 0);
        assert_eq!(b, [0xff, 0xff, 0x7f]);
        SampleFormat::I24.encode(&[-4.0], &mut b, 1, 0);
        let mut x = [0.0];
        SampleFormat::I24.decode(&b, 1, 0, &mut x);
        assert!(x[0] < -0.999_999);
        let mut b = [0u8; 2];
        SampleFormat::I16.encode(&[-0.25], &mut b, 1, 0);
        assert_eq!(i16::from_le_bytes(b), -8192);
    }

    #[test]
    fn periods_convert_to_100ns_and_back() {
        assert_eq!(hns(128, 48_000), 26_667);
        assert_eq!(hns(480, 48_000), 100_000);
        assert_eq!(hns(256, 44_100), 58_050);
    }

    #[test]
    fn shared_mode_lists_what_iaudioclient3_runs_and_the_devices_own_period() {
        let own = |n| BufferSize::Device(NonZeroU32::new(n).unwrap());
        assert_eq!(shared_sizes(480, 480, 480, 480), [own(480)]); // the Focusrite in M0a
        assert_eq!(shared_sizes(480, 32, 128, 480), [F128, F256, own(480)]);
        assert_eq!(shared_sizes(480, 48, 48, 480), [own(480)]); // 64, 128 and 256 aren't multiples of 48
        assert_eq!(shared_sizes(256, 32, 128, 480), [F128, F256]); // its own is one of ours
        assert_eq!(shared_sizes(441, 0, 0, 441), [own(441)]); // 44.1 kHz
        assert_eq!(shared_sizes(0, 0, 0, 480), []);
    }

    #[test]
    fn exclusive_mode_lists_periods_past_the_minimum() {
        assert_eq!(exclusive_sizes(30_000, 48_000), [F256]); // 3 ms: 144 frames
        assert_eq!(exclusive_sizes(13_333, 48_000), [F64, F128, F256]);
    }

    #[test]
    fn exclusive_mode_lists_only_rates_every_size_runs_at() {
        let all = [48_000, 44_100, 96_000, 88_200];
        // the Focusrite: 3 ms minimum, so 256 frames are too short at 88.2 and 96 kHz
        assert_eq!(exclusive_modes(30_000, &all), (vec![48_000, 44_100], vec![F256]));
        // 2 ms: 128 frames at 48 kHz, but only 1.33 ms at 96 kHz
        assert_eq!(exclusive_modes(20_000, &all), (vec![48_000, 44_100], vec![F128, F256]));
        assert_eq!(exclusive_modes(6_667, &all), (all.to_vec(), vec![F64, F128, F256]));
        assert_eq!(exclusive_modes(30_000, &[]), (vec![], vec![]));
    }

    #[test]
    fn asio_lists_what_the_driver_says() {
        assert_eq!(asio_sizes(64, 2048, 256, -1), [F64, F128, F256]);
        assert_eq!(asio_sizes(256, 256, 256, 0), [F256]);
        assert_eq!(asio_sizes(32, 1024, 128, 0), [F128]);
        let own = BufferSize::Device(NonZeroU32::new(512).unwrap());
        assert_eq!(asio_sizes(512, 512, 512, 0), [own]); // Voicemeeter's virtual ASIO
        assert_eq!(asio_sizes(512, 512, 512, -1), [own]);
        assert_eq!(asio_sizes(0, 0, 0, 0), []);
        assert_eq!(asio_sizes(48, 480, 96, 48), []);
        assert_eq!(asio_sizes(32, 512, 64, 32), [F64, F128, F256]);
    }
}
