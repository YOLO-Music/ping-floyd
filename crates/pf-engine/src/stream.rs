//! Streamed playback (#1078): a long file is decoded ahead on a reader thread into two windows the audio callback
//! reads with no lock, allocation or I/O. The main window follows the frames the callback last read; the cue window
//! holds where a jump lands (a cycle's start, a seek), so a wrap plays on without a gap. A short file is held whole.
//!
//! The windows are single-writer (the reader thread) and single-reader (the callback). Each slot is an atomic, so a
//! read racing a write is never undefined, only stale: the callback checks after copying that the frames it took
//! were still the window's (`from` and the reposition count `seq`, seqlock-style) and treats any that weren't as
//! missing. A missing frame is silence, and the stream fades back in once frames arrive.

use std::path::Path;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Acquire, Ordering::Relaxed, Ordering::Release, fence};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

/// A file held whole: planar at 48 kHz, 1 or 2 channels.
pub(crate) type Audio = Arc<Vec<Vec<f32>>>;

/// Files this long or shorter (cues, riffs) are held whole: two windows cost about as much.
pub(crate) const SHORT: u64 = 10 * 48_000;
/// The frames the callback reads at once, onto the stack.
pub(crate) const CHUNK: usize = 64;
const _: () = assert!(CHUNK <= 64, "the callback's frame masks are a u64");
/// No frame.
pub(crate) const NONE: u64 = u64::MAX;
/// The main window: 1 s ahead of the callback.
const MAIN: u64 = 48_000;
/// The cue window: 0.5 s, far more than the reader takes to refill the main one after a jump.
const CUE: u64 = 24_000;
/// The fade back in after an underrun: 10 ms.
const FADE: f32 = 1.0 / 480.0;
/// The reader's nap when every window is full.
const NAP: Duration = Duration::from_millis(5);

/// A file to play.
#[derive(Clone)]
pub(crate) enum Source {
    Whole(Audio),
    Stream(Arc<Stream>),
}

impl Source {
    /// Its length in frames at 48 kHz.
    pub(crate) fn frames(&self) -> u64 {
        match self {
            Self::Whole(a) => a.iter().map(Vec::len).min().unwrap_or(0) as u64,
            Self::Stream(s) => s.frames,
        }
    }

    /// Frames `[at, at + n)` (`n` ≤ [`CHUNK`]) into `out`; its channels (1: only `out[0]` is written). On the audio
    /// thread: no lock, allocation or I/O. Past the end is silence.
    pub(crate) fn read(&self, at: u64, n: usize, out: &mut [[f32; CHUNK]; 2]) -> usize {
        match self {
            Self::Whole(a) => {
                for (ch, o) in a.iter().zip(out.iter_mut()) {
                    for (k, x) in o[..n].iter_mut().enumerate() {
                        *x = usize::try_from(at + k as u64)
                            .ok()
                            .and_then(|i| ch.get(i))
                            .copied()
                            .unwrap_or(0.0);
                    }
                }
                a.len().min(2)
            }
            Self::Stream(s) => s.read(at, n, out),
        }
    }
}

/// A window of frames `[from, to)`, interleaved in a ring of `cap` frames.
struct Window {
    slots: Box<[AtomicU32]>,
    cap: u64,
    /// Bumped to odd before the window moves elsewhere and to even after.
    seq: AtomicU64,
    from: AtomicU64,
    to: AtomicU64,
}

impl Window {
    fn new(cap: u64, channels: usize) -> Self {
        Self {
            slots: (0..cap as usize * channels).map(|_| AtomicU32::new(0)).collect(),
            cap,
            seq: AtomicU64::new(0),
            from: AtomicU64::new(0),
            to: AtomicU64::new(0),
        }
    }

    fn slot(&self, frame: u64, channels: usize, c: usize) -> &AtomicU32 {
        &self.slots[(frame % self.cap) as usize * channels + c]
    }
}

/// A long file, streamed.
pub(crate) struct Stream {
    channels: usize,
    frames: u64,
    main: Window,
    cue: Window,
    /// The frame the callback last read ([`NONE`]: none yet, so `home`): the main window starts there.
    pub(crate) need: AtomicU64,
    home: u64,
    /// Where a jump lands, held in the cue window ([`NONE`]: nowhere).
    pub(crate) cue_at: AtomicU64,
    /// The callback's fade back in (f32 bits); only the callback writes it.
    gain: AtomicU32,
    /// The reader thread's.
    fill: Mutex<Fill>,
}

