//! A rack run over a file for an Export (#1346) or a Rebounce (#1134): in an engine process of its own, so a plug-in
//! that crashes or hangs costs that render and never the call, and Cancel can end it whatever a plug-in does. The files
//! are raw interleaved stereo f32 at 48 kHz: nothing clips on the way.

use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

use pf_audio::{Insert, Planar};
use serde::{Deserialize, Serialize};

use crate::Error;
use crate::insert::{BLOCK, Instance};
use crate::jam::{Lanes, NoteEvent, Notes, Seat, events};
use crate::os::{self, Job};
use crate::wire::{JamNote, SlotSpec};

mod quiet;

/// The longest render: an hour at 48 kHz, as a jam region.
const MAX_FRAMES: u64 = 48_000 * 3_600;
/// The longest tail a rack rings on past its file: 10 s.
pub const MAX_TAIL: u64 = 480_000;
/// Silence this long after the file ends the tail (2 s: an echo's repeats are closer)…
const QUIET: u64 = 96_000;
/// …silence being under −90 dBFS.
const SILENT: f32 = 3.2e-5;
/// Or the tail is a steady hiss (an amp's or a tape's): this many windows in a row, half a second each, alike…
const STEADY: usize = 4;
const WINDOW: u32 = 24_000;
/// …within 1 dB, and all under −40 dBFS. It's cut where the hiss alone begins.
const ALIKE: f64 = 1.12;
const HISS: f64 = 0.01;
/// How long effects get to finish loading in the background (an amp's model) before the first block; an instrument has
/// until it's quiet ([`quiet`]).
/// One that takes longer and says so is run again ([`TURNS`]).
/// shortcut: a fixed time; one that loads longer and says nothing renders its first blocks without its model.
const SETTLE: Duration = Duration::from_secs(1);
/// How often a rack is set up and run at most: again each time a plug-in asked to be set up anew while it ran.
const TURNS: usize = 3;
/// Bytes of a frame.
const FRAME: usize = 8;

/// What an instrument played ([left, right] at 48 kHz), and whether it was still loading its sounds after a minute: notes
/// may be missing then.
pub type Rendered = ([Vec<f32>; 2], bool);

/// A strip's inserts as they were when asked ([`crate::JamHandle::rack`]), to run files through.
#[derive(Clone, Debug)]
pub struct Rack {
    /// The engine's binary and its arguments.
    program: Arc<(PathBuf, Vec<String>)>,
    slots: Vec<SlotSpec>,
}

/// The inserts and their states as they are (the drag grip's file key).
impl std::hash::Hash for Rack {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.slots.hash(state);
    }
}

/// What the process is told, as JSON in a file.
#[derive(Serialize, Deserialize)]
struct Task {
    source: PathBuf,
    out: PathBuf,
    tail: u64,
    slots: Vec<SlotSpec>,
    /// What its instrument plays, instead of a source.
    part: Option<Part>,
}

/// A track's notes from the first frame to the last.
#[derive(Serialize, Deserialize)]
struct Part {
    notes: Vec<JamNote>,
    frames: u64,
}

impl Rack {
    pub(crate) fn new(program: Arc<(PathBuf, Vec<String>)>, slots: Vec<SlotSpec>) -> Self {
        Self { program, slots }
    }

    /// Whether an instrument is on: it plays notes ([`Self::render_notes`]).
    #[must_use]
    pub fn plays_notes(&self) -> bool {
        self.slots.iter().any(|s| s.insert.is_instrument())
    }

    /// Its instrument alone, or its effects alone; `None` with none on.
    #[must_use]
    pub fn only(&self, instrument: bool) -> Option<Self> {
        let slots: Vec<_> = (self.slots.iter())
            .filter(|s| s.insert.is_instrument() == instrument)
            .cloned()
            .collect();
        (!slots.is_empty()).then(|| Self::new(Arc::clone(&self.program), slots))
    }

