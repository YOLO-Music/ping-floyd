//! The backing track (#1134, today's Song strip, rows 199-201): one audio file, opened off the audio thread
//! (streamed from disk when long, decoded whole when short: [`crate::stream`]) and played on the monitor pair beside
//! the jam song, with play and pause, a seek, a loop and a level. The callback only reads atomics and a [`Source`]
//! handed over through a ring; the one it lets go goes back to the main thread, which drops it.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{self, Receiver, Sender};

use rtrb::{Consumer, Producer, RingBuffer};

use crate::os::Mapping;
use crate::stream::{CHUNK, Pool, Source};

type Audio = Source;

/// No seek asked.
const NO_SEEK: u64 = u64::MAX;
/// The longest backing track held whole (one whose length the file doesn't say): 20 minutes, 460 MB of stereo.
const MAX_FRAMES: u64 = 20 * 60 * 48_000;

/// Its status in shared memory (`backing_status`).
pub(crate) const NONE: u32 = 0;
pub(crate) const LOADING: u32 = 1;
pub(crate) const READY: u32 = 2;
pub(crate) const FAILED: u32 = 3;

/// What the main thread tells the callback through atomics.
pub(crate) struct Ctl {
    playing: AtomicBool,
    looped: AtomicBool,
    /// Linear, f32 bits.
    gain: AtomicU32,
    /// A playhead to jump to, or [`NO_SEEK`].
    seek: AtomicU64,
}

impl Default for Ctl {
    fn default() -> Self {
        Self {
            playing: AtomicBool::new(false),
            looped: AtomicBool::new(false),
            gain: AtomicU32::new(1f32.to_bits()),
            seek: AtomicU64::new(NO_SEEK),
        }
    }
}

/// The callback's end.
pub(crate) struct Player {
    rx: Consumer<Option<Audio>>,
    garbage: Producer<Audio>,
    audio: Option<Audio>,
    ctl: Arc<Ctl>,
    pos: u64,
    /// The gain the last sample played at (0 while paused): a change glides over a block.
    gain: f32,
}

impl Player {
    /// Mixes `n` frames onto the monitor pair (either side may be absent) and says where it is in `shared`.
    pub(crate) fn render(
        &mut self,
        mut left_out: Option<&mut [f32]>,
        mut right_out: Option<&mut [f32]>,
        n: usize,
        shared: &Mapping,
    ) {
        while let Ok(next) = self.rx.pop() {
            if let Some(old) = std::mem::replace(&mut self.audio, next)
                && let Err(rtrb::PushError::Full(old)) = self.garbage.push(old)
            {
                std::mem::forget(old); // never freed here: a leak only if the main thread stopped draining
            }
        }
        let seek = self.ctl.seek.swap(NO_SEEK, Relaxed);
        if seek != NO_SEEK {
            self.pos = seek;
        }
        let Some(audio) = &self.audio else {
            self.publish(shared, false, 0.0);
            return;
        };
        let len = audio.frames();
        let want = self.ctl.playing.load(Relaxed) && len > 0;
        if !want && self.gain == 0.0 {
            self.publish(shared, false, 0.0);
            return;
        }
        if want && self.pos >= len {
            self.pos = 0; // Play at the end starts over, as a player's does
        }
        let looped = self.ctl.looped.load(Relaxed);
        // Play and Pause glide in and out over a block too, so neither clicks
        let target = if want {
            f32::from_bits(self.ctl.gain.load(Relaxed))
        } else {
            0.0
        };
        let mut ended = false;
        let step = (target - self.gain) / n.max(1) as f32;
        let mut peak = 0f32;
        let mut buf = [[0f32; CHUNK]; 2];
        let (mut k, mut have, mut stereo) = (0, 0, false);
        for i in 0..n {
            if self.pos >= len {
                if looped {
                    self.pos = 0;
                    (k, have) = (0, 0);
                } else {
                    self.ctl.playing.store(false, Relaxed);
                    ended = true;
                    break;
                }
            }
            if k == have {
                have = (n - i).min(CHUNK).min((len - self.pos) as usize);
                stereo = audio.read(self.pos, have, &mut buf) == 2;
                k = 0;
            }
            self.gain += step;
            let (sl, sr) = (buf[0][k] * self.gain, buf[usize::from(stereo)][k] * self.gain);
            k += 1;
            peak = peak.max(sl.abs()).max(sr.abs());
            if let Some(x) = left_out.as_deref_mut().and_then(|c| c.get_mut(i)) {
                *x = (*x + sl).clamp(-1.0, 1.0);
            }
            if let Some(x) = right_out.as_deref_mut().and_then(|c| c.get_mut(i)) {
                *x = (*x + sr).clamp(-1.0, 1.0);
            }
            self.pos += 1;
        }
        self.gain = if ended { 0.0 } else { target };
        self.publish(shared, want && !ended, peak);
    }

