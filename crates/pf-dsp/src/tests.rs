//! Checks every processor shares: 10 minutes of random input without a NaN, an infinity or a denormal, no
//! allocation in `process`, any block size, and the soft bypass.

#![allow(clippy::float_cmp)] // exact values are the point of these tests

use crate::{AutoLevel, Denoise, Fx, Gate, GateParams, Kernel, Protect, ProtectParams, SoftClip};
use assert_no_alloc::assert_no_alloc;

pub(crate) const SR: f32 = 48_000.0;

/// `frames` of a sine at `hz` with peak `amp`, from phase 0.
pub(crate) fn sine(hz: f32, amp: f32, frames: usize) -> Vec<f32> {
    (0..frames)
        .map(|i| amp * (std::f32::consts::TAU * hz * i as f32 / SR).sin())
        .collect()
}

/// A small deterministic PRNG (xorshift32), so a failure replays.
struct Rng(u32);

impl Rng {
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0
    }

    /// Uniform in [0, 1).
    fn unit(&mut self) -> f32 {
        (self.next() >> 8) as f32 / (1 << 24) as f32
    }
}

/// The largest block the engine hands an insert (`pf_audio::MAX_BLOCK`).
const MAX_BLOCK: usize = 2_048;

/// Ten minutes at 48 kHz of noise at random levels (silence to +24 dBFS) in random block sizes, with the
/// parameters and bypass changed at random, checked for NaN, infinity and denormals, all under `assert_no_alloc`.
fn soak<K: Kernel>(fx: Fx<K>, change: impl FnMut(&mut Rng)) {
    soak_for(fx, 10 * 60, change);
}

/// [`soak`] for `secs` seconds.
fn soak_for<K: Kernel>(mut fx: Fx<K>, secs: usize, mut change: impl FnMut(&mut Rng)) {
    let mut rng = Rng(0x9E37_79B9);
    let (mut l, mut r) = ([0.0_f32; MAX_BLOCK], [0.0_f32; MAX_BLOCK]);
    let mut left = secs * 48_000;
    let mut level = 0.0_f32;
    while left > 0 {
        let n = (1 + rng.next() as usize % MAX_BLOCK).min(left);
        left -= n;
        if rng.unit() < 0.05 {
            // silence a fifth of the time, so tails decay toward denormals; else −120..+24 dBFS
            level = if rng.unit() < 0.2 {
                0.0
            } else {
                10f32.powf((rng.unit() * 144.0 - 120.0) / 20.0)
            };
            change(&mut rng);
            if rng.unit() < 0.2 {
                fx.set_bypass(rng.unit() < 0.5);
            }
        }
        for s in l[..n].iter_mut().chain(&mut r[..n]) {
            *s = level * (2.0 * rng.unit() - 1.0);
        }
        let mono = rng.unit() < 0.1;
        assert_no_alloc(|| fx.process(&mut l[..n], if mono { None } else { Some(&mut r[..n]) }));
        for &s in l[..n].iter().chain(&r[..n]) {
            assert!(
                s.is_finite() && (s == 0.0 || s.is_normal()),
                "{s} after {left} frames left"
            );
        }
    }
}

#[test]
fn ten_minutes_of_random_input_through_the_gate() {
    let p = GateParams::default();
    soak(Fx::new(Gate::new(SR, p.clone())), |rng| {
        p.threshold.set(-100.0 * rng.unit());
    });
}

#[test]
fn ten_minutes_of_random_input_through_auto_level() {
    soak(Fx::new(AutoLevel::new(SR)), |_| {});
}

#[test]
fn ten_minutes_of_random_input_through_protect() {
    let p = ProtectParams::default();
    soak(Fx::new(Protect::new(SR, p.clone())), |rng| {
        p.ceiling.set(0.1 + rng.unit());
        let _ = p.take_gain_reduction_db();
    });
}

#[test]
fn ten_minutes_of_random_input_through_the_soft_clip() {
    soak(Fx::new(SoftClip), |_| ());
}

#[test]
fn bypass_crossfades_over_5_ms_and_passes_the_input_untouched() {
    let mut fx = Fx::new(SoftClip);
    let mut x = vec![2.0_f32; 480];
    fx.set_bypass(true);
    fx.process(&mut x, None);
    let clipped = crate::soft_clip(2.0);
    assert!(x[0] < 2.0 && x[0] > clipped, "fades, doesn't jump");
    assert!(x.windows(2).all(|w| w[1] >= w[0]));
    assert!(
        x[240..].iter().all(|&v| v == 2.0),
        "bypassed after 240 frames: untouched"
    );
    fx.set_bypass(false);
    let mut x = vec![2.0_f32; 480];
    fx.process(&mut x, None);
    assert!(x[240..].iter().all(|&v| v == clipped), "back in use after 240 frames");
}

