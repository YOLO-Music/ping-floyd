//! Takes on disk: the writer thread's streams, each take's `.done`, and recovering a dead engine's.

use super::{Finish, Recording, WRITE_EVERY};
use crate::wire::JamTakeDone;
use rtrb::Consumer;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{Ordering::Acquire, Ordering::Relaxed};
use std::sync::mpsc::{self, Receiver};

/// One take's FLAC as it's written.
pub(super) struct TakeOut {
    from: Consumer<f32>,
    path: PathBuf,
    mono: bool,
    flac: Option<pf_files::FlacStream>,
    file: Option<std::fs::File>,
    error: Option<String>,
    written: u64,
    /// The silence written first.
    lag: usize,
    l: Vec<f32>,
    r: Vec<f32>,
}

impl TakeOut {
    /// Creates the file; `lag` frames of silence first (a dry copy's), not counted as tapped.
    pub(super) fn open(from: Consumer<f32>, path: PathBuf, mono: bool, lag: usize) -> Self {
        let mut t = Self {
            from,
            path,
            mono,
            flac: None,
            file: None,
            error: None,
            written: 0,
            lag,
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

    /// Everything in the ring onto the file (dropped, after a write failed).
    pub(super) fn drain(&mut self) {
        let Ok(chunk) = self.from.read_chunk(self.from.slots() & !1) else {
            return;
        };
        let (a, b) = chunk.as_slices();
        self.l.clear();
        self.r.clear();
        for pair in a.as_chunks::<2>().0.iter().chain(b.as_chunks::<2>().0) {
            self.l.push(pair[0]);
            self.r.push(pair[1]);
        }
        chunk.commit_all();
        self.written += self.l.len() as u64;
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
        done.frames = self.written + self.lag as u64;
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
/// `since`: the takes begun when it was armed, if none was under way; `guess`: its place as armed, kept in
/// `<file>.rec` once it taps.
pub(super) fn write_takes(
    files: Vec<(Consumer<f32>, PathBuf, bool, usize)>,
    rec: &Recording,
    since: Option<u64>,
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
            .is_none_or(|s| rec.acked.load(Acquire) >= s && !rec.on.load(Acquire))
    };
    let tapped = || since.is_none_or(|b| rec.begun.load(Acquire) != b);
    let mut placed = false;
    loop {
        outs.iter_mut().for_each(TakeOut::drain);
        if !placed && tapped() {
            placed = true;
            for (i, out) in outs.iter().enumerate() {
                out.keep_place(Some(&JamTakeDone {
                    at: rec.at.load(Relaxed),
                    head: rec.head.load(Relaxed),
                    frames: 0,
                    latency: guess.latency.get(i).copied().unwrap_or(0.0),
                    cycle: guess.cycle,
                    dropped: 0,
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
    let (at, head, frames) = if tapped() {
        (rec.at.load(Relaxed), rec.head.load(Relaxed), rec.frames.load(Relaxed))
    } else {
        (0, 0, 0) // stopped before it played: an empty take
    };
    for (i, out) in outs.into_iter().enumerate() {
        let done = JamTakeDone {
            at,
            head,
            frames: 0,
            latency: f.latency.get(i).copied().unwrap_or(0.0),
            cycle: f.cycle,
            dropped: frames.saturating_sub(out.written),
            moved: f.moved,
            error: None,
        };
        out.close(done);
    }
}
