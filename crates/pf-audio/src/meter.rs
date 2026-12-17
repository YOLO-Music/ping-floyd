//! Levels the audio thread publishes through atomics, for the UI's 30 Hz meters (ADR-026).

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

use crate::StripIndex;

/// Strips one engine can run, as pf-host's console.
pub const MAX_STRIPS: usize = 16;
/// Frames per published RMS value: one 30 Hz meter frame at 48 kHz.
const WINDOW: usize = 1_600;

/// One strip's levels, linear (1.0 is full scale).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Level {
    /// Post-fader peak since the last read.
    pub peak: f32,
    /// Post-fader RMS over the last ~33 ms.
    pub rms: f32,
    /// The raw input's peak since the last read, before the trim (the converter-clipping check).
    pub input_peak: f32,
}

#[derive(Default)]
pub(crate) struct StripMeter {
    peak: AtomicU32,
    rms: AtomicU32,
    input_peak: AtomicU32,
}

impl StripMeter {
    // A non-negative float's bits order like the float, so fetch_max keeps the highest.
    pub(crate) fn input(&self, peak: f32) {
        self.input_peak.fetch_max(peak.to_bits(), Relaxed);
    }

    pub(crate) fn post(&self, peak: f32) {
        self.peak.fetch_max(peak.to_bits(), Relaxed);
    }
}

/// Every strip's and bus's levels. The engine writes, any thread reads.
#[derive(Default)]
pub struct Meters {
    strips: [StripMeter; MAX_STRIPS],
    call_peak: AtomicU32,
    monitor_peak: AtomicU32,
    call_dropped: AtomicU64,
}

impl Meters {
    pub(crate) fn strip_meter(&self, strip: usize) -> Option<&StripMeter> {
        self.strips.get(strip)
    }

    /// A strip's levels; reading starts its peaks over.
    pub fn strip(&self, strip: StripIndex) -> Option<Level> {
        let m = self.strips.get(strip.0)?;
        let take = |a: &AtomicU32| f32::from_bits(a.swap(0, Relaxed));
        Some(Level {
            peak: take(&m.peak),
            rms: f32::from_bits(m.rms.load(Relaxed)),
            input_peak: take(&m.input_peak),
        })
    }

    /// The call bus's peak since the last read (unclamped: over 1.0 is over full scale).
    pub fn call_peak(&self) -> f32 {
        f32::from_bits(self.call_peak.swap(0, Relaxed))
    }

    /// The monitor output's peak since the last read, after its ±1 clamp.
    pub fn monitor_peak(&self) -> f32 {
        f32::from_bits(self.monitor_peak.swap(0, Relaxed))
    }

    /// Frames of call audio dropped because nobody drained the call ring in time.
    pub fn call_dropped_frames(&self) -> u64 {
        self.call_dropped.load(Relaxed)
    }

    pub(crate) fn buses(&self, call: f32, monitor: f32) {
        self.call_peak.fetch_max(call.to_bits(), Relaxed);
        self.monitor_peak.fetch_max(monitor.to_bits(), Relaxed);
    }

    pub(crate) fn dropped(&self, frames: usize) {
        self.call_dropped.fetch_add(frames as u64, Relaxed);
    }
}

/// The audio thread's running RMS sum, published once per [`WINDOW`].
#[derive(Default)]
pub(crate) struct Window {
    sum: f32,
    frames: usize,
}

impl Window {
    pub(crate) fn add(&mut self, l: &[f32], r: &[f32], meter: &StripMeter) {
        self.sum += l.iter().chain(r).map(|x| x * x).sum::<f32>();
        self.frames += l.len();
        if self.frames >= WINDOW {
            let rms = (self.sum / (2 * self.frames) as f32).sqrt();
            meter.rms.store(rms.to_bits(), Relaxed);
            *self = Self::default();
        }
    }
}