    fn publish(&self, shared: &Mapping, playing: bool, peak: f32) {
        shared.backing_pos.store(self.pos, Relaxed);
        shared.backing_playing.store(u32::from(playing), Relaxed);
        shared.backing_peak.fetch_max(peak.to_bits(), Relaxed); // positive floats order as their bits
    }
}

/// The main thread's side: the loader thread, the file playing, and the running callback's rings.
pub(crate) struct Control {
    load: Sender<(u64, PathBuf)>,
    loaded: Receiver<(u64, Result<Audio, String>)>,
    /// Loads asked: only the newest one's file is taken.
    asked: u64,
    audio: Option<Audio>,
    ctl: Arc<Ctl>,
    ends: Option<(Producer<Option<Audio>>, Consumer<Audio>)>,
}

impl Control {
    /// Starts the loader thread: the file is decoded there, never on the main thread (the watchdog) or the audio one.
    pub(crate) fn start() -> std::io::Result<Self> {
        let (load, paths) = mpsc::channel::<(u64, PathBuf)>();
        let (done, loaded) = mpsc::channel();
        let pool = Pool::start()?;
        std::thread::Builder::new()
            .name("pf-engine-backing".into())
            .spawn(move || {
                while let Ok((mut n, mut path)) = paths.recv() {
                    while let Ok(newer) = paths.try_recv() {
                        (n, path) = newer; // only the newest is worth decoding
                    }
                    // a decoder panic on a bad file fails that load, not every later one
                    let got = std::panic::catch_unwind(|| decode(&pool, &path))
                        .unwrap_or_else(|_| Err("the decoder failed on it".into()));
                    if done.send((n, got)).is_err() {
                        return;
                    }
                }
            })?;
        Ok(Self {
            load,
            loaded,
            asked: 0,
            audio: None,
            ctl: Arc::default(),
            ends: None,
        })
    }

    /// A player for a new device's callback, at the playhead the last one left.
    pub(crate) fn player(&mut self, shared: &Mapping) -> Player {
        let (mut tx, rx) = RingBuffer::new(4);
        let (garbage, back) = RingBuffer::new(16);
        let _ = tx.push(self.audio.clone()); // an empty new ring
        self.ends = Some((tx, back));
        Player {
            rx,
            garbage,
            audio: None,
            ctl: Arc::clone(&self.ctl),
            pos: shared.backing_pos.load(Relaxed),
            gain: 0.0,
        }
    }

    /// `Request::Backing`: loads `path` (paused, from the top), or removes the track.
    pub(crate) fn load(&mut self, path: Option<PathBuf>, shared: &Mapping) {
        self.asked += 1;
        self.ctl.playing.store(false, Relaxed);
        self.ctl.seek.store(0, Relaxed);
        self.audio = None;
        self.send(None);
        shared.backing_len.store(0, Relaxed);
        shared
            .backing_status
            .store(if path.is_some() { LOADING } else { NONE }, Relaxed);
        if let Some(p) = path {
            let _ = self.load.send((self.asked, p));
        }
    }

    /// `Request::BackingSet`.
    pub(crate) fn set(&self, playing: bool, looped: bool, gain: f32) {
        self.ctl.looped.store(looped, Relaxed);
        let gain = if gain.is_finite() { gain.clamp(0.0, 4.0) } else { 1.0 }; // NaN would reach the monitor
        self.ctl.gain.store(gain.to_bits(), Relaxed);
        self.ctl.playing.store(playing, Relaxed);
    }

    /// `Request::BackingSeek`.
    pub(crate) fn seek(&self, to: u64, shared: &Mapping) {
        let len = shared.backing_len.load(Relaxed);
        self.ctl.seek.store(to.min(len), Relaxed);
        if let Some(Source::Stream(s)) = &self.audio {
            s.need.store(to.min(len), Relaxed); // decoded there before Play reads it
        }
    }

