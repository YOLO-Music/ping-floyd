//! Levels the audio thread publishes through atomics, for the UI's 30 Hz meters (ADR-026).

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

use crate::StripIndex;

/// Strips one engine can run, as pf-host's console.
pub const MAX_STRIPS: usize = 16;
/// Frames per published RMS value: one 30 Hz meter frame at 48 kHz.
const WINDOW: usize = 1_600;
/// Frames a published peak stays before a lower one replaces it: 100 ms, so every reader polling at least
/// that often sees every peak, and no reader takes one from another.
pub(crate) const HOLD: usize = 4_800;

/// One strip's levels, linear (1.0 is full scale).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Level {
    /// Post-fader peak, held 100 ms.
    pub peak: f32,
    /// Post-fader RMS over the last ~33 ms.
    pub rms: f32,
    /// The raw input's peak before the trim (the converter-clipping check), held 100 ms.
    pub input_peak: f32,
    /// The gain Auto level applies now, dB (0 without it or off).
    pub auto_db: f32,
}

#[derive(Default)]
pub(crate) struct StripMeter {
    peak: AtomicU32,
    rms: AtomicU32,
    input_peak: AtomicU32,
    auto_db: AtomicU32,
}

impl StripMeter {
    /// The gain Auto level applies now, dB.
    pub(crate) fn put_auto(&self, db: f32) {
        self.auto_db.store(db.to_bits(), Relaxed);
    }

    fn clear(&self) {
        for a in [&self.peak, &self.rms, &self.input_peak, &self.auto_db] {
            a.store(0, Relaxed);
        }
    }
}

/// Every strip's and bus's levels. The engine writes, any number of readers read; reading changes nothing.
#[derive(Default)]
pub struct Meters {
    strips: [StripMeter; MAX_STRIPS],
    call_peak: AtomicU32,
    monitor_peak: AtomicU32,
    call_dropped: AtomicU64,
}

fn load(a: &AtomicU32) -> f32 {
    f32::from_bits(a.load(Relaxed))
}

impl Meters {
    pub(crate) fn strip_meter(&self, strip: usize) -> Option<&StripMeter> {
        self.strips.get(strip)
    }

    /// A strip's levels. Read at least every 100 ms to see every peak.
    pub fn strip(&self, strip: StripIndex) -> Option<Level> {
        let m = self.strips.get(strip.0)?;
        Some(Level {
            peak: load(&m.peak),
            rms: load(&m.rms),
            input_peak: load(&m.input_peak),
            auto_db: load(&m.auto_db),
        })
    }

    /// The call bus's peak, held 100 ms (unclamped: over 1.0 is over full scale).
    pub fn call_peak(&self) -> f32 {
        load(&self.call_peak)
    }

    /// The monitor output's peak after its ±1 clamp, held 100 ms.
    pub fn monitor_peak(&self) -> f32 {
        load(&self.monitor_peak)
    }

    /// Frames of call audio dropped because nobody drained the call ring in time.
    pub fn call_dropped_frames(&self) -> u64 {
        self.call_dropped.load(Relaxed)
    }

    pub(crate) fn bus_peaks(&self) -> (&AtomicU32, &AtomicU32) {
        (&self.call_peak, &self.monitor_peak)
    }

    /// Zeroes the meters of strips at `from` and past, which the graph no longer has.
    pub(crate) fn clear_from(&self, from: usize) {
        self.strips.iter().skip(from).for_each(StripMeter::clear);
    }

    pub(crate) fn dropped(&self, frames: usize) {
        self.call_dropped.fetch_add(frames as u64, Relaxed);
    }
}

/// A peak published and held for [`HOLD`] frames, unless a higher one comes.
#[derive(Default)]
pub(crate) struct Hold {
    value: f32,
    age: usize,
}

impl Hold {
    pub(crate) fn update(&mut self, peak: f32, frames: usize, into: &AtomicU32) {
        if peak >= self.value || self.age >= HOLD {
            self.value = peak;
            self.age = 0;
        } else {
            self.age += frames;
        }
        into.store(self.value.to_bits(), Relaxed);
    }
}

/// A strip's meter state on the audio thread: the running RMS sum, published once per [`WINDOW`], and the held
/// peaks.
#[derive(Default)]
pub(crate) struct Window {
    sum: f32,
    frames: usize,
    peak: Hold,
    input: Hold,
}

impl Window {
    pub(crate) fn input(&mut self, peak: f32, frames: usize, meter: &StripMeter) {
        self.input.update(peak, frames, &meter.input_peak);
    }

    /// One block's post-fader peak and sum of squares (both sides).
    pub(crate) fn post(&mut self, peak: f32, squares: f32, frames: usize, meter: &StripMeter) {
        self.peak.update(peak, frames, &meter.peak);
        self.sum += squares;
        self.frames += frames;
        if self.frames >= WINDOW {
            let rms = (self.sum / (2 * self.frames) as f32).sqrt();
            meter.rms.store(rms.to_bits(), Relaxed);
            self.sum = 0.0;
            self.frames = 0;
        }
    }
}

#[cfg(test)]
#[allow(clippy::float_cmp)] // exact values are the point of these tests
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

    use super::{HOLD, Hold};

    #[test]
    fn a_peak_holds_then_falls_and_reading_never_clears_it() {
        let (mut hold, at) = (Hold::default(), AtomicU32::new(0));
        let read = || f32::from_bits(at.load(Relaxed));
        hold.update(1.0, 480, &at);
        for _ in 0..HOLD / 480 {
            hold.update(0.1, 480, &at);
            assert_eq!((read(), read()), (1.0, 1.0), "held, for every reader");
        }
        hold.update(0.1, 480, &at);
        assert_eq!(read(), 0.1);
        hold.update(0.5, 480, &at);
        assert_eq!(read(), 0.5, "a higher one replaces it at once");
    }
}
