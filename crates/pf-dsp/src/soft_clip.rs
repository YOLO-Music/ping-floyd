//! The call bus's soft clip, `SOFT_CLIP` in today's `renderer/mix.ts` (our own MIT code): bit-exact below
//! −6 dBFS, then a tanh knee with slope 1 at the knee up to a −1 dBFS ceiling. No oversampling or look-ahead,
//! so no added delay. Today's curve is a 4097-point table over ±4 behind a 0.25 bus gain; this is the same
//! function in the bus's own scale, without the table's steps.

use crate::Kernel;

/// Where the curve leaves the straight line: −6 dBFS.
const KNEE: f32 = 0.5;
/// How far above the knee the curve can rise: the ceiling is `KNEE + RANGE`, 0.89 (−1 dBFS).
const RANGE: f32 = 0.39;

/// Shapes one sample: `x` itself below −6 dBFS, never past −1 dBFS.
#[must_use]
pub fn soft_clip(x: f32) -> f32 {
    let a = x.abs();
    if a < KNEE {
        x
    } else {
        (KNEE + RANGE * ((a - KNEE) / RANGE).tanh()).copysign(x)
    }
}

/// The soft clip as a kernel, for a bus's last stage. Stateless.
#[derive(Clone, Copy, Debug, Default)]
pub struct SoftClip;

impl Kernel for SoftClip {
    fn tick(&mut self, l: f32, r: f32) -> (f32, f32) {
        (soft_clip(l), soft_clip(r))
    }

    fn reset(&mut self) {}
}

#[cfg(test)]
#[allow(clippy::float_cmp)] // bit-exactness is the point
mod tests {
    use super::soft_clip;

    #[test]
    fn bit_exact_below_minus_6_dbfs() {
        for i in 0..=10_000 {
            let x = 0.499_99 * i as f32 / 10_000.0;
            assert_eq!(soft_clip(x), x);
            assert_eq!(soft_clip(-x), -x);
        }
    }

    #[test]
    fn tops_out_at_minus_1_dbfs_and_rises_smoothly() {
        let ceiling = 10f32.powf(-1.0 / 20.0);
        let mut last = 0.0;
        for i in 0..=100_000 {
            let x = 16.0 * i as f32 / 100_000.0; // up to +24 dBFS
            let y = soft_clip(x);
            assert!(y >= last && y <= ceiling + 1e-3, "{x} -> {y}");
            assert_eq!(soft_clip(-x), -y);
            last = y;
        }
        assert!(
            (soft_clip(4.0) - 0.89).abs() < 1e-3,
            "+12 dBFS lands on today's curve end"
        );
        // slope 1 at the knee: no kink
        let d = 1e-3;
        assert!(((soft_clip(0.5 + d) - soft_clip(0.5)) / d - 1.0).abs() < 0.01);
    }

    #[test]
    fn matches_todays_table() {
        // mix.ts: u = 4 (k / 2048 − 1), curve[k] = |u| < 0.5 ? u : sign(u) (0.5 + 0.39 tanh((|u| − 0.5) / 0.39))
        for k in 0..4_097 {
            let u = 4.0 * (f64::from(k) / 2_048.0 - 1.0);
            let a = u.abs();
            let want = if a < 0.5 {
                u
            } else {
                u.signum() * (0.5 + 0.39 * ((a - 0.5) / 0.39).tanh())
            };
            assert!((f64::from(soft_clip(u as f32)) - want).abs() < 1e-6, "k = {k}");
        }
    }
}
