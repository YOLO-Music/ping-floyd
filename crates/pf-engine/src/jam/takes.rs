//! Takes on disk: the writer thread's streams, each take's `.done`, and recovering a dead engine's.

use super::{Finish, Place, Recording, WRITE_EVERY};
use crate::wire::JamTakeDone;
use pf_audio::TapOut;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{Ordering::Acquire, Ordering::Relaxed};
use std::sync::mpsc::{self, Receiver};

/// One take's FLAC as it's written.
pub(super) struct TakeOut {
    from: TapOut,
    path: PathBuf,
    mono: bool,
    flac: Option<pf_files::FlacStream>,
    file: Option<std::fs::File>,
    error: Option<String>,
    written: u64,
    /// The silence written first.
    lag: usize,
    /// The silence written where frames were dropped, and the file's first frame of it.
    silence: u64,
    gap: Option<u64>,
    l: Vec<f32>,
    r: Vec<f32>,
}

impl TakeOut {
    /// Creates the file; `lag` frames of silence first (a dry copy's), not counted as tapped.
    pub(super) fn open(from: TapOut, path: PathBuf, mono: bool, lag: usize) -> Self {
        let mut t = Self {
            from,
            path,
            mono,
            flac: None,
            file: None,
            error: None,
            written: 0,
            lag,
            silence: 0,
            gap: None,
            l: Vec::new(),
            r: Vec::new(),
        };
        let made = pf_files::FlacStream::new(if mono { 1 } else { 2 }, 48_000)
            .map_err(|e| e.to_string())
            .and_then(|mut flac| {
                let mut f = std::fs::File::create_new(&t.path).map_err(|e| e.to_string())?;
                f.write_all(&flac.head()).map_err(|e| e.to_string())?;
                let pad = vec![0.0; lag];
                let bytes = if mono {
                    flac.push(&[&pad])
                } else {
                    flac.push(&[&pad, &pad])
                };
                f.write_all(&bytes).map_err(|e| e.to_string())?;
                Ok((flac, f))
            });
        match made {
            Ok((flac, f)) => (t.flac, t.file) = (Some(flac), Some(f)),
            Err(e) => t.error = Some(e),
        }
        t.keep_place(None);
        t
    }

    /// `<file>.rec` while it's open: its place once it taps (`None` before), for [`recover`].
    pub(super) fn keep_place(&self, place: Option<&JamTakeDone>) {
        if let Err(e) = write_json(&rec_file(&self.path), &place) {
            eprintln!("jam: {}: {e}", self.path.display()); // stderr is engine.log
        }
    }

    /// Everything in the ring onto the file (dropped, after a write failed), silence where frames are missing, so what
    /// comes after them stays in time.
    pub(super) fn drain(&mut self) {
        let Ok(chunk) = self.from.audio.read_chunk(self.from.audio.slots() & !1) else {
            return;
        };
        let (a, b) = chunk.as_slices();
        self.l.clear();
        self.r.clear();
        let mut pairs = a.as_chunks::<2>().0.iter().chain(b.as_chunks::<2>().0);
        let end = self.written + chunk.len() as u64 / 2;
        // a gap at the end waits for the frames after it
        while let Some(gap) = self.from.gaps.peek().ok().copied().filter(|g| g.at < end) {
            let _ = self.from.gaps.pop();
            for pair in pairs.by_ref().take((gap.at - self.written) as usize) {
                self.l.push(pair[0]);
                self.r.push(pair[1]);
            }
            self.written = gap.at;
            self.gap.get_or_insert(self.lag as u64 + gap.at + self.silence);
            self.silence += gap.frames;
            let len = self.l.len() + gap.frames as usize;
            self.l.resize(len, 0.0);
            self.r.resize(len, 0.0);
        }
        for pair in pairs {
            self.l.push(pair[0]);
            self.r.push(pair[1]);
        }
        chunk.commit_all();
        self.written = end;
        let (Some(flac), Some(file)) = (&mut self.flac, &mut self.file) else {
            return;
        };
        let bytes = if self.mono {
            flac.push(&[&self.l])
        } else {
            flac.push(&[&self.l, &self.r])
        };
        // the length so far into STREAMINFO with each new frame: a crash leaves a file that knows its length
        let wrote = file.write_all(&bytes).and_then(|()| {
            if bytes.is_empty() {
                return Ok(());
            }
            file.seek(SeekFrom::Start(pf_files::FLAC_LENGTH_AT))?;
            file.write_all(&flac.length())?;
            file.seek(SeekFrom::End(0)).map(drop)
        });
        if let Err(e) = wrote {
            self.error = Some(e.to_string());
            self.file = None;
        }
    }

    /// The last frame and the length, then `<file>.done`.
    pub(super) fn close(mut self, mut done: JamTakeDone) {
        if let (Some(flac), Some(file)) = (&mut self.flac, &mut self.file) {
            let (last, length) = flac.finish();
            let closed = file
                .write_all(&last)
                .and_then(|()| file.seek(SeekFrom::Start(pf_files::FLAC_LENGTH_AT)))
                .and_then(|_| file.write_all(&length))
                .and_then(|()| file.sync_all());
            if let Err(e) = closed {
                self.error = Some(e.to_string());
            }
        }
        done.frames = self.written + self.silence + self.lag as u64;
        // dropped to the end: the file is that much short
        done.gap = self.gap.or((done.dropped > self.silence).then_some(done.frames));
        done.error = self.error.take();
        tell_done(&self.path, &done);
    }
}

