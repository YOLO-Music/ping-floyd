//! Auto level: a slow gain rider on a mic strip, in place of the browser's `autoGainControl` today's app turns on
//! (`renderer/mix.ts`: "gain only, slow"). It measures the level over about half a second and moves the gain
//! toward [`TARGET_DB`] a few dB a second, holding it through pauses so room noise is never pulled up. A plain
//! gain: no ratio, no look-ahead, no added delay (peaks are Protect's job on the call bus).

use crate::Kernel;

/// The level it aims for, dBFS RMS: talking in a call.
pub const TARGET_DB: f32 = -20.0;
/// The lowest and highest gain it applies, dB.
pub const RANGE_DB: (f32, f32) = (-12.0, 24.0);
/// Under this level (dBFS RMS) it holds its gain: a pause, the gate closed, or (gate off) a room's hiss or fan.
const FLOOR_DB: f32 = -45.0;
/// dB per second up, and down (faster, so a shout comes down within a word or two).
const UP_DB_S: f32 = 3.0;
const DOWN_DB_S: f32 = 12.0;
/// dB per second down while the fast level is [`OVER_DB`] over the target: a shout after a quiet stretch comes
/// down within a syllable, so Hear and takes (no Protect there) aren't run hot.
const FAST_DB_S: f32 = 60.0;
const OVER_DB: f32 = 10.0;
/// Within this many dB of the target it leaves the gain alone, so it never hunts.
const DEAD_DB: f32 = 2.0;
/// The level detector's time constant, seconds.
const AVERAGE_S: f32 = 0.4;
/// The pause detector's: it stops the rider within a syllable of silence, before the slow level has fallen.
const PAUSE_S: f32 = 0.02;

fn power(db: f32) -> f32 {
    10f32.powf(db / 10.0)
}

/// The rider.
#[derive(Debug)]
pub struct AutoLevel {
    /// The detector: mean power over both sides, smoothed.
    level: f32,
    /// The same, fast: under the floor means a pause.
    now: f32,
    /// The gain applied now, linear.
    gain: f32,
    /// The detectors' coefficients and the per-frame gain steps up and down.
    k: f32,
    k_now: f32,
    up: f32,
    down: f32,
    fast: f32,
    /// Powers: the floor, and the dead band's bottom and top.
    floor: f32,
    low: f32,
    high: f32,
    over: f32,
    min: f32,
    max: f32,
}

impl AutoLevel {
    /// A rider at `sample_rate`, starting at 0 dB.
    #[must_use]
    pub fn new(sample_rate: f32) -> Self {
        let step = |db_s: f32| 10f32.powf(db_s / 20.0 / sample_rate);
        let smooth = |s: f32| 1.0 - (-1.0 / (s * sample_rate)).exp();
        Self {
            level: 0.0,
            now: 0.0,
            gain: 1.0,
            k: smooth(AVERAGE_S),
            k_now: smooth(PAUSE_S),
            up: step(UP_DB_S),
            down: 1.0 / step(DOWN_DB_S),
            fast: 1.0 / step(FAST_DB_S),
            floor: power(FLOOR_DB),
            low: power(TARGET_DB - DEAD_DB),
            high: power(TARGET_DB + DEAD_DB),
            over: power(TARGET_DB + OVER_DB),
            min: 10f32.powf(RANGE_DB.0 / 20.0),
            max: 10f32.powf(RANGE_DB.1 / 20.0),
        }
    }

    /// The gain applied now, dB.
    #[must_use]
    pub fn gain_db(&self) -> f32 {
        20.0 * self.gain.log10()
    }
}

impl Kernel for AutoLevel {
    fn tick(&mut self, l: f32, r: f32) -> (f32, f32) {
        let p = f32::midpoint(l * l, r * r);
        self.level += (p - self.level) * self.k;
        self.now += (p - self.now) * self.k_now;
        if self.now < 1e-20 {
            (self.level, self.now) = (0.0, 0.0); // silence decays toward denormals otherwise
        }
        if self.now > self.floor && self.level > self.floor {
            let out = self.level * self.gain * self.gain;
            // up only once the slow level has caught up with the fast one: no creep at each phrase's start
            if out < self.low && self.now * self.gain * self.gain < self.low {
                self.gain = (self.gain * self.up).min(self.max);
            } else if self.now * self.gain * self.gain > self.over {
                self.gain = (self.gain * self.fast).max(self.min);
            } else if out > self.high {
                self.gain = (self.gain * self.down).max(self.min);
            }
        }
        (l * self.gain, r * self.gain)
    }

