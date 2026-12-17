//! The mic's noise gate, ported from today's `renderer/noise-gate.js` (our own MIT code), like Discord's input
//! sensitivity. Opens when the level (RMS over both channels, the last 128 frames) passes the threshold, stays
//! open while it's above threshold − 6 dB and for [`HOLD_S`] after it drops, then fades out. No look-ahead, so
//! no added delay. The worklet measured each 128-frame render quantum; this slides the same 128-frame window
//! one frame at a time, so any block size behaves alike.

use crate::{Kernel, Param};

/// Seconds it stays open after the level drops: the gaps between words don't close it.
pub const HOLD_S: f32 = 0.25;
/// Seconds to open: fast enough to keep the start of a word, slow enough not to click.
const ATTACK_S: f32 = 0.002;
/// Seconds to close.
const RELEASE_S: f32 = 0.08;
/// The level window, frames: the worklet's render quantum.
const WINDOW: usize = 128;

/// The gate's settings.
#[derive(Clone, Debug)]
pub struct GateParams {
    /// The level that opens it, dBFS (−100..0).
    pub threshold: Param,
}

impl Default for GateParams {
    fn default() -> Self {
        Self {
            threshold: Param::new(-50.0),
        }
    }
}

/// The gate kernel.
#[derive(Debug)]
pub struct Gate {
    params: GateParams,
    sample_rate: f32,
    /// The last [`WINDOW`] frames' summed squares (both sides), and their running total.
    squares: [f32; WINDOW],
    at: usize,
    sum: f64,
    /// Mean power over the window that opens it, and that keeps it open (6 dB lower), from the threshold.
    open_at: f64,
    stay_at: f64,
    /// Frames left before it starts to close.
    hold: f32,
    gain: f32,
}

impl Gate {
    /// A gate at `sample_rate`, closed.
    #[must_use]
    pub fn new(sample_rate: f32, params: GateParams) -> Self {
        Self {
            params,
            sample_rate,
            squares: [0.0; WINDOW],
            at: 0,
            sum: 0.0,
            open_at: 0.0,
            stay_at: 0.0,
            hold: 0.0,
            gain: 0.0,
        }
    }
}

impl Kernel for Gate {
    fn begin(&mut self, _frames: usize) {
        let db = f64::from(self.params.threshold.get().clamp(-100.0, 0.0));
        // the worklet's mean is over every sample of both channels: 2 × WINDOW of them
        let per_window = 2.0 * WINDOW as f64;
        self.open_at = 10f64.powf(db / 10.0) * per_window;
        self.stay_at = 10f64.powf((db - 6.0) / 10.0) * per_window;
    }

    fn tick(&mut self, l: f32, r: f32) -> (f32, f32) {
        let sq = l * l + r * r;
        self.sum += f64::from(sq) - f64::from(self.squares[self.at]);
        self.squares[self.at] = sq;
        self.at = (self.at + 1) % WINDOW;
        if self.at == 0 {
            self.sum = self.squares.iter().map(|&s| f64::from(s)).sum(); // no rounding drift, once a window
        }
        if self.sum > if self.hold > 0.0 { self.stay_at } else { self.open_at } {
            self.hold = HOLD_S * self.sample_rate;
        } else {
            self.hold -= 1.0;
        }
        let open = self.hold > 0.0;
        self.gain = if open {
            (self.gain + 1.0 / (ATTACK_S * self.sample_rate)).min(1.0)
        } else {
            (self.gain - 1.0 / (RELEASE_S * self.sample_rate)).max(0.0)
        };
        (l * self.gain, r * self.gain)
    }

    fn reset(&mut self) {
        (self.squares, self.sum, self.hold, self.gain) = ([0.0; WINDOW], 0.0, 0.0, 0.0);
    }
}

#[cfg(test)]
#[allow(clippy::float_cmp)] // exact gains are the point
mod tests {
    use super::{Gate, GateParams};
    use crate::Fx;
    use crate::tests::{SR, sine};

    #[test]
    fn a_step_opens_it_within_the_attack_then_it_holds_and_fades_out() {
        let mut fx = Fx::new(Gate::new(SR, GateParams::default()));
        let mut x = vec![0.0_f32; 48_000];
        x[4_800..14_400].fill(0.1); // −20 dBFS for 200 ms, well over −50
        let input = x.clone();
        fx.process(&mut x, None);
        assert!(x[..4_800].iter().all(|&v| v == 0.0));
        assert!(x[4_800] < 0.1 && x[4_800] > 0.0, "the attack ramps in");
        assert_eq!(x[4_800 + 96], 0.1, "fully open after 2 ms");
        assert_eq!(x[4_800 + 96..14_400], input[4_800 + 96..14_400]);
        assert!(x[14_400..].iter().all(|&v| v == 0.0), "silence stays silence");
    }

    #[test]
    fn the_hold_bridges_gaps_and_the_release_fades_over_80_ms() {
        let mut fx = Fx::new(Gate::new(SR, GateParams::default()));
        let mut x = vec![0.1_f32; 4_800]; // open it
        fx.process(&mut x, None);
        let mut quiet = vec![0.001_f32; 48_000]; // −60 dBFS: under threshold and under threshold − 6
        fx.process(&mut quiet, None);
        let hold = 12_000 + 128; // 250 ms, counted once the window has emptied
        assert!(quiet[..hold - 128].iter().all(|&v| v == 0.001), "held open");
        let closed = hold + 3_840; // then 80 ms of fade
        assert!(quiet[hold + 1_920] > 0.0 && quiet[hold + 1_920] < 0.001);
        assert!(quiet[closed + 10..].iter().all(|&v| v == 0.0));
    }

    #[test]
    fn it_closes_on_noise_under_the_threshold_and_stays_open_on_hysteresis() {
        let p = GateParams::default();
        p.threshold.set(-20.0);
        let mut fx = Fx::new(Gate::new(SR, p));
        let mut x = sine(300.0, 0.05, 9_600); // −29 dB RMS: under −20
        fx.process(&mut x, None);
        assert!(x.iter().all(|&v| v == 0.0), "never opens");
        let mut loud = sine(300.0, 0.2, 4_800); // −17 dB RMS: opens
        fx.process(&mut loud, None);
        let mut middle = sine(300.0, 0.1, 96_000); // −23 dB RMS: above −26, so it stays open
        let want = middle.clone();
        fx.process(&mut middle, None);
        assert_eq!(middle, want);
    }

    #[test]
    fn the_threshold_moves_live() {
        let p = GateParams::default();
        let mut fx = Fx::new(Gate::new(SR, p.clone()));
        let mut x = vec![0.01_f32; 4_800]; // −40 dBFS: open at −50
        fx.process(&mut x, None);
        assert_eq!(x[4_799], 0.01);
        p.threshold.set(0.0); // "with the threshold at the top: silence arrives"
        let mut x = vec![0.01_f32; 48_000];
        fx.process(&mut x, None);
        assert!(x[24_000..].iter().all(|&v| v == 0.0));
    }
}
