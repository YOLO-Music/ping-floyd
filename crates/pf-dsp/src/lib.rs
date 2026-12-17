//! Our own DSP: the mic's noise gate and Auto level, and the call bus's Protect limiter and soft clip. Ports of our own MIT
//! worklets (`renderer/noise-gate.js`, `renderer/protect.js`, `SOFT_CLIP` in `renderer/mix.ts`), and Auto level,
//! written new to stand in for the browser's auto gain ("gain only, slow"); nothing else (ADR-050). Reverb, delay, EQ and compressor are left to plug-ins (owner, 2026-12-16).
//!
//! Each processor is a [`Kernel`] wrapped in [`Fx`], which gives it the insert slot's shape (process a block in
//! place, soft bypass, reset). Everything on the audio path follows ADR-032: no allocating, locking or panicking
//! in [`Fx::process`], parameters arrive through [`Param`] atomics, and nothing goes denormal. `pf-dsp` depends on
//! nothing of ours (ADR-020), so `pf-audio` adapts [`Fx`] to its `Insert`.

mod auto_level;
mod denoise;
mod gate;
mod protect;
mod soft_clip;

pub use auto_level::AutoLevel;
pub use denoise::Denoise;
pub use gate::{Gate, GateParams};
pub use protect::{Protect, ProtectParams};
pub use soft_clip::{SoftClip, soft_clip};

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

/// One parameter, shared between the UI (which sets it) and the audio thread (which reads it).
/// Cloning gives another handle to the same value.
#[derive(Clone, Debug)]
pub struct Param(Arc<AtomicU32>);

impl Param {
    /// A parameter holding `value`.
    #[must_use]
    pub fn new(value: f32) -> Self {
        Self(Arc::new(AtomicU32::new(value.to_bits())))
    }

    /// Sets the value. A NaN or infinity is ignored: it would poison the audio.
    pub fn set(&self, value: f32) {
        if value.is_finite() {
            self.0.store(value.to_bits(), Ordering::Relaxed);
        }
    }

    /// The current value.
    #[must_use]
    pub fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Relaxed))
    }
}

/// A DSP algorithm run one stereo frame at a time. [`Fx`] drives it.
pub trait Kernel: Send {
    /// Called before each block of `frames` frames.
    fn begin(&mut self, frames: usize) {
        let _ = frames;
    }

    /// One stereo frame in, one out. A mono strip passes its one channel as both sides and keeps the left.
    fn tick(&mut self, l: f32, r: f32) -> (f32, f32);

    /// Clears any state without allocating.
    fn reset(&mut self);
}

/// Frames the bypass crossfade takes: 5 ms at 48 kHz, so bypassing never clicks.
const BYPASS_FRAMES: u16 = 240;

/// A [`Kernel`] as an insert: processes blocks in place and has a soft bypass. Adds no latency.
#[derive(Debug)]
pub struct Fx<K> {
    kernel: K,
    bypass: bool,
    /// Frames into the crossfade: [`BYPASS_FRAMES`] in use, 0 bypassed. Counted, so both ends are exact.
    fade: u16,
}

impl<K: Kernel> Fx<K> {
    /// Wraps `kernel`, in use.
    pub fn new(kernel: K) -> Self {
        Self {
            kernel,
            bypass: false,
            fade: BYPASS_FRAMES,
        }
    }

    /// Wraps `kernel`, already bypassed: nothing fades in or out at its start.
    pub fn bypassed(kernel: K) -> Self {
        Self {
            bypass: true,
            fade: 0,
            ..Self::new(kernel)
        }
    }

    /// Whether it's bypassed (or going there).
    pub fn is_bypassed(&self) -> bool {
        self.bypass
    }

    /// The wrapped kernel.
    pub fn kernel(&self) -> &K {
        &self.kernel
    }

    /// Processes one block in place, of any size. `right` is `None` for a mono strip. Real-time safe.
    pub fn process(&mut self, left: &mut [f32], mut right: Option<&mut [f32]>) {
        let frames = right.as_ref().map_or(left.len(), |r| r.len().min(left.len()));
        self.kernel.begin(frames);
        for i in 0..frames {
            let l = left[i];
            let r = right.as_ref().map_or(l, |r| r[i]);
            let (ol, or) = match (self.bypass, self.fade) {
                (false, BYPASS_FRAMES) => self.kernel.tick(l, r),
                (true, 0) => {
                    self.kernel.tick(0.0, 0.0); // bypassed: any state dies out, so nothing stale comes back later
                    (l, r)
                }
                (bypass, fade) => {
                    self.fade = if bypass { fade - 1 } else { fade + 1 };
                    let (el, er) = self.kernel.tick(l, r);
                    match self.fade {
                        0 => (l, r),
                        BYPASS_FRAMES => (el, er),
                        f => {
                            let wet = f32::from(f) / f32::from(BYPASS_FRAMES);
                            (l + (el - l) * wet, r + (er - r) * wet)
                        }
                    }
                }
            };
            left[i] = ol;
            if let Some(right) = right.as_mut() {
                right[i] = or;
            }
        }
    }

    /// Bypasses or restores the kernel, crossfading over 5 ms. While bypassed it keeps running on silence,
    /// as a plug-in's soft bypass does.
    pub fn set_bypass(&mut self, on: bool) {
        self.bypass = on;
    }

    /// Clears the kernel's state without allocating, e.g. after a transport jump.
    pub fn reset(&mut self) {
        self.kernel.reset();
    }
}

#[cfg(test)]
#[global_allocator]
static ALLOC: assert_no_alloc::AllocDisabler = assert_no_alloc::AllocDisabler;

#[cfg(test)]
mod tests;