    /// The main thread's round: a decoded file goes to the callback, and the ones it let go are dropped here.
    pub(crate) fn tick(&mut self, shared: &Mapping) {
        while let Ok((n, got)) = self.loaded.try_recv() {
            if n != self.asked {
                continue; // a newer load or a remove came since
            }
            match got {
                Ok(a) => {
                    shared.backing_len.store(a.frames(), Relaxed);
                    self.ctl.seek.store(0, Relaxed);
                    self.audio = Some(a.clone());
                    self.send(Some(a));
                    shared.backing_status.store(READY, Relaxed);
                }
                Err(e) => {
                    eprintln!("backing track: {e}"); // stderr is engine.log
                    shared.backing_status.store(FAILED, Relaxed);
                }
            }
        }
        if let Some((_, back)) = &mut self.ends {
            while back.pop().is_ok() {}
        }
    }

    fn send(&mut self, audio: Option<Audio>) {
        if let Some((tx, _)) = &mut self.ends {
            let _ = tx.push(audio); // full only if the callback stopped running: a reopen sends the file again
        }
    }
}

fn decode(pool: &Pool, path: &std::path::Path) -> Result<Audio, String> {
    let a = pool.open(path, 0, MAX_FRAMES)?;
    if let Source::Stream(s) = &a {
        s.cue_at.store(0, Relaxed); // a loop and Play at the end start from the top
    }
    Ok(a)
}

/// A control with `samples` (mono) loaded as if decoded, and its player on `shared` (tests).
#[cfg(test)]
pub(crate) fn loaded_player(samples: Vec<f32>, shared: &Mapping) -> (Control, Player) {
    let mut c = Control::start().unwrap();
    let p = c.player(shared);
    c.asked = 1;
    let (tx, rx) = mpsc::channel();
    c.loaded = rx;
    tx.send((1, Ok(Source::Whole(Arc::new(vec![samples]))))).unwrap();
    c.tick(shared);
    (c, p)
}

