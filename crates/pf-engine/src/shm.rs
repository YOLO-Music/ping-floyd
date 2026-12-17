//! What the app and the engine share in memory: the audio rings, the meters, the crash marker and the
//! heartbeats. Only atomics, so both processes read and write it without `unsafe`; `os` maps it.
//!
//! Each side treats what the other wrote as untrusted: a buggy plug-in in the engine can scribble here. Every
//! position is saturated to the ring and wraps instead of overflowing, so garbage gives garbage audio, never a
//! panic or an out-of-range size.

use std::sync::atomic::{
    AtomicU32, AtomicU64,
    Ordering::{Acquire, Relaxed, Release},
};

use pf_audio::{Level, MAX_STRIPS};

/// Samples (interleaved stereo) each ring holds: 170 ms at 48 kHz, a power of two.
pub(crate) const RING: usize = 1 << 14;
/// Layout version and size, so an engine from another build refuses the mapping instead of misreading it.
pub(crate) const MAGIC: u32 = 0x7066_0003 ^ (size_of::<Shared>() as u32);

/// The shared block. All-zero is its valid empty state (a fresh mapping is zeroed).
#[repr(C)]
pub(crate) struct Shared {
    pub(crate) magic: AtomicU32,
    /// The plug-in instance whose insert the audio thread is in (its id in `last-plugins.json`), else 0.
    pub(crate) running: AtomicU32,
    /// The plug-in instance the engine's main thread is loading, else 0.
    pub(crate) loading: AtomicU32,
    /// Non-zero while the main thread does something slow on purpose: opening or closing a device, listing
    /// devices. The watchdog waits longer then.
    pub(crate) slow: AtomicU32,
    /// The main thread's heartbeat: bumped every tick and from its timer inside modal loops.
    pub(crate) beat: AtomicU64,
    /// Device callbacks run: the audio thread's heartbeat.
    pub(crate) blocks: AtomicU64,
    /// Engine → app: the call bus (the voice track).
    pub(crate) call: Ring,
    /// Engine → app: the instrument track (every Low latency strip).
    pub(crate) instrument: Ring,
    /// App → engine: friends' received audio, played on the monitor pair.
    pub(crate) friends: Ring,
    pub(crate) meters: SharedMeters,
}

/// A single-producer, single-consumer ring of `f32` samples. Positions only grow (wrapping); the writer owns
/// `write`, the reader `read`. Samples go in as bits through relaxed atomics, published by the release store of
/// `write`.
#[repr(C)]
pub(crate) struct Ring {
    write: AtomicU64,
    read: AtomicU64,
    /// Frames dropped because the ring was full.
    dropped: AtomicU64,
    data: [AtomicU32; RING],
}

/// pf-audio's meters, copied across ~200 times a second. Peaks are kept until the app reads them.
#[repr(C)]
pub(crate) struct SharedMeters {
    strips: [[AtomicU32; 3]; MAX_STRIPS],
    call_peak: AtomicU32,
    monitor_peak: AtomicU32,
    /// Protect's largest gain reduction, as a positive dB figure (bits order like the float).
    protect_reduction: AtomicU32,
}

/// `write - read`, whatever either holds: at most [`RING`].
fn used(write: u64, read: u64) -> usize {
    write.wrapping_sub(read).min(RING as u64) as usize
}

fn at(position: u64, i: usize) -> usize {
    (position.wrapping_add(i as u64) % RING as u64) as usize
}

impl Ring {
    /// Samples waiting to be read: never more than the ring holds.
    pub(crate) fn available(&self) -> usize {
        used(self.write.load(Acquire), self.read.load(Acquire))
    }

    /// Writes all of `samples`, or nothing when they don't fit (counted as dropped frames). Writer only.
    pub(crate) fn push(&self, samples: &[f32]) -> bool {
        self.push_parts([samples, &[]])
    }