struct Fill {
    reader: pf_files::Reader,
    /// Decoded frames from `buf_at` not yet in a window: the reader's position is past them.
    buf: Vec<Vec<f32>>,
    buf_at: u64,
    /// The reader isn't where `buf` ends (it ran out early): the next stretch seeks.
    stale: bool,
    failed: bool,
}

impl Stream {
    fn new(reader: pf_files::Reader, frames: u64, home: u64) -> Self {
        let channels = reader.channels();
        Self {
            channels,
            frames,
            main: Window::new(MAIN, channels),
            cue: Window::new(CUE, channels),
            need: AtomicU64::new(NONE),
            home,
            cue_at: AtomicU64::new(NONE),
            gain: AtomicU32::new(0f32.to_bits()),
            fill: Mutex::new(Fill {
                buf: vec![Vec::new(); channels],
                reader,
                buf_at: 0,
                stale: false,
                failed: false,
            }),
        }
    }

    /// The callback's read: see [`Source::read`].
    fn read(&self, at: u64, n: usize, out: &mut [[f32; CHUNK]; 2]) -> usize {
        let ch = self.channels;
        self.need.store(at, Relaxed);
        let (ms, cs) = (self.main.seq.load(Acquire), self.cue.seq.load(Acquire));
        let (mf, mt) = (self.main.from.load(Acquire), self.main.to.load(Acquire));
        let (cf, ct) = (self.cue.from.load(Acquire), self.cue.to.load(Acquire));
        // bit k: frame k came from the main window / the cue window / is missing
        let (mut from_main, mut from_cue, mut missing) = (0u64, 0u64, 0u64);
        for k in 0..n {
            let f = at + k as u64;
            let w = if f >= self.frames {
                for o in out.iter_mut().take(ch) {
                    o[k] = 0.0;
                }
                continue;
            } else if (mf..mt).contains(&f) {
                from_main |= 1 << k;
                &self.main
            } else if (cf..ct).contains(&f) {
                from_cue |= 1 << k;
                &self.cue
            } else {
                missing |= 1 << k;
                continue;
            };
            for (c, o) in out.iter_mut().take(ch).enumerate() {
                o[k] = f32::from_bits(w.slot(f, ch, c).load(Relaxed));
            }
        }
        // a slot read after the reader moved past it shows here: it moved `from` (or `seq`) before writing it
        fence(Acquire);
        if self.cue.seq.load(Relaxed) != cs || cs & 1 == 1 {
            missing |= from_cue;
        }
        if self.main.seq.load(Relaxed) != ms || ms & 1 == 1 {
            missing |= from_main;
        } else {
            let now = self.main.from.load(Relaxed);
            for k in 0..n {
                if from_main & (1 << k) != 0 && at + (k as u64) < now {
                    missing |= 1 << k;
                }
            }
        }
        let mut g = f32::from_bits(self.gain.load(Relaxed));
        for k in 0..n {
            if missing & (1 << k) != 0 {
                g = 0.0;
            } else if g < 1.0 {
                g = (g + FADE).min(1.0);
            } else {
                continue;
            }
            for o in out.iter_mut().take(ch) {
                o[k] *= g;
            }
        }
        self.gain.store(g.to_bits(), Relaxed);
        ch.min(2)
    }

    /// The reader thread's round for this stream: one stretch decoded into whichever window needs it most; false
    /// when both are full.
    fn fill(&self) -> bool {
        let Ok(mut f) = self.fill.try_lock() else {
            return false;
        };
        if f.failed {
            return false;
        }
        let cue = self.cue_at.load(Relaxed);
        if cue < self.frames {
            if self.cue.from.load(Relaxed) != cue {
                Self::reposition(&self.cue, cue);
            }
            if self.cue.to.load(Relaxed) < (cue + CUE).min(self.frames) {
                return self.decode(&mut f, &self.cue);
            }
        }
        let need = self.need.load(Relaxed);
        let target = if need == NONE { self.home } else { need }.min(self.frames);
        let (from, to) = (self.main.from.load(Relaxed), self.main.to.load(Relaxed));
        if target < from || target > to {
            Self::reposition(&self.main, target);
        } else if target - from > MAIN / 4 {
            // slide on: frames before `target` give their slots up before any is written again
            self.main.from.store(target, Relaxed);
            fence(Release);
        }
        let end = (self.main.from.load(Relaxed) + MAIN).min(self.frames);
        self.main.to.load(Relaxed) < end && self.decode(&mut f, &self.main)
    }

