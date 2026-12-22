//! What the app and the engine share in memory: the audio rings (the two tracks to friends, what was played, each
//! friend's received track), the meters, the crash marker and the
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

/// Samples (interleaved stereo) the engine's own rings hold: 170 ms at 48 kHz, a power of two.
pub(crate) const RING: usize = 1 << 14;
/// Samples a friend's ring holds: 340 ms, at least pf-rtc's `RING` (twice its stall limit).
pub const FRIEND_RING: usize = 1 << 15;
/// Received tracks the engine plays at once: 8 friends, each a voice and an instrument.
pub const FRIENDS: usize = 16;
/// Sounds the app plays at once on the monitor pair (cues, riffs, the soundboard, file audio: `voices`).
pub const VOICES: usize = 8;
/// A friend's ring starts playing once it holds this many frames, and waits for it again after running dry, as
/// pf-rtc's `Incoming::read` does (its `TARGET`; pf-desktop checks they match).
pub const PRIME_FRAMES: usize = 720;
/// Past this many frames a friend's ring holds a stall's backlog: the engine skips back to [`PRIME_FRAMES`] at once
/// (pf-rtc's `STALL`, checked the same way).
pub const STALL_FRAMES: usize = 4_800;
/// Layout version and size, so an engine from another build refuses the mapping instead of misreading it.
pub(crate) const MAGIC: u32 = 0x7066_0005 ^ (size_of::<Shared>() as u32);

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
    /// Engine → app: what the output pair played but our own monitor (friends, cues, the jam song), voice mode's echo
    /// reference.
    pub(crate) played: Ring,
    /// App → engine: each received track, played on the monitor pair at its own gain.
    pub(crate) friends: [Friend; FRIENDS],
    /// App → engine: the sounds it plays, mixed beside friends.
    pub(crate) voices: [Voice; VOICES],
    pub(crate) meters: SharedMeters,
    /// Engine → app: the jam song's playhead after the last block, in samples at 48 kHz.
    pub(crate) jam_pos: AtomicU64,
    /// Engine → app: 1 while the jam song plays.
    pub(crate) jam_playing: AtomicU32,
    /// Engine → app: whether a device runs ([`DEVICE_CLOSED`], [`DEVICE_OPENING`], [`DEVICE_RUNNING`]). The client sets it
    /// for each engine it starts, so a dead one's never stays.
    pub(crate) device: AtomicU32,
    /// Engine → app: the backing track's playhead (samples at 48 kHz), its length once loaded, 1 while it plays,
    /// its status (`backing::NONE`, `LOADING`, `READY`, `FAILED`) and its peak since the app last took it (f32 bits).
    pub(crate) backing_pos: AtomicU64,
    pub(crate) backing_len: AtomicU64,
    pub(crate) backing_playing: AtomicU32,
    pub(crate) backing_status: AtomicU32,
    pub(crate) backing_peak: AtomicU32,
}

/// One received track's slot: its ring, the gain the app sets (f32 bits: 0, silence, until it does), and its
/// peak before that gain for the speaking ring (kept until the app reads it).
#[repr(C)]
pub(crate) struct Friend {
    pub(crate) ring: Ring<FRIEND_RING>,
    pub(crate) gain: AtomicU32,
    pub(crate) peak: AtomicU32,
}

/// One sound's slot (`voices`): its samples (interleaved stereo) and what the app tells the callback.
#[repr(C)]
pub(crate) struct Voice {
    pub(crate) ring: Ring<FRIEND_RING>,
    /// App → engine: a play number shifted left 2, or'd with [`OFF`], [`PLAY`] or [`PAUSE`]. Each Off gets a new number.
    pub(crate) cmd: AtomicU32,
    /// Engine → app: the last Off the callback carried out (its ring emptied), so the app can use the slot again.
    pub(crate) took: AtomicU32,
}

/// A voice's [`Voice::cmd`] modes. Off empties its ring once; Pause holds it, silent.
pub(crate) const OFF: u32 = 0;
pub(crate) const PLAY: u32 = 1;
pub(crate) const PAUSE: u32 = 2;

/// [`Shared::device`]: none; one asked for and not running yet; one runs with the strips and the jam on it.
pub(crate) const DEVICE_CLOSED: u32 = 0;
pub(crate) const DEVICE_OPENING: u32 = 1;
pub(crate) const DEVICE_RUNNING: u32 = 2;