#[test]
fn a_bypassed_gate_lets_its_state_die_out() {
    let p = GateParams::default();
    let mut fx = Fx::new(Gate::new(SR, p));
    let mut x = vec![0.1_f32; 4_800]; // open
    fx.process(&mut x, None);
    fx.set_bypass(true);
    let mut x = vec![0.1_f32; 48_000];
    fx.process(&mut x, None);
    assert!(x[240..].iter().all(|&v| v == 0.1));
    fx.set_bypass(false); // the gate ran on silence meanwhile, so it comes back closed: no stale "open"
    let mut x = vec![0.000_1_f32; 4_800]; // −80 dBFS: under its −50 threshold
    fx.process(&mut x, None);
    assert!(x[240..].iter().all(|&v| v == 0.0));
}

#[test]
fn any_block_size_gives_the_same_output() {
    let input: Vec<f32> = {
        let mut rng = Rng(7);
        (0..9_600)
            .map(|i| {
                if i % 3_000 < 1_500 {
                    3.0 * (2.0 * rng.unit() - 1.0)
                } else {
                    0.0
                }
            })
            .collect()
    };
    let run = |block: usize| {
        let mut gate = Fx::new(Gate::new(SR, GateParams::default()));
        let mut protect = Fx::new(Protect::new(SR, ProtectParams::default()));
        let mut x = input.clone();
        for chunk in x.chunks_mut(block) {
            gate.process(chunk, None);
            protect.process(chunk, None);
        }
        x
    };
    let whole = run(9_600);
    for block in [1, 64, 128, 256, MAX_BLOCK] {
        assert_eq!(run(block), whole, "block {block}");
    }
}

/// Runs two frames of sound through `fx`, as its thread's first process does: the FFT planner `nnnoiseless` uses
/// is per thread and allocates once, the first time it runs there (shortcut: the engine's audio thread pays that
/// once, at its first Strong frame; a patched copy with its own plans would not).
fn warm(mut fx: Fx<Denoise>) -> Fx<Denoise> {
    fx.process(&mut sine(220.0, 0.2, 1_000), None);
    fx.reset();
    fx
}

#[test]
fn a_thread_warmed_once_runs_any_new_denoiser_without_allocating() {
    Denoise::warm_thread();
    let mut fx = Fx::new(Denoise::new());
    let mut x = sine(220.0, 0.2, 4_800);
    assert_no_alloc(|| {
        Denoise::warm_thread(); // warm already: nothing
        fx.process(&mut x, None);
    });
}

#[test]
fn a_minute_of_random_input_through_rnnoise() {
    // the network is slow unoptimised, so a minute here, not ten
    soak_for(warm(Fx::new(Denoise::new())), 60, |_| ());
}

#[test]
fn rnnoise_takes_steady_hiss_down_and_adds_10_ms() {
    let mut rng = Rng(11);
    let mut fx = warm(Fx::new(Denoise::new()));
    let hiss: Vec<f32> = (0..96_000).map(|_| 0.1 * (2.0 * rng.unit() - 1.0)).collect();
    let mut x = hiss.clone();
    for chunk in x.chunks_mut(64) {
        assert_no_alloc(|| fx.process(chunk, None));
    }
    let energy = |v: &[f32]| v[72_000..].iter().map(|s| s * s).sum::<f32>();
    assert!(
        energy(&x) < energy(&hiss) * 0.1,
        "steady hiss is at least 10 dB down after half a second"
    );
    // the delay: the very first frame out is the silence the first one in was waiting behind
    assert!(x[..Denoise::LATENCY].iter().all(|&v| v == 0.0));
}

#[test]
fn rnnoise_on_silence_stays_silent_and_a_bypassed_one_passes_the_input() {
    let mut fx = warm(Fx::bypassed(Denoise::new()));
    let mut x = vec![0.1_f32; 4_800];
    assert_no_alloc(|| fx.process(&mut x, None));
    assert!(x.iter().all(|&v| v == 0.1));
    let mut fx = warm(Fx::new(Denoise::new()));
    let mut x = vec![0.0_f32; 4_800];
    fx.process(&mut x, None);
    assert!(x.iter().all(|&v| v == 0.0));
}