    /// Moves `w` to start empty at `at`.
    fn reposition(w: &Window, at: u64) {
        w.seq.fetch_add(1, Relaxed);
        fence(Release);
        w.from.store(at, Relaxed);
        w.to.store(at, Relaxed);
        w.seq.fetch_add(1, Release);
    }

    /// The next stretch of `w` decoded and published.
    fn decode(&self, f: &mut Fill, w: &Window) -> bool {
        let (from, to) = (w.from.load(Relaxed), w.to.load(Relaxed));
        let end = (from + w.cap).min(self.frames);
        let held = f.buf[0].len() as u64;
        if !(f.buf_at..f.buf_at + held).contains(&to) {
            if to != f.buf_at + held || f.stale {
                if let Err(e) = f.reader.seek(to) {
                    return failed(f, &e.to_string());
                }
                f.stale = false;
            }
            for b in &mut f.buf {
                b.clear();
            }
            f.buf_at = to;
            match f.reader.read(&mut f.buf) {
                Ok(0) => {
                    // the file is shorter than it said: the rest is silence
                    for b in &mut f.buf {
                        b.resize((end - to) as usize, 0.0);
                    }
                    f.stale = true;
                }
                Ok(_) => {}
                Err(e) => return failed(f, &e.to_string()),
            }
        }
        let held = f.buf_at + f.buf[0].len() as u64;
        let upto = held.min(end);
        for frame in to..upto {
            let i = (frame - f.buf_at) as usize;
            for (c, b) in f.buf.iter().enumerate() {
                w.slot(frame, self.channels, c).store(b[i].to_bits(), Relaxed);
            }
        }
        w.to.store(upto, Release);
        true
    }
}

fn failed(f: &mut Fill, e: &str) -> bool {
    eprintln!("a streamed file plays silence: {e}"); // stderr is engine.log
    f.failed = true;
    false
}

/// The reader thread and its streams; the thread ends with the last clone.
#[derive(Clone)]
pub(crate) struct Pool {
    streams: Arc<Mutex<Vec<Weak<Stream>>>>,
}

impl Pool {
    pub(crate) fn start() -> std::io::Result<Self> {
        let streams = Arc::new(Mutex::new(Vec::<Weak<Stream>>::new()));
        let weak = Arc::downgrade(&streams);
        std::thread::Builder::new()
            .name("pf-engine-stream".into())
            .spawn(move || {
                while let Some(list) = weak.upgrade() {
                    let live: Vec<Arc<Stream>> = {
                        let mut l = list.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                        l.retain(|s| s.strong_count() > 0);
                        l.iter().filter_map(Weak::upgrade).collect()
                    };
                    drop(list);
                    let mut busy = false;
                    for s in &live {
                        // a decoder panic on a bad file silences that stream (its lock poisoned), not all
                        busy |= std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| s.fill())).unwrap_or(false);
                    }
                    drop(live); // a stream no song holds any more goes here, never on the audio thread
                    if !busy {
                        std::thread::sleep(NAP);
                    }
                }
            })?;
        Ok(Self { streams })
    }

    /// `path` to play: streamed from `home` on when long, else decoded whole (at most `max` frames).
    pub(crate) fn open(&self, path: &Path, home: u64, max: u64) -> Result<Source, String> {
        let mut r = pf_files::Reader::open(path).map_err(|e| e.to_string())?;
        if let Some(n) = r.frames().filter(|&n| n > SHORT) {
            let s = Arc::new(Stream::new(r, n, home));
            self.streams
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(Arc::downgrade(&s));
            return Ok(Source::Stream(s));
        }
        whole(&mut r, max)
    }
}