/// A single-producer, single-consumer ring of `f32` samples. Positions only grow (wrapping); the writer owns
/// `write`, the reader `read`. Samples go in as bits through relaxed atomics, published by the release store of
/// `write`.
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
    strips: [[AtomicU32; 4]; MAX_STRIPS],
    /// The same peak and input peak for the jam Console's meters: their own, as `call_view`, so the Console and the
    /// mixer don't take each other's peaks.
    jam_strips: [[AtomicU32; 2]; MAX_STRIPS],
    call_peak: AtomicU32,
    /// The same peak for the mixer's master meter: its own, because reading starts a peak over and the speaking
    /// rings (`call_peak`) would otherwise take what the meter should show, and the other way round.
    call_view: AtomicU32,
    monitor_peak: AtomicU32,
    /// The jam song's peak after its own level (`Request::SongOut`), its click and the backing track left out.
    song_peak: AtomicU32,
    /// Protect's largest gain reduction, as a positive dB figure (bits order like the float).
    protect_reduction: AtomicU32,
    /// The device stream's dropouts since it opened (the engine writes it; the mixer's warning reads it).
    dropouts: AtomicU64,
}

impl<const N: usize> Ring<N> {
    /// `write - read`, whatever either holds: at most `N`.
    fn used(write: u64, read: u64) -> usize {
        write.wrapping_sub(read).min(N as u64) as usize
    }

    fn at(position: u64, i: usize) -> usize {
        (position.wrapping_add(i as u64) % N as u64) as usize
    }

    /// Samples waiting to be read: never more than the ring holds.
    pub(crate) fn available(&self) -> usize {
        Self::used(self.write.load(Acquire), self.read.load(Acquire))
    }

    /// Writes all of `samples`, or nothing when they don't fit (counted as dropped frames). Writer only.
    pub(crate) fn push(&self, samples: &[f32]) -> bool {
        self.push_parts([samples, &[]])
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
        if N - Self::used(write, self.read.load(Acquire)) < n {
            self.dropped.fetch_add(n as u64 / 2, Relaxed);
            return false;
        }
        for i in 0..n {
            self.data[Self::at(write, i)].store(f(i).to_bits(), Relaxed);
        }
        self.write.store(write.wrapping_add(n as u64), Release);
        true
    }

    /// Reads up to `out.len()` samples into `out`; returns how many. Reader only.
    pub(crate) fn pop(&self, out: &mut [f32]) -> usize {
        self.pop_with(out.len(), |i, s| out[i] = s)
    }

    /// Hands up to `n` samples to `f` with their index; returns how many. Reader only.
    pub(crate) fn pop_with(&self, n: usize, mut f: impl FnMut(usize, f32)) -> usize {
        let read = self.read.load(Relaxed);
        let n = n.min(Self::used(self.write.load(Acquire), read));
        for i in 0..n {
            f(i, f32::from_bits(self.data[Self::at(read, i)].load(Relaxed)));
        }
        self.read.store(read.wrapping_add(n as u64), Release);
        n
    }

