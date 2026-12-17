//! What the app and the engine share in memory: the audio rings (the call bus, what was played, each friend's
//! received track), the meters and the crash marker. Only atomics, so both processes read and write it without
//! `unsafe`; `os` maps it.

use std::sync::atomic::{
    AtomicU32, AtomicU64,
    Ordering::{Acquire, Relaxed, Release},
};

use pf_audio::{Level, MAX_STRIPS};

/// Samples (interleaved stereo) the call and played rings hold: 170 ms at 48 kHz, a power of two.
pub(crate) const RING: usize = 1 << 14;
/// Samples a friend's ring holds: 340 ms, at least pf-rtc's `RING` (twice its stall limit).
pub const FRIEND_RING: usize = 1 << 15;
/// Received tracks the engine plays at once: 8 friends, each a voice and an instrument.
pub const FRIENDS: usize = 16;
/// A friend's ring starts playing once it holds this many frames, and waits for it again after running dry, as
/// pf-rtc's `Incoming::read` does (its `TARGET`; pf-desktop's call test checks they match).
pub const PRIME_FRAMES: usize = 720;
/// Past this many frames a friend's ring holds a stall's backlog: the engine skips back to [`PRIME_FRAMES`] at once
/// (pf-rtc's `STALL`, checked the same way).
pub const STALL_FRAMES: usize = 4_800;
/// Layout version and size, so an engine from another build refuses the mapping instead of misreading it.
pub(crate) const MAGIC: u32 = 0x7066_0002 ^ (size_of::<Shared>() as u32);

/// The shared block. All-zero is its valid empty state (a fresh mapping is zeroed).
#[repr(C)]
pub(crate) struct Shared {
    pub(crate) magic: AtomicU32,
    /// The slot whose insert the audio thread is in, `tag(strip, slot)`, else 0: the crash marker.
    pub(crate) running: AtomicU32,
    /// The slot whose plug-in the engine is loading, else 0.
    pub(crate) loading: AtomicU32,
    /// Engine → app: the call bus.
    pub(crate) call: Ring,
    /// Engine → app: what the output pair played (friends and the monitor), voice mode's echo reference.
    pub(crate) played: Ring,
    /// App → engine: each received track, played on the monitor pair at its own gain.
    pub(crate) friends: [Friend; FRIENDS],
    pub(crate) meters: SharedMeters,
}

/// One received track's slot: its ring, the gain the app sets (f32 bits: 0, silence, until it does), and its
/// peak before that gain for the speaking ring (kept until the app reads it).
#[repr(C)]
pub(crate) struct Friend {
    pub(crate) ring: Ring<FRIEND_RING>,
    pub(crate) gain: AtomicU32,
    pub(crate) peak: AtomicU32,
}

/// A single-producer, single-consumer ring of `f32` samples. Positions only grow; the writer owns `write`, the
/// reader `read`. Samples go in as bits through relaxed atomics, published by the release store of `write`.
#[repr(C)]
pub(crate) struct Ring<const N: usize = RING> {
    write: AtomicU64,
    read: AtomicU64,
    /// Frames dropped because the ring was full.
    dropped: AtomicU64,
    data: [AtomicU32; N],
}

/// pf-audio's meters, copied across ~200 times a second. Peaks are kept until the app reads them.
#[repr(C)]
pub(crate) struct SharedMeters {
    strips: [[AtomicU32; 3]; MAX_STRIPS],
    call_peak: AtomicU32,
    monitor_peak: AtomicU32,
}

/// The crash marker's value for a slot: never 0.
pub(crate) fn tag(strip: usize, slot: usize) -> u32 {
    ((strip as u32 + 1) << 8) | slot as u32
}

/// The slot a crash marker names, if any.
pub(crate) fn untag(tag: u32) -> Option<(usize, usize)> {
    (tag != 0).then(|| ((tag >> 8) as usize - 1, (tag & 0xff) as usize))
}

impl<const N: usize> Ring<N> {
    /// Samples waiting to be read.
    pub(crate) fn available(&self) -> usize {
        (self.write.load(Acquire) - self.read.load(Acquire)) as usize
    }

    /// Writes all of `samples`, or nothing when they don't fit (counted as dropped frames). Writer only.
    pub(crate) fn push(&self, samples: &[f32]) -> bool {
        self.push_with(samples.len(), |i| samples[i])
    }