    /// Runs `audio` ([left, right] at 48 kHz) through the inserts, in time (their latency taken off), and on for up
    /// to `tail` frames until they fall silent: at least as long as it came. `dir`: a folder for its files, there
    /// already. Blocks until done, `Ok(None)` once `cancel` is set; the process is gone when this returns.
    pub fn render(
        &self,
        audio: [Vec<f32>; 2],
        tail: u64,
        dir: &Path,
        cancel: &AtomicBool,
    ) -> Result<Option<[Vec<f32>; 2]>, String> {
        if self.plays_notes() {
            return Err("an instrument plays notes, not audio".into()); // its render would be silence
        }
        let done = self.start(Some(audio), None, tail, dir, cancel)?;
        Ok(done.map(|d| d.0))
    }

    /// [`Self::render`] for an instrument track: its instrument plays `notes` (positions from the first frame) over
    /// `frames` frames, the ones live playback gives it, then its tail. A note past the end is let go of there.
    pub fn render_notes(
        &self,
        mut notes: Vec<JamNote>,
        frames: u64,
        tail: u64,
        dir: &Path,
        cancel: &AtomicBool,
    ) -> Result<Option<Rendered>, String> {
        if !self.plays_notes() {
            return Err("no instrument is on".into());
        }
        if frames > MAX_FRAMES {
            return Err("an instrument track is up to an hour".into());
        }
        let end = frames as f64;
        notes.retain(|n| n.start < end);
        for n in &mut notes {
            n.len = n.len.min(end - n.start);
        }
        self.start(None, Some(Part { notes, frames }), tail, dir, cancel)
    }

    fn start(
        &self,
        audio: Option<[Vec<f32>; 2]>,
        notes: Option<Part>,
        tail: u64,
        dir: &Path,
        cancel: &AtomicBool,
    ) -> Result<Option<Rendered>, String> {
        let task = Task {
            source: dir.join("rack-in.f32"),
            out: dir.join("rack-out.f32"),
            tail: tail.min(MAX_TAIL),
            slots: self.slots.clone(),
            part: notes,
        };
        let told = dir.join("rack.json");
        let late = late_path(&task.out);
        let files = [
            &task.source,
            &task.out,
            &err_path(&task.out),
            &part(&task.out),
            &late,
            &told,
        ]
        .map(Clone::clone);
        let clean = || {
            for f in &files {
                let _ = std::fs::remove_file(f); // most aren't there
            }
        };
        clean();
        let wrote = audio.as_ref().map_or(Ok(()), |a| write_raw(&task.source, a));
        drop(audio); // it's in the file: a long track isn't held twice while the plug-ins run
        let done = wrote
            .and_then(|()| std::fs::write(&told, serde_json::to_vec(&task)?))
            .map_err(|e| e.to_string())
            .and_then(|()| self.run(&told, &task.out, cancel))
            .and_then(|whole| {
                Ok(if whole {
                    Some((read_raw(&task.out).map_err(|e| e.to_string())?, late.exists()))
                } else {
                    None
                })
            });
        clean();
        done
    }