    /// Writes both parts one after the other (an `rtrb` chunk's two halves), all or nothing. Writer only.
    pub(crate) fn push_parts(&self, parts: [&[f32]; 2]) -> bool {
        let len = parts[0].len() + parts[1].len();
        let write = self.write.load(Relaxed);
        if RING - used(write, self.read.load(Acquire)) < len {
            self.dropped.fetch_add(len as u64 / 2, Relaxed);
            return false;
        }
        for (i, s) in parts.iter().copied().flatten().enumerate() {
            self.data[at(write, i)].store(s.to_bits(), Relaxed);
        }
        self.write.store(write.wrapping_add(len as u64), Release);
        true
    }

    /// Reads up to `out.len()` samples into `out`; returns how many. Reader only.
    pub(crate) fn pop(&self, out: &mut [f32]) -> usize {
        self.pop_with(out.len(), |i, s| out[i] = s)
    }

    /// Hands up to `n` samples to `f` with their index; returns how many. Reader only.
    pub(crate) fn pop_with(&self, n: usize, mut f: impl FnMut(usize, f32)) -> usize {
        let read = self.read.load(Relaxed);
        let n = n.min(used(self.write.load(Acquire), read));
        for i in 0..n {
            f(i, f32::from_bits(self.data[at(read, i)].load(Relaxed)));
        }
        self.read.store(read.wrapping_add(n as u64), Release);
        n
    }

    /// Drops the oldest samples past `keep` (a whole number of frames). Reader only.
    pub(crate) fn skip_to(&self, keep: usize) {
        let read = self.read.load(Relaxed);
        let extra = used(self.write.load(Acquire), read).saturating_sub(keep) & !1;
        if extra > 0 {
            self.read.store(read.wrapping_add(extra as u64), Release);
        }
    }

    /// A new writer starts empty: what a dead engine left (or scribbled) is dropped.
    pub(crate) fn reset_writer(&self) {
        self.write.store(self.read.load(Acquire), Release);
    }

    /// A new reader starts empty: a backlog queued while no engine ran isn't played late.
    pub(crate) fn reset_reader(&self) {
        self.read.store(self.write.load(Acquire), Release);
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

    /// Protect's gain reduction (dB, ≤ 0), the most since the last call.
    pub(crate) fn put_protect(&self, reduction_db: f32) {
        self.protect_reduction
            .fetch_max((-reduction_db).max(0.0).to_bits(), Relaxed);
    }

    /// Protect's largest gain reduction since the last read, dB (≤ 0); reading starts it over.
    pub(crate) fn protect_reduction_db(&self) -> f32 {
        -f32::from_bits(self.protect_reduction.swap(0, Relaxed))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering::Relaxed;

    use super::{RING, Ring};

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
    fn positions_wrap_past_u64_max_in_order() {
        let r = ring();
        r.write.store(u64::MAX - 3, Relaxed);
        r.read.store(u64::MAX - 3, Relaxed);
        let block: Vec<f32> = (0..10).map(|i| i as f32).collect();
        assert!(r.push(&block));
        assert_eq!(r.available(), 10);
        let mut out = [0.0; 10];
        assert_eq!(r.pop(&mut out), 10);
        assert_eq!(out.to_vec(), block);
    }

    #[test]
    fn a_garbage_read_index_from_the_engine_doesnt_panic_the_apps_writer() {
        let r = ring();
        r.write.store(10, Relaxed);
        r.read.store(1_000, Relaxed); // read past write: only a scribble does that
        assert!(!r.push(&[0.5; 4]), "taken as full");
        assert_eq!(r.available(), RING);
    }

    #[test]
    fn a_garbage_write_index_from_the_engine_stays_bounded() {
        let r = ring();
        r.write.store(u64::MAX, Relaxed);
        assert_eq!(r.available(), RING);
        let mut out = vec![0.0; 2 * RING];
        assert_eq!(r.pop(&mut out), RING);
    }

    #[test]
    fn a_backlog_is_skipped_down_to_whole_frames_and_a_new_side_starts_empty() {
        let r = ring();
        assert!(r.push(&[0.0; 1_001 * 2]));
        r.skip_to(101);
        assert_eq!(r.available(), 102, "rounded to a whole frame");
        r.reset_reader();
        assert_eq!(r.available(), 0);
        r.write.store(u64::MAX, Relaxed);
        r.reset_writer();
        assert_eq!(r.available(), 0);
        assert!(r.push(&[1.0; 2]));
    }
}