/// All of `r`, at most `max` frames.
pub(crate) fn whole(r: &mut pf_files::Reader, max: u64) -> Result<Source, String> {
    let mut ch = vec![Vec::new(); r.channels()];
    while r.read(&mut ch).map_err(|e| e.to_string())? > 0 {
        if ch[0].len() as u64 > max {
            return Err("too long to play here".into());
        }
    }
    if ch[0].is_empty() {
        return Err("no audio in it".into());
    }
    Ok(Source::Whole(Arc::new(ch)))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::sync::atomic::Ordering::Relaxed;
    use std::time::{Duration, Instant};

    use assert_no_alloc::assert_no_alloc;

    use super::{CHUNK, Pool, Source};

    /// A long stereo 48 kHz WAV whose left side is its frame number / 1e6 and its right the negative.
    fn long_wav(name: &str, frames: usize) -> std::path::PathBuf {
        let l: Vec<f32> = (0..frames).map(|i| i as f32 / 1e6).collect();
        let r = l.iter().map(|x| -x).collect();
        let path = std::env::temp_dir().join(format!("pf-stream-{name}-{}.wav", std::process::id()));
        let bytes = pf_files::wav_bytes(&[l, r], pf_files::Depth::Int24, 48_000, &mut || 0.0).unwrap();
        std::fs::write(&path, bytes).unwrap();
        path
    }

    /// Reads `at` until the stream gives it, faded in: the callback's view over time.
    fn settled(src: &Source, at: u64) -> [[f32; CHUNK]; 2] {
        let start = Instant::now();
        loop {
            let mut out = [[0f32; CHUNK]; 2];
            assert_no_alloc(|| src.read(at, CHUNK, &mut out));
            if out[0][CHUNK - 1] != 0.0 && (out[0][CHUNK - 1] - (at + CHUNK as u64 - 1) as f32 / 1e6).abs() < 3e-7 {
                return out;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "frame {at} never arrived");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn a_long_file_streams_follows_its_reads_and_holds_its_cue() {
        let path = long_wav("long", 12 * 48_000);
        let pool = Pool::start().unwrap();
        let src = pool.open(&path, 1_000, u64::MAX).unwrap();
        let Source::Stream(s) = &src else { panic!("streamed") };
        assert_eq!(src.frames(), 12 * 48_000);
        // from its home on: once there and faded in, each frame is the file's
        settled(&src, 1_000);
        for at in (1_000..40_000).step_by(CHUNK) {
            let mut out = [[0f32; CHUNK]; 2];
            assert_eq!(assert_no_alloc(|| src.read(at, CHUNK, &mut out)), 2);
            for k in 0..CHUNK {
                let want = (at + k as u64) as f32 / 1e6;
                assert!(
                    (out[0][k] - want).abs() < 3e-7 && (out[1][k] + want).abs() < 3e-7,
                    "frame {}",
                    at + k as u64
                );
            }
            std::thread::sleep(Duration::from_micros(200));
        }
        // a cue far off is held, so a jump there plays at once, without a fade
        s.cue_at.store(400_000, Relaxed);
        let start = Instant::now();
        while s.cue.to.load(Relaxed) < 400_000 + super::CUE {
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(2));
        }
        let mut out = [[0f32; CHUNK]; 2];
        assert_no_alloc(|| src.read(400_000, CHUNK, &mut out));
        assert!((out[0][0] - 0.4).abs() < 3e-7, "{}", out[0][0]);
        // a jump nowhere held is silence, then fades in at the right frames
        let mut out = [[1f32; CHUNK]; 2];
        assert_no_alloc(|| src.read(500_000, CHUNK, &mut out));
        assert!(out[0].iter().all(|x| *x == 0.0), "missing frames are silence");
        settled(&src, 500_000);
        // past the end is silence
        let mut out = [[1f32; CHUNK]; 2];
        src.read(12 * 48_000, CHUNK, &mut out);
        assert!(out[0].iter().all(|x| *x == 0.0));
        drop(src);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_short_file_is_held_whole() {
        let path = long_wav("short", 48_000);
        let src = Pool::start().unwrap().open(&path, 0, u64::MAX).unwrap();
        assert!(matches!(src, Source::Whole(_)));
        let mut out = [[0f32; CHUNK]; 2];
        assert_eq!(assert_no_alloc(|| src.read(47_990, CHUNK, &mut out)), 2);
        assert!(
            (out[0][9] - 47_999.0 / 1e6).abs() < 3e-7 && out[0][10] == 0.0,
            "silence past the end"
        );
        assert!(Pool::start().unwrap().open(&path, 0, 100).is_err(), "past the cap");
        std::fs::remove_file(&path).unwrap();
    }
}