    /// Drops the oldest samples past `keep` (a whole number of frames). Reader only.
    pub(crate) fn skip_to(&self, keep: usize) {
        let read = self.read.load(Relaxed);
        let extra = Self::used(self.write.load(Acquire), read).saturating_sub(keep) & !1;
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

impl Shared {
    /// Ends `mark` ([`Self::loading`] or [`Self::slow`]). It beats first: the last beat is as old as the work was
    /// long, and the watchdog, seeing no mark, would take a long one for a hang (#1396).
    pub(crate) fn unmark(&self, mark: &AtomicU32) {
        self.beat.fetch_add(1, Relaxed);
        mark.store(0, Release);
    }
}

impl SharedMeters {
    /// Adds a strip's levels read from pf-audio (which starts its peaks over on each read).
    pub(crate) fn put_strip(&self, strip: usize, level: Level) {
        if let Some([peak, rms, input, auto]) = self.strips.get(strip) {
            // a non-negative float's bits order like the float, so fetch_max keeps the highest
            peak.fetch_max(level.peak.to_bits(), Relaxed);
            rms.store(level.rms.to_bits(), Relaxed);
            input.fetch_max(level.input_peak.to_bits(), Relaxed);
            auto.store(level.auto_db.to_bits(), Relaxed);
        }
        if let Some([peak, input]) = self.jam_strips.get(strip) {
            peak.fetch_max(level.peak.to_bits(), Relaxed);
            input.fetch_max(level.input_peak.to_bits(), Relaxed);
        }
    }

    pub(crate) fn put_buses(&self, call: f32, monitor: f32) {
        self.call_peak.fetch_max(call.to_bits(), Relaxed);
        self.call_view.fetch_max(call.to_bits(), Relaxed);
        self.monitor_peak.fetch_max(monitor.to_bits(), Relaxed);
    }

    /// A strip's RMS, leaving its peaks to the meters.
    pub(crate) fn strip_rms(&self, strip: usize) -> Option<f32> {
        Some(f32::from_bits(self.strips.get(strip)?[1].load(Relaxed)))
    }

    /// A strip's levels for the mixer; reading starts its peaks over.
    pub(crate) fn strip(&self, strip: usize) -> Option<Level> {
        let [peak, _, input, _] = self.strips.get(strip)?;
        self.level(strip, peak, input)
    }

    /// [`Self::strip`] for the jam Console, from its own peaks.
    pub(crate) fn jam_strip(&self, strip: usize) -> Option<Level> {
        let [peak, input] = self.jam_strips.get(strip)?;
        self.level(strip, peak, input)
    }

    fn level(&self, strip: usize, peak: &AtomicU32, input: &AtomicU32) -> Option<Level> {
        let [_, rms, _, auto] = self.strips.get(strip)?;
        Some(Level {
            peak: f32::from_bits(peak.swap(0, Relaxed)),
            rms: f32::from_bits(rms.load(Relaxed)),
            input_peak: f32::from_bits(input.swap(0, Relaxed)),
            auto_db: f32::from_bits(auto.load(Relaxed)),
        })
    }

    pub(crate) fn call_view(&self) -> f32 {
        f32::from_bits(self.call_view.swap(0, Relaxed))
    }

    pub(crate) fn call_peak(&self) -> f32 {
        f32::from_bits(self.call_peak.swap(0, Relaxed))
    }

    pub(crate) fn monitor_peak(&self) -> f32 {
        f32::from_bits(self.monitor_peak.swap(0, Relaxed))
    }

    pub(crate) fn put_song(&self, peak: f32) {
        self.song_peak.fetch_max(peak.to_bits(), Relaxed);
    }

    pub(crate) fn song_peak(&self) -> f32 {
        f32::from_bits(self.song_peak.swap(0, Relaxed))
    }

    /// Protect's gain reduction (dB, ≤ 0), the most since the last call.
    pub(crate) fn put_protect(&self, reduction_db: f32) {
        self.protect_reduction
            .fetch_max((-reduction_db).max(0.0).to_bits(), Relaxed);
    }

    pub(crate) fn put_dropouts(&self, n: u64) {
        self.dropouts.store(n, Relaxed);
    }

    pub(crate) fn dropouts(&self) -> u64 {
        self.dropouts.load(Relaxed)
    }

    /// Protect's largest gain reduction since the last read, dB (≤ 0); reading starts it over.
    pub(crate) fn protect_reduction_db(&self) -> f32 {
        -f32::from_bits(self.protect_reduction.swap(0, Relaxed))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering::Relaxed;

    use super::{RING, Ring, SharedMeters};

    fn ring() -> Box<Ring> {
        Box::new(Ring {
            write: 0.into(),
            read: 0.into(),
            dropped: 0.into(),
            data: std::array::from_fn(|_| 0.into()),
        })
    }

    fn meters() -> SharedMeters {
        SharedMeters {
            strips: std::array::from_fn(|_| std::array::from_fn(|_| 0.into())),
            jam_strips: std::array::from_fn(|_| std::array::from_fn(|_| 0.into())),
            call_peak: 0.into(),
            call_view: 0.into(),
            monitor_peak: 0.into(),
            song_peak: 0.into(),
            protect_reduction: 0.into(),
            dropouts: 0.into(),
        }
    }

    #[test]
    fn a_strip_peak_is_read_by_the_mixer_and_the_jam_console_each_on_its_own() {
        let m = meters();
        let level = pf_audio::Level {
            peak: 0.5,
            rms: 0.2,
            input_peak: 0.4,
            auto_db: 0.0,
        };
        m.put_strip(1, level);
        assert_eq!(m.strip(1), Some(level), "the mixer reads it");
        assert_eq!(m.jam_strip(1), Some(level), "and the Console still has it");
        let (a, b) = (m.strip(1).unwrap(), m.jam_strip(1).unwrap());
        assert!(
            a.peak == 0.0 && a.input_peak == 0.0 && b.peak == 0.0 && b.input_peak == 0.0,
            "each read starts its own over"
        );
        assert!((b.rms - 0.2).abs() < f32::EPSILON, "the RMS is shared, never taken");
    }

    #[test]
    fn the_call_peak_is_read_by_the_rings_and_the_meter_each_on_its_own() {
        let m = meters();
        m.put_buses(0.5, 0.0);
        assert!((m.call_peak() - 0.5).abs() < f32::EPSILON, "the speaking rings read it");
        assert!((m.call_view() - 0.5).abs() < f32::EPSILON, "and the meter still has it");
        assert!(
            m.call_view() == 0.0 && m.call_peak() == 0.0,
            "each read starts its own over"
        );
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
