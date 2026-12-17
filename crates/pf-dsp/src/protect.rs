//! Protect from clipping: a peak limiter for a call bus, ported from today's `renderer/protect.js` (our own MIT
//! code). Zero look-ahead, so no added delay: per sample the gain drops at once to what puts the louder side on
//! the ceiling (stereo linked: the image doesn't move) and recovers over ~80 ms. At rest it passes the samples
//! as they are, so it is bit-exact below the ceiling.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use crate::{Kernel, Param};

/// Seconds for the gain to recover.
const RELEASE_S: f32 = 0.08;

/// Protect's settings, and its gain-reduction readout for the master meter's amber bar.
#[derive(Clone, Debug)]
pub struct ProtectParams {
    /// The ceiling, linear: 1.0 is the strips' sum at 0 dBFS, so only peaks past full scale are turned down.
    pub ceiling: Param,
    /// The lowest gain since the last [`take_gain_reduction_db`](Self::take_gain_reduction_db), as `f32` bits.
    min_gain: Arc<AtomicU32>,
}

impl Default for ProtectParams {
    fn default() -> Self {
        Self {
            ceiling: Param::new(1.0),
            min_gain: Arc::new(AtomicU32::new(1f32.to_bits())),
        }
    }
}

impl ProtectParams {
    /// The most gain reduction since the last call, in dB (≤ 0; 0 while it isn't reducing), and starts over.
    /// For the UI's meter feed, off the audio thread.
    #[must_use]
    pub fn take_gain_reduction_db(&self) -> f32 {
        let g = f32::from_bits(self.min_gain.swap(1f32.to_bits(), Ordering::Relaxed));
        20.0 * g.log10()
    }
}

/// The Protect kernel.
#[derive(Debug)]
pub struct Protect {
    params: ProtectParams,
    /// Per sample, `1 − g` shrinks by this.
    k: f32,
    g: f32,
    min: f32,
}

impl Protect {
    /// A limiter at `sample_rate`.
    #[must_use]
    pub fn new(sample_rate: f32, params: ProtectParams) -> Self {
        Self {
            params,
            k: (-1.0 / (RELEASE_S * sample_rate)).exp(),
            g: 1.0,
            min: 1.0,
        }
    }
}

impl Kernel for Protect {
    fn begin(&mut self, _frames: usize) {
        // publish the last block's lowest gain: positive floats order like their bits, so fetch_min works
        self.params.min_gain.fetch_min(self.min.to_bits(), Ordering::Relaxed);
        self.min = 1.0;
    }

    fn tick(&mut self, l: f32, r: f32) -> (f32, f32) {
        let c = self.params.ceiling.get().max(1e-3);
        let x = l.abs().max(r.abs());
        if self.g < 1.0 {
            self.g = (1.0 - (1.0 - self.g) * self.k + 1e-7).min(1.0); // recovering; exactly 1 once there
        }
        if x * self.g > c {
            self.g = c / x; // instant attack: this sample lands on the ceiling
        }
        self.min = self.min.min(self.g);
        if self.g < 1.0 { (l * self.g, r * self.g) } else { (l, r) }
    }

    fn reset(&mut self) {
        self.g = 1.0;
    }
}

#[cfg(test)]
#[allow(clippy::float_cmp)] // bit-exactness is the point
mod tests {
    use super::{Protect, ProtectParams};
    use crate::Fx;
    use crate::tests::{SR, sine};

    #[test]
    fn holds_plus_12_dbfs_at_the_ceiling_from_the_first_sample() {
        let p = ProtectParams::default();
        let mut fx = Fx::new(Protect::new(SR, p.clone()));
        let mut l = sine(997.0, 4.0, 4_800); // +12 dBFS
        let mut r: Vec<f32> = l.iter().map(|v| v * 0.5).collect();
        let (l0, r0) = (l.clone(), r.clone());
        fx.process(&mut l, Some(&mut r));
        assert!(l.iter().chain(&r).all(|v| v.abs() <= 1.0 + 1e-6));
        assert!(l.iter().any(|v| v.abs() > 0.999), "the louder side reaches the ceiling");
        // stereo linked: each frame's two sides keep their ratio
        for i in 0..l.len() {
            assert!((l[i] * r0[i] - r[i] * l0[i]).abs() < 1e-5);
        }
        fx.process(&mut [0.0; 1], None); // its next block publishes the reduction
        let gr = p.take_gain_reduction_db();
        assert!((gr + 12.0).abs() < 0.1, "{gr} dB");
        fx.process(&mut vec![0.0; 48_000], None); // recovers
        fx.process(&mut [0.0; 1], None);
        assert!(p.take_gain_reduction_db() < -6.0, "the recovering block still reports");
        fx.process(&mut [0.0; 1], None);
        assert_eq!(p.take_gain_reduction_db(), 0.0, "at rest, and taking it started over");
    }

    #[test]
    fn quiet_audio_is_bit_exact_and_bit_exact_again_once_recovered() {
        let mut fx = Fx::new(Protect::new(SR, ProtectParams::default()));
        let quiet = sine(440.0, 0.9, 48_000);
        let mut x = quiet.clone();
        fx.process(&mut x, None);
        assert_eq!(x, quiet);
        let mut peak = vec![2.0_f32];
        fx.process(&mut peak, None);
        assert_eq!(peak, [1.0]);
        let mut x = quiet.clone();
        fx.process(&mut x, None);
        assert!(x[0] < quiet[0] || quiet[0] == 0.0, "still recovering");
        assert_eq!(x[30_000..], quiet[30_000..], "back at rest, exactly, within ~0.6 s");
    }

    #[test]
    fn recovers_over_about_80_ms() {
        let mut fx = Fx::new(Protect::new(SR, ProtectParams::default()));
        let mut x = vec![0.5_f32; 48_000];
        x[0] = 2.0; // 6 dB over: g drops to 0.5
        fx.process(&mut x, None);
        let g_at = |n: usize| x[n] / 0.5;
        assert_eq!(x[0], 1.0, "the peak lands on the ceiling");
        let tau = 3_840; // 80 ms
        assert!((g_at(tau) - (1.0 - 0.5 / std::f32::consts::E)).abs() < 0.01);
        assert_eq!(g_at(47_999), 1.0);
    }
}