/// `path` with `.<ext>` added.
pub(super) fn beside(path: &Path, ext: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".");
    name.push(ext);
    PathBuf::from(name)
}

/// `<file>.rec`: a take still open, and its place once it taps.
pub(crate) fn rec_file(path: &Path) -> PathBuf {
    beside(path, "rec")
}

/// JSON through a `.tmp`: the reader gets it whole or not at all.
fn write_json(to: &Path, v: &impl serde::Serialize) -> std::io::Result<()> {
    let tmp = beside(to, "tmp");
    std::fs::write(&tmp, serde_json::to_vec(v).map_err(std::io::Error::other)?)?;
    std::fs::rename(&tmp, to)
}

/// `<file>.done`: the app lands the take by it.
fn write_done(path: &Path, done: &JamTakeDone) -> std::io::Result<()> {
    write_json(&beside(path, "done"), done)
}

/// `<file>.done`, then its `.rec` goes. A full disk keeps the `.rec`: the app lands the take by it at its next launch.
fn tell_done(path: &Path, done: &JamTakeDone) {
    match write_done(path, done) {
        Ok(()) => drop(std::fs::remove_file(rec_file(path))),
        Err(e) => eprintln!("jam: {}: {e}", path.display()), // stderr is engine.log
    }
}

/// On the app's side, before the engine is told: `<file>.rec` says the take isn't over, so one the engine never opens
/// is told by [`recover`] too.
pub(crate) fn mark_armed(path: &Path) {
    if let Err(e) = write_json(&rec_file(path), &None::<JamTakeDone>) {
        eprintln!("jam: {}: {e}", path.display());
    }
}

/// On the app's side, after its engine died: a take it left open (its `<file>.rec`) gets its `.done`, placed where
/// it began tapping with the length its FLAC's header has (every whole frame written), empty if it never tapped, or
/// an error if no engine opened it.
pub(crate) fn recover(path: &Path) {
    let Ok(kept) = std::fs::read(rec_file(path)) else {
        return;
    };
    let place = serde_json::from_slice::<Option<JamTakeDone>>(&kept).ok().flatten();
    let done = place.map_or(
        JamTakeDone {
            at: 0,
            head: 0,
            frames: 0,
            latency: 0.0,
            cycle: None,
            dropped: 0,
            gap: None,
            moved: 0.0,
            error: (!path.exists()).then(|| "the audio engine wasn't running".into()),
        },
        |d| JamTakeDone {
            frames: pf_files::flac_length(path).unwrap_or(0),
            ..d
        },
    );
    tell_done(path, &done);
}

/// The take writer: empties the rings into the files every [`WRITE_EVERY`], and once told the take is over (and
/// the callback has stopped tapping), closes them.
/// `take`: its place as the callback records it; `guess`: its latency as armed, kept in `<file>.rec` once it taps.
pub(super) fn write_takes(
    files: Vec<(TapOut, PathBuf, bool, usize)>,
    rec: &Recording,
    take: &Place,
    finish: &Receiver<Finish>,
    guess: &Finish,
) {
    let mut outs: Vec<TakeOut> = files
        .into_iter()
        .map(|(from, path, mono, lag)| TakeOut::open(from, path, mono, lag))
        .collect();
    let mut asked: Option<Finish> = None;
    let over = |f: &Finish| {
        f.seq
            .is_none_or(|s| rec.closed.load(Acquire) >= s || rec.acked.load(Acquire) >= s && !take.on.load(Acquire))
    };
    let mut placed = false;
    loop {
        outs.iter_mut().for_each(TakeOut::drain);
        if !placed && take.begun.load(Acquire) {
            placed = true;
            for (i, out) in outs.iter().enumerate() {
                out.keep_place(Some(&JamTakeDone {
                    at: take.at.load(Relaxed),
                    head: take.head.load(Relaxed),
                    frames: 0,
                    latency: guess.latency.get(i).copied().unwrap_or(0.0),
                    cycle: guess.cycle,
                    dropped: 0,
                    gap: None,
                    moved: 0.0,
                    error: None,
                }));
            }
        }
        if asked.as_ref().is_some_and(over) {
            break;
        }
        match finish.recv_timeout(WRITE_EVERY) {
            Ok(f) => asked = Some(f),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                std::thread::sleep(WRITE_EVERY); // at once from here on: the callback's answer may be blocks away
                asked.get_or_insert(Finish {
                    seq: None,
                    latency: Vec::new(),
                    moved: 0.0,
                    cycle: None,
                });
            }
        }
    }
    outs.iter_mut().for_each(TakeOut::drain); // what came in after the last round
    let f = asked.unwrap_or(Finish {
        seq: None,
        latency: Vec::new(),
        moved: 0.0,
        cycle: None,
    });
    // stopped before it played: all 0, an empty take
    let (at, head, frames) = (
        take.at.load(Relaxed),
        take.head.load(Relaxed),
        take.frames.load(Relaxed),
    );
    for (i, out) in outs.into_iter().enumerate() {
        let done = JamTakeDone {
            at,
            head,
            frames: 0,
            latency: f.latency.get(i).copied().unwrap_or(0.0),
            cycle: f.cycle,
            dropped: frames.saturating_sub(out.written),
            gap: None,
            moved: f.moved,
            error: None,
        };
        out.close(done);
    }
}