    fn reset(&mut self) {
        (self.level, self.now, self.gain) = (0.0, 0.0, 1.0);
    }
}

#[cfg(test)]
mod tests {
    use super::{AutoLevel, TARGET_DB};
    use crate::Fx;
    use crate::tests::{SR, sine};

    /// RMS of `x` in dBFS.
    fn rms_db(x: &[f32]) -> f32 {
        10.0 * (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).log10()
    }

    /// Renders 20 s of a 220 Hz sine at `amp` in 480-frame blocks; gives back the output.
    fn ride(amp: f32) -> (Fx<AutoLevel>, Vec<f32>, Vec<f32>) {
        let mut fx = Fx::new(AutoLevel::new(SR));
        let input = sine(220.0, amp, 20 * 48_000);
        let mut out = input.clone();
        for block in out.chunks_mut(480) {
            fx.process(block, None);
        }
        (fx, input, out)
    }

    /// No zipper noise: the gain moves by a hair from one sample to the next, never in steps.
    fn smooth(input: &[f32], out: &[f32]) {
        let gains: Vec<f32> = input
            .iter()
            .zip(out)
            .filter(|(i, _)| i.abs() > 0.01)
            .map(|(i, o)| o / i)
            .collect();
        let jump = gains
            .windows(2)
            .map(|w| (20.0 * (w[1] / w[0]).log10()).abs())
            .fold(0.0, f32::max);
        // the sine's zero-ish samples skipped can span ~60 frames: 12 dB/s × 60 / 48 000 ≈ 0.015 dB
        assert!(jump < 0.02, "gain jumped {jump} dB");
    }

    #[test]
    fn a_quiet_voice_comes_up_to_the_target_smoothly() {
        let (fx, input, out) = ride(0.0141); // −40 dBFS RMS
        let end = rms_db(&out[out.len() - 48_000..]);
        assert!((end - TARGET_DB).abs() < 2.5, "ended at {end} dBFS");
        assert!(fx.kernel().gain_db() > 17.0);
        smooth(&input, &out);
    }

    #[test]
    fn a_loud_voice_comes_down_to_the_target_smoothly() {
        let (fx, input, out) = ride(0.447); // −10 dBFS RMS
        let end = rms_db(&out[out.len() - 48_000..]);
        assert!((end - TARGET_DB).abs() < 2.5, "ended at {end} dBFS");
        assert!((-12.0..-7.0).contains(&fx.kernel().gain_db()));
        smooth(&input, &out);
    }

    #[test]
    fn a_pause_holds_the_gain_and_noise_is_not_pulled_up() {
        let (mut fx, _, _) = ride(0.0141);
        let held = fx.kernel().gain_db();
        let mut hiss = sine(3_000.0, 0.000_5, 10 * 48_000); // −69 dBFS: under the floor
        fx.process(&mut hiss, None);
        assert!((fx.kernel().gain_db() - held).abs() < 0.3, "held through the pause");
    }

    #[test]
    fn a_shout_after_a_quiet_stretch_comes_down_within_half_a_second() {
        let (mut fx, _, _) = ride(0.0141); // about +18 dB
        let mut shout = sine(220.0, 0.447, 24_000); // −10 dBFS for 0.5 s
        fx.process(&mut shout, None);
        assert!(fx.kernel().gain_db() < 2.0, "still {} dB", fx.kernel().gain_db());
    }

    #[test]
    fn room_noise_with_the_gate_off_is_left_alone() {
        let (fx, _, _) = ride(0.004_5); // −50 dBFS: a fan, under the floor
        assert_eq!(fx.kernel().gain_db(), 0.0);
    }
}