    /// Writes both parts one after the other (an `rtrb` chunk's two halves), all or nothing. Writer only.
    pub(crate) fn push_parts(&self, [a, b]: [&[f32]; 2]) -> bool {
        self.push_with(a.len() + b.len(), |i| {
            a.get(i).copied().unwrap_or_else(|| b[i - a.len()])
        })
    }

    /// Writes the `n` samples `f` makes from their index, all or nothing (counted as dropped frames). Writer only.
    pub(crate) fn push_with(&self, n: usize, f: impl Fn(usize) -> f32) -> bool {
        let write = self.write.load(Relaxed);
        let used = (write - self.read.load(Acquire)) as usize;
        if N - used < n {
            self.dropped.fetch_add(n as u64 / 2, Relaxed);
            return false;
        }
        for i in 0..n {
            self.data[(write as usize + i) % N].store(f(i).to_bits(), Relaxed);
        }
        self.write.store(write + n as u64, Release);
        true
    }

    /// Reads up to `out.len()` samples into `out`; returns how many. Reader only.
    pub(crate) fn pop(&self, out: &mut [f32]) -> usize {
        self.pop_with(out.len(), |i, s| out[i] = s)
    }

    /// Hands up to `n` samples to `f` with their index; returns how many. Reader only.
    pub(crate) fn pop_with(&self, n: usize, mut f: impl FnMut(usize, f32)) -> usize {
        let read = self.read.load(Relaxed);
        let n = n.min((self.write.load(Acquire) - read) as usize);
        for i in 0..n {
            f(i, f32::from_bits(self.data[(read as usize + i) % N].load(Relaxed)));
        }
        self.read.store(read + n as u64, Release);
        n
    }

    /// Frames the writer dropped because the reader fell behind.
    pub(crate) fn dropped_frames(&self) -> u64 {
        self.dropped.load(Relaxed)
    }
}

impl SharedMeters {
    /// Adds a strip's levels read from pf-audio (which starts its peaks over on each read).
    pub(crate) fn put_strip(&self, strip: usize, level: Level) {
        if let Some([peak, rms, input]) = self.strips.get(strip) {
            // a non-negative float's bits order like the float, so fetch_max keeps the highest
            peak.fetch_max(level.peak.to_bits(), Relaxed);
            rms.store(level.rms.to_bits(), Relaxed);
            input.fetch_max(level.input_peak.to_bits(), Relaxed);
        }
    }

    pub(crate) fn put_buses(&self, call: f32, monitor: f32) {
        self.call_peak.fetch_max(call.to_bits(), Relaxed);
        self.monitor_peak.fetch_max(monitor.to_bits(), Relaxed);
    }

    /// A strip's levels; reading starts its peaks over.
    pub(crate) fn strip(&self, strip: usize) -> Option<Level> {
        let [peak, rms, input] = self.strips.get(strip)?;
        Some(Level {
            peak: f32::from_bits(peak.swap(0, Relaxed)),
            rms: f32::from_bits(rms.load(Relaxed)),
            input_peak: f32::from_bits(input.swap(0, Relaxed)),
        })
    }

    pub(crate) fn call_peak(&self) -> f32 {
        f32::from_bits(self.call_peak.swap(0, Relaxed))
    }

    pub(crate) fn monitor_peak(&self) -> f32 {
        f32::from_bits(self.monitor_peak.swap(0, Relaxed))
    }
}

#[cfg(test)]
mod tests {
    use super::{RING, Ring, tag, untag};

    fn ring() -> Box<Ring> {
        Box::new(Ring {
            write: 0.into(),
            read: 0.into(),
            dropped: 0.into(),
            data: std::array::from_fn(|_| 0.into()),
        })
    }

    #[test]
    fn a_ring_wraps_in_order_and_refuses_what_doesnt_fit() {
        let r = ring();
        let mut out = vec![0.0; RING];
        for round in 0..3 {
            let block: Vec<f32> = (0..RING - 6).map(|i| (round * RING + i) as f32).collect();
            assert!(r.push(&block));
            assert!(!r.push(&[1.0; 8]), "only 6 samples free");
            assert_eq!(r.dropped_frames(), 4 * (round as u64 + 1));
            assert_eq!(r.available(), RING - 6);
            assert_eq!(r.pop(&mut out), RING - 6);
            assert_eq!(&out[..RING - 6], &block[..]);
        }
        assert_eq!(r.pop(&mut out), 0);
    }

    #[test]
    fn a_crash_marker_names_its_slot() {
        assert_eq!(untag(0), None);
        assert_eq!(untag(tag(0, 0)), Some((0, 0)));
        assert_eq!(untag(tag(15, 14)), Some((15, 14)));
    }
}