    /// The process, to its end; `false`: canceled.
    fn run(&self, told: &Path, out: &Path, cancel: &AtomicBool) -> Result<bool, String> {
        let job = Job::new().map_err(|e| e.to_string())?; // the app going away ends it too
        let mut command = Command::new(&self.program.0);
        command
            .arg("--render")
            .arg(told)
            .args(&self.program.1)
            .stdin(Stdio::piped()) // held open while this waits: its end is the process's
            .stdout(Stdio::null())
            .stderr(Stdio::null()); // what plug-ins print
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = command
            .spawn()
            .map_err(|e| format!("the effects couldn't start ({}: {e})", self.program.0.display()))?;
        let _ = job.assign(&child);
        let end = loop {
            if cancel.load(Relaxed) {
                break Ok(false);
            }
            let ended = child.try_wait().unwrap_or_default();
            if out.exists() {
                break Ok(true); // whole (renamed): how its plug-ins unload doesn't matter
            }
            if let Some(status) = ended {
                break Err(why(std::fs::read_to_string(err_path(out)).ok(), status.code()));
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let _ = child.kill();
        let _ = child.wait();
        end
    }
}

/// Why the process ended with no output: `said`, else by its exit code. 1 is a failure it knew of ([`child`]) but
/// couldn't write down; a crash ends otherwise.
fn why(said: Option<String>, code: Option<i32>) -> String {
    said.filter(|s| !s.is_empty()).unwrap_or_else(|| {
        match code {
            Some(1) => "its files couldn't be written: is the disk full?",
            _ => "a plug-in crashed",
        }
        .into()
    })
}

/// Says why `out` won't come: written beside it and renamed, so the app never reads it half-written.
fn refuse(out: &Path, why: &str) {
    let mut part = err_path(out).into_os_string();
    part.push(".part");
    if std::fs::write(&part, why).is_ok() {
        let _ = std::fs::rename(&part, err_path(out));
    }
}

/// Where a render's failure is told.
fn err_path(out: &Path) -> PathBuf {
    let mut p = out.as_os_str().to_owned();
    p.push(".err");
    p.into()
}

/// `<out>.late`, there with it when an instrument never finished loading.
fn late_path(out: &Path) -> PathBuf {
    let mut p = out.as_os_str().to_owned();
    p.push(".late");
    p.into()
}

/// `<out>.part`, until it's whole.
fn part(out: &Path) -> PathBuf {
    let mut p = out.as_os_str().to_owned();
    p.push(".part");
    p.into()
}

fn write_raw(file: &Path, [l, r]: &[Vec<f32>; 2]) -> std::io::Result<()> {
    let mut w = BufWriter::new(File::create(file)?);
    for (l, r) in l.iter().zip(r) {
        w.write_all(&l.to_le_bytes())?;
        w.write_all(&r.to_le_bytes())?;
    }
    w.flush()
}

fn read_raw(file: &Path) -> std::io::Result<[Vec<f32>; 2]> {
    let file = File::open(file)?;
    let n = usize::try_from(file.metadata()?.len()).unwrap_or(0) / FRAME;
    let mut out = [Vec::with_capacity(n), Vec::with_capacity(n)];
    let mut from = BufReader::new(file);
    let mut frame = [0; FRAME];
    for _ in 0..n {
        from.read_exact(&mut frame)?;
        let (l, r) = sides(frame);
        out[0].push(l);
        out[1].push(r);
    }
    Ok(out)
}

/// A frame's left and right.
pub(crate) fn sides(frame: [u8; FRAME]) -> (f32, f32) {
    let both = u64::from_le_bytes(frame);
    (f32::from_bits(both as u32), f32::from_bits((both >> 32) as u32))
}

/// The process's side: the file `told` names, rendered; a failure is told beside `out` too.
pub(crate) fn child(told: &Path, test_inserts: bool) -> Result<(), Error> {
    std::thread::spawn(|| {
        let _ = std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink());
        std::process::exit(1); // the app is gone (Windows' job ends it too)
    });
    let task: Task = serde_json::from_slice(&std::fs::read(told)?).map_err(|e| Error::Args(e.to_string()))?;
    work(&task, test_inserts).map_err(|e| {
        refuse(&task.out, &e);
        Error::Args(e)
    })
}

fn work(task: &Task, test_inserts: bool) -> Result<(), String> {
    let mut instances: Vec<Box<dyn Instance>> = Vec::new();
    let lanes = Arc::default();
    for slot in &task.slots {
        let mut i =
            crate::host::load(&slot.insert, test_inserts).map_err(|e| format!("{} won't load: {e}", slot.name))?;
        i.offline();
        if slot.insert.is_instrument() {
            i.plays(Seat::new(Arc::clone(&lanes), Some(0)))
                .map_err(|e| format!("{} won't load: {e}", slot.name))?;
        }
        instances.push(i);
    }
    let mut asked = None;
    let mut late = [None; TURNS];
    for turn in 0..TURNS {
        let (chain, loaded) = set_up(&mut instances, &task.slots, test_inserts)?;
        late[turn] = Some(latency(&chain));
        run_through(task, &lanes, chain)?;
        if let Some((_, slot)) = (instances.iter().zip(&task.slots)).find(|(i, _)| i.silenced_blocks() > 0) {
            return Err(format!(
                "{} stopped working partway, so part of it is silent",
                slot.name
            ));
        }
        // one that wasn't ready after all (a model that loaded late): the file came out of time, or without it
        asked = None;
        for (i, slot) in instances.iter_mut().zip(&task.slots) {
            // every one is asked: it clears its request
            if i.needs_reactivation() {
                asked.get_or_insert(&slot.name);
            }
        }
        // one that asks after every run and is never later for it: the last file is as good as any (#1393's review)
        // its latency now read again: that last request may have been for a new one (#1396)
        let settled = |instances: &mut [_]| -> Result<bool, String> {
            Ok(turn + 1 == TURNS
                && late[turn] == late[turn - 1]
                && late[turn] == Some(latency(&set_up(instances, &task.slots, test_inserts)?.0)))
        };
        if asked.is_none() || settled(&mut instances)? {
            if !loaded {
                std::fs::write(late_path(&task.out), "").map_err(|e| e.to_string())?;
            }
            return std::fs::rename(part(&task.out), &task.out).map_err(|e| e.to_string());
        }
    }
    let name = asked.map_or("a plug-in", String::as_str);
    Err(format!(
        "{name} kept starting over, so part of it may be missing: try again"
    ))
}

/// The chain's latency in frames.
fn latency(chain: &[Box<dyn Insert>]) -> usize {
    chain.iter().map(|i| i.latency_frames()).sum()
}

/// Every plug-in's processor, once they had their time to load; false: an instrument still wasn't done.
fn set_up(
    instances: &mut [Box<dyn Instance>],
    slots: &[SlotSpec],
    test_inserts: bool,
) -> Result<(Vec<Box<dyn Insert>>, bool), String> {
    let mut chain = Vec::new();
    for (i, slot) in instances.iter_mut().zip(slots) {
        let made = i.activate(Arc::new(()));
        chain.push(made.map_err(|e| format!("{} won't start: {e}", slot.name))?);
    }
    let plays = slots.iter().any(|s| s.insert.is_instrument());
    let settle = || {
        if plays {
            return quiet::wait(test_inserts);
        }
        let until = Instant::now() + SETTLE;
        while Instant::now() < until {
            os::pump_windows();
            std::thread::sleep(Duration::from_millis(5));
        }
        true
    };
    let (mut loaded, mut again) = (settle(), false);
    for ((i, slot), insert) in instances.iter_mut().zip(slots).zip(&mut chain) {
        if i.needs_reactivation() {
            // set up again, as live (its latency changed once it had loaded); its processor goes first
            again = true;
            *insert = Box::new(crate::insert::Silent);
            *insert = i
                .activate(Arc::new(()))
                .map_err(|e| format!("{} won't start: {e}", slot.name))?;
        }
    }
    if again && plays {
        loaded = settle(); // set up again, it may load its sounds again
    }
    Ok((chain, loaded))
}

/// The source through `chain`, into the output's `.part`.
fn run_through(task: &Task, lanes: &Arc<Lanes>, mut chain: Vec<Box<dyn Insert>>) -> Result<(), String> {
    let (source, out, tail) = (task.source.clone(), task.out.clone(), task.tail);
    let score = (task.part.as_ref()).map(|p| (Notes::new(Arc::clone(lanes)), events(&p.notes), p.frames));
    let render = std::thread::spawn(move || -> std::io::Result<()> {
        let mut w = BufWriter::new(File::create(part(&out))?);
        let keep = match score {
            Some((notes, events, frames)) => {
                let mut silence = std::io::repeat(0).take(frames * FRAME as u64);
                stream(&mut silence, &mut w, tail, &mut chain, Some((notes, &events)))?
            }
            None => stream(&mut BufReader::new(File::open(source)?), &mut w, tail, &mut chain, None)?,
        };
        drop(chain); // the processors before their instances
        let file = w.into_inner().map_err(std::io::IntoInnerError::into_error)?;
        file.set_len(keep * FRAME as u64)
    });
    while !render.is_finished() {
        os::pump_windows(); // a plug-in may wait for its main thread
        std::thread::sleep(Duration::from_millis(5));
    }
    match render.join() {
        Ok(done) => done.map_err(|e| e.to_string()),
        Err(_) => Err("the render stopped".into()),
    }
}

/// `from` through `chain` into `to`, the chain's latency taken off the front, then its tail: until [`QUIET`] or `tail`
/// frames. `part`: an instrument's notes. The frames to keep of what was written: the source's, and the tail to its last
/// sound.
pub(crate) fn stream(
    from: &mut impl Read,
    to: &mut impl Write,
    tail: u64,
    chain: &mut [Box<dyn Insert>],
    mut part: Option<(Notes, &[NoteEvent])>,
) -> std::io::Result<u64> {
    let mut pos = 0;
    let mut skip = latency(chain);
    let mut bytes = vec![0u8; BLOCK * FRAME];
    let mut buf = vec![0f32; 2 * BLOCK];
    let (mut length, mut ended) = (0u64, false);
    // frames written, and those up to the last sound
    let (mut wrote, mut loud) = (0u64, 0u64);
    // the tail's level in each of the last windows, and the one under way: its sum of squares and frames
    let (mut levels, mut sum, mut frames) = ([f64::MAX; STEADY], 0.0f64, 0u32);
    loop {
        let mut got = 0;
        while !ended && got < bytes.len() {
            match from.read(&mut bytes[got..])? {
                0 => ended = true,
                n => got += n,
            }
        }
        length += (got / FRAME) as u64;
        if ended && (wrote >= length + tail || wrote >= length.max(loud) + QUIET) {
            return Ok(loud.min(length + tail).max(length));
        }
        let (low, high) = levels.iter().fold((f64::MAX, 0f64), |(a, b), &x| (a.min(x), b.max(x)));
        if high < HISS && high <= low * ALIKE {
            return Ok((wrote - u64::from(frames) - STEADY as u64 * u64::from(WINDOW)).max(length));
        }
        bytes[got / FRAME * FRAME..].fill(0);
        let (l, r) = buf.split_at_mut(BLOCK);
        for ((frame, l), r) in bytes.as_chunks::<FRAME>().0.iter().zip(&mut *l).zip(&mut *r) {
            (*l, *r) = sides(*frame);
        }
        if let Some((notes, events)) = &mut part {
            notes.begin();
            notes.play(0, events, pos, pos, BLOCK, 0); // its latency comes off below, as live reads that far ahead
            pos += BLOCK as u64;
        }
        if let Some(mut block) = Planar::try_new(&mut buf, BLOCK) {
            for insert in &mut *chain {
                insert.process(&mut block);
            }
        }
        let late = skip.min(BLOCK);
        skip -= late;
        let (l, r) = buf.split_at(BLOCK);
        for (l, r) in l[late..].iter().zip(&r[late..]) {
            to.write_all(&l.to_le_bytes())?;
            to.write_all(&r.to_le_bytes())?;
            wrote += 1;
            if l.abs().max(r.abs()) > SILENT {
                loud = wrote;
            }
            if ended && wrote > length {
                sum += f64::from(l * l + r * r) / 2.0;
                frames += 1;
                if frames == WINDOW {
                    levels.rotate_left(1);
                    levels[STEADY - 1] = (sum / f64::from(WINDOW)).sqrt();
                    (sum, frames) = (0.0, 0);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::why;

    #[test]
    fn a_full_disk_is_no_plug_in_crash() {
        assert_eq!(why(Some("Amp won't load".into()), Some(1)), "Amp won't load");
        assert!(why(None, Some(1)).contains("disk full"));
        assert!(why(Some(String::new()), Some(1)).contains("disk full"));
        assert_eq!(why(None, Some(-1_073_740_791)), "a plug-in crashed");
        assert_eq!(why(None, None), "a plug-in crashed");
    }
}