#[cfg(test)]
#[allow(clippy::float_cmp)] // exact values are the point
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::Ordering::Relaxed;

    use assert_no_alloc::assert_no_alloc;

    use super::{Control, READY};
    use crate::stream::Source;

    /// A control with `samples` (mono) loaded as if decoded, and its player.
    fn loaded(samples: Vec<f32>) -> (Control, super::Player, crate::os::Mapping) {
        let (_, shared) = crate::os::create_fresh().unwrap();
        let (c, p) = super::loaded_player(samples, &shared);
        assert_eq!(shared.backing_status.load(Relaxed), READY);
        (c, p, shared)
    }

    fn block(p: &mut super::Player, shared: &crate::os::Mapping, n: usize) -> (Vec<f32>, Vec<f32>) {
        let (mut l, mut r) = (vec![0.0; n], vec![0.0; n]);
        assert_no_alloc(|| p.render(Some(&mut l), Some(&mut r), n, shared));
        (l, r)
    }

    #[test]
    fn it_plays_paused_from_the_top_loops_and_stops_at_its_end() {
        let (c, mut p, shared) = loaded((1..=6).map(|i| i as f32 / 10.0).collect());
        assert_eq!(block(&mut p, &shared, 4).0, [0.0; 4], "loaded paused");
        c.set(true, false, 1.0);
        let (l, r) = block(&mut p, &shared, 4);
        assert_eq!(l, [0.1 * 0.25, 0.2 * 0.5, 0.3 * 0.75, 0.4], "Play glides in");
        assert_eq!(r, l, "a mono file on both sides");
        assert_eq!(block(&mut p, &shared, 4).0, [0.5, 0.6, 0.0, 0.0], "its end stops it");
        assert_eq!(shared.backing_playing.load(Relaxed), 0);
        c.set(true, true, 1.0); // Play at the end starts over
        assert_eq!(block(&mut p, &shared, 8).0[7], 0.2, "looped, from the top");
        assert_eq!(shared.backing_pos.load(Relaxed), 2);
        c.seek(5, &shared);
        assert_eq!(block(&mut p, &shared, 2).0, [0.6, 0.1]);
        assert_eq!(shared.backing_pos.load(Relaxed), 1);
        c.set(false, false, f32::NAN);
        c.seek(6, &shared); // to its end, then Play at once: from the top
        c.set(true, false, f32::NAN);
        assert_eq!(block(&mut p, &shared, 2).0, [0.1, 0.2], "a NaN level is unity");
    }

    /// Today's 2026-12-14 rule: the backing track plays on the monitor pair with every Hear off.
    #[test]
    fn the_callback_plays_it_with_hear_off_without_allocating() {
        use pf_audio::{AudioCallback, Engine, Planar};
        let (_, shared) = crate::os::create_fresh().unwrap();
        let shared = Arc::new(shared);
        let mut c = Control::start().unwrap();
        let (engine, mut controller) = Engine::new();
        let outs = [controller.take_call_out(), controller.take_instrument_out()];
        let mut cb = crate::callback::Callback::new(
            engine,
            outs,
            Arc::clone(&shared),
            Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            Arc::default(),
        )
        .with_backing(c.player(&shared));
        c.asked = 1;
        let (tx, rx) = std::sync::mpsc::channel();
        c.loaded = rx;
        tx.send((1, Ok(Source::Whole(Arc::new(vec![vec![0.25; 64], vec![-0.25; 64]])))))
            .unwrap();
        c.tick(&shared);
        c.set(true, false, 1.0);
        let (mut input, mut output) = (vec![0.5_f32; 2 * 16], vec![0.0_f32; 2 * 16]);
        for _ in 0..2 {
            output.fill(0.0);
            assert_no_alloc(|| {
                let input = Planar::try_new(&mut input, 16).unwrap();
                let mut output = Planar::try_new(&mut output, 16).unwrap();
                cb.process(&input, &mut output);
            });
        }
        assert!(output[..16].iter().all(|&s| s == 0.25), "{:?}", &output[..4]);
        assert!(output[16..].iter().all(|&s| s == -0.25), "{:?}", &output[16..20]);
        assert_eq!(shared.backing_pos.load(Relaxed), 32);
    }

    #[test]
    fn a_new_level_glides_over_a_block_and_the_peak_is_kept() {
        let (c, mut p, shared) = loaded(vec![0.5; 64]);
        c.set(true, false, 1.0);
        block(&mut p, &shared, 4);
        assert_eq!(f32::from_bits(shared.backing_peak.load(Relaxed)), 0.5);
        c.set(true, false, 0.0);
        let (l, _) = block(&mut p, &shared, 4);
        assert_eq!(l, [0.375, 0.25, 0.125, 0.0]);
        assert_eq!(block(&mut p, &shared, 4).0, [0.0; 4]);
        c.set(true, false, 1.0);
        block(&mut p, &shared, 4);
        c.set(false, false, 1.0);
        assert_eq!(
            block(&mut p, &shared, 4).0,
            [0.375, 0.25, 0.125, 0.0],
            "Pause glides out"
        );
        assert_eq!(shared.backing_playing.load(Relaxed), 0);
    }

    #[test]
    fn a_removed_track_goes_back_to_the_main_thread_and_a_stale_load_is_ignored() {
        let (mut c, mut p, shared) = loaded(vec![0.5; 64]);
        c.set(true, false, 1.0);
        block(&mut p, &shared, 4);
        let Some(Source::Whole(held)) = c.audio.clone() else {
            panic!("held whole")
        };
        c.load(None, &shared);
        assert_eq!(block(&mut p, &shared, 4).0, [0.0; 4]);
        c.tick(&shared);
        assert_eq!(
            Arc::strong_count(&held),
            1,
            "freed on the main thread, not the audio one"
        );
        let (tx, rx) = std::sync::mpsc::channel();
        c.loaded = rx;
        tx.send((0, Ok(Source::Whole(held)))).unwrap();
        c.tick(&shared);
        assert!(c.audio.is_none(), "a load from before the remove");
    }

    #[test]
    fn a_long_file_streams_held_from_the_top_and_a_seek_decodes_there_first() {
        let path = std::env::temp_dir().join(format!("pf-backing-long-{}.wav", std::process::id()));
        let long = [vec![0.25f32; 11 * 48_000]];
        std::fs::write(
            &path,
            pf_files::wav_bytes(&long, pf_files::Depth::Int24, 48_000, &mut || 0.0).unwrap(),
        )
        .unwrap();
        let (_, shared) = crate::os::create_fresh().unwrap();
        let mut c = Control::start().unwrap();
        c.load(Some(path.clone()), &shared);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while shared.backing_status.load(Relaxed) != READY && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(5));
            c.tick(&shared);
        }
        let Some(Source::Stream(s)) = c.audio.clone() else {
            panic!("streamed")
        };
        assert_eq!(shared.backing_len.load(Relaxed), 11 * 48_000);
        assert_eq!(s.cue_at.load(Relaxed), 0, "the top held, for a loop");
        c.seek(300_000, &shared);
        assert_eq!(s.need.load(Relaxed), 300_000);
        drop((c, s));
        std::fs::remove_file(&path).unwrap();
    }
}
