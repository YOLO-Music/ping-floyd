//! An Export's work, off the UI thread: each job's files decoded once (from the jam cache), mixed, encoded and
//! written, telling the popover how far it got. A track with inserts goes through them first, as you hear it
//! (`pf_engine::Rack`: a process of its own per track, so a plug-in that crashes costs the Export, never the call).
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

use pf_core::jam::export::{Format, Job, MAX, encode, file_name, parts_dry, render, write_new};
use pf_core::jam::files::{cache_file, dry_file};
use pf_core::jam::pass::Played;
use pf_core::jam::pass::uploaded_dry;
use pf_engine::{MAX_TAIL, Rack};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::decode::load;
use super::part;

/// What you hear beside the song itself: your racks, your Dry flips and your solo.
#[derive(Clone, Default)]
pub struct Heard {
    /// The inserts each track plays through (its id as JSON text).
    pub racks: Vec<(String, Rack)>,
    /// The regions playing their dry copy (ids).
    pub dry: Vec<Value>,
    /// Your solo (track ids): the mixdown plays only those.
    pub solo: Vec<Value>,
}

impl Heard {
    /// The tracks of `song` (ids) whose instrument plays their notes.
    pub fn live(&self, song: &Value) -> Vec<Value> {
        let tracks = song["tracks"].as_array().into_iter().flatten().map(|t| &t["id"]);
        let plays = |id: &&Value| {
            let id = id.to_string();
            self.racks.iter().any(|r| r.0 == id && r.1.plays_notes())
        };
        tracks.filter(plays).cloned().collect()
    }
}

/// What an Export was asked to do.
pub struct Ask {
    pub song: Arc<Value>,
    pub jobs: Vec<Job>,
    pub from: u64,
    pub to: u64,
    pub heard: Heard,
    /// The inserts' tails ring on past `to`, up to 10 s (the song); a Cycle is cut at its end.
    pub tail: bool,
    pub format: Format,
    pub normalize: bool,
    /// The jam folder: the cache is under it.
    pub dir: PathBuf,
    /// Set to stop it: nothing more is written.
    pub cancel: Arc<AtomicBool>,
}

/// Where the files go: the save dialog's file (one), or a folder (stems: each a new file there).
pub enum Dest {
    File(PathBuf),
    Folder(PathBuf),
}

/// What the work says as it goes.
#[derive(Debug, Clone, PartialEq)]
pub enum Note {
    Doing(String),
    Done {
        saved: Vec<PathBuf>,
        clipped: bool,
        /// What to say of instruments that never finished loading, or nothing.
        late: String,
    },
    Failed(String),
    /// `cancel` was set. Stems already saved stay.
    Canceled {
        saved: usize,
    },
}

/// Runs the export on its own thread; `tx` hears each step and then `Done` or `Failed`.
pub fn start(ask: Ask, dest: Dest, tx: mpsc::UnboundedSender<Note>) {
    std::thread::spawn(move || {
        let mut saved = Vec::new();
        let end = match work(&ask, &dest, &tx, &mut saved) {
            Ok(Some((clipped, late))) => Note::Done { saved, clipped, late },
            Ok(None) => Note::Canceled { saved: saved.len() },
            // stems already written stay: say so, or a retry leaves "(2)" copies beside them unexplained
            Err(e) if !saved.is_empty() => Note::Failed(format!(
                "Export failed after saving {} of {} stems: {e}",
                saved.len(),
                ask.jobs.len()
            )),
            Err(e) => Note::Failed(format!("Export failed: {e}")),
        };
        let _ = tx.send(end); // the popover closed: nobody to tell
    });
}

/// A folder for the inserts' files (`<jam>/export/<n>`), gone with it. `<n>.lock` beside it is locked meanwhile, so
/// another copy of the app never clears it.
struct Scratch {
    dir: PathBuf,
    _lock: std::fs::File,
    /// Tracks whose instrument never finished loading.
    late: std::cell::RefCell<BTreeSet<String>>,
}

impl Scratch {
    fn new(jam: &Path) -> std::io::Result<Self> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let base = jam.join("export");
        std::fs::create_dir_all(&base)?;
        let dir = base.join(format!("{}-{}", std::process::id(), NEXT.fetch_add(1, Relaxed)));
        let lock = std::fs::File::create(dir.with_extension("lock"))?;
        lock.lock()?;
        std::fs::create_dir_all(&dir)?;
        Ok(Self {
            dir,
            _lock: lock,
            late: std::cell::RefCell::default(),
        })
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        clear(&self.dir);
    }
}

/// The folder and then its lock: one that can't go now (a virus scanner holds a file) keeps it, and goes at the next
/// launch.
fn clear(dir: &Path) {
    let _ = std::fs::remove_dir_all(dir);
    if !dir.exists() {
        let _ = std::fs::remove_file(dir.with_extension("lock"));
    }
}

/// At launch: what an Export left when the app quit under it goes; one that runs in another copy of the app stays.
pub(super) fn clear_scratch(jam: &Path) {
    for f in std::fs::read_dir(jam.join("export")).into_iter().flatten().flatten() {
        let lock = f.path();
        let ours = lock.extension().is_some_and(|e| e == "lock");
        if ours && std::fs::File::open(&lock).is_ok_and(|f| f.try_lock().is_ok()) {
            clear(&lock.with_extension(""));
        }
    }
}

/// The files, each pushed to `saved` once written; whether any clipped and which instruments were late, `None` once
/// canceled.
fn work(
    ask: &Ask,
    dest: &Dest,
    tx: &mpsc::UnboundedSender<Note>,
    saved: &mut Vec<PathBuf>,
) -> anyhow::Result<Option<(bool, String)>> {
    let scratch = Scratch::new(&ask.dir)?;
    let mut clipped = false;
    let n = ask.jobs.len();
    for (k, job) in ask.jobs.iter().enumerate() {
        let of = if n > 1 {
            format!(" stem {} of {n}", k + 1)
        } else {
            String::new()
        };
        let say = |t: String| {
            let _ = tx.send(Note::Doing(format!("Exporting{of}: {t}")));
        };
        say("mixing…".into());
        let Some(channels) = mix(ask, job, &scratch, &say)? else {
            return Ok(None);
        };
        say("saving the file…".into());
        let mut pc = None;
        let (bytes, c) = encode(channels, ask.format, ask.normalize, &mut |f| {
            let now = (f * 10.0).floor() as u32 * 10; // every 10%
            if pc != Some(now) {
                pc = Some(now);
                say(format!("encoding MP3… {now}%"));
            }
        })?;
        if ask.cancel.load(Relaxed) {
            return Ok(None);
        }
        clipped |= c;
        saved.push(write(dest, &job.name, ask.format.ext(), &bytes)?);
    }
    let late: Vec<_> = scratch.late.take().into_iter().collect();
    Ok(Some((clipped, late_text(&late))))
}

/// One job's sound, a track at a time into the sum, so a long song's tracks are never all in memory; `None` once
/// canceled.
fn mix(ask: &Ask, job: &Job, scratch: &Scratch, say: &dyn Fn(String)) -> anyhow::Result<Option<[Vec<f32>; 2]>> {
    // a group's mix-down is its tracks as they're heard, your solo aside
    let (only, solo) = if job.group {
        (None, &[][..])
    } else {
        (job.only.as_ref(), &ask.heard.solo[..])
    };
    let live = ask.heard.live(&ask.song);
    let mut parts = parts_dry(&ask.song, only, solo, (&ask.heard.dry, &live), ask.from, ask.to);
    let groups = ask.song["groups"].as_array().map_or(&[][..], Vec::as_slice);
    let id_of = |i: usize| &ask.song["tracks"][i]["id"];
    let holds = |g: &Value, i: usize| g["tracks"].as_array().is_some_and(|t| t.contains(id_of(i)));
    if job.group {
        parts.retain(|p| {
            groups
                .iter()
                .any(|g| Some(&g["id"]) == job.only.as_ref() && holds(g, p.0))
        });
    }
    // the groups with a rack of yours: their tracks are summed apart and go through it, as live. A track's own stem
    // goes through its own rack only.
    let racked: Vec<(&Value, &Rack)> = (groups.iter())
        .filter(|_| job.only.is_none() || job.group)
        .filter_map(|g| {
            let key = format!("group{}", g["id"]);
            Some((g, &ask.heard.racks.iter().find(|r| r.0 == key)?.1))
        })
        .collect();
    let stored = uploaded_dry(&ask.song);
    for piece in parts.iter_mut().flat_map(|(_, v)| v) {
        // flipped to Dry: its dry copy, where this computer has one, else the uploaded one once downloaded (#476),
        // else the take as it plays
        let Some(key) = &piece.dry_take else { continue };
        if dry_file(&ask.dir, key, "flac").is_some_and(|f| f.exists()) {
            piece.blob = format!("{DRY}{key}");
        } else if let Some((_, f)) = stored.iter().find(|s| s.0 == *key)
            && cache_file(&ask.dir, &f.blob, f.ext.as_deref().unwrap_or("flac")).is_some_and(|p| p.exists())
        {
            piece.blob.clone_from(&f.blob);
            piece.ext.clone_from(&f.ext);
        }
    }
    let mut audio: Audio = HashMap::new();
    let mut sum: Option<[Vec<f32>; 2]> = None;
    let mut buses: Vec<Option<[Vec<f32>; 2]>> = vec![None; racked.len()];
    let mut parts = parts.into_iter();
    while let Some((i, pieces)) = parts.next() {
        let Some(got) = track(ask, i, pieces, parts.as_slice(), &mut audio, scratch, say)? else {
            return Ok(None);
        };
        let group = racked.iter().position(|(g, _)| holds(g, i));
        add(group.map_or(&mut sum, |g| &mut buses[g]), got);
    }
    for ((g, rack), bus) in racked.iter().zip(buses) {
        let Some(bus) = bus else { continue };
        let name = g["name"].as_str().unwrap_or("a group");
        let Some(wet) = through(ask, rack, name, bus, scratch, say)? else {
            return Ok(None);
        };
        add(&mut sum, wet);
    }
    Ok(Some(match sum {
        Some(s) => s,
        None => render(&ask.song, &[], ask.from, ask.to, |_| None)?, // all muted: silence
    }))
}

/// `got` onto `sum`, the longer of the two kept (a tail).
fn add(sum: &mut Option<[Vec<f32>; 2]>, got: [Vec<f32>; 2]) {
    let Some(sum) = sum else {
        *sum = Some(got);
        return;
    };
    for (sum, got) in sum.iter_mut().zip(got) {
        sum.resize(sum.len().max(got.len()), 0.0);
        for (s, x) in sum.iter_mut().zip(got) {
            *s += x;
        }
    }
}

/// How long a rack may ring on past the range.
fn tail_of(ask: &Ask) -> u64 {
    if ask.tail {
        MAX_TAIL.min(MAX.saturating_sub(ask.to - ask.from))
    } else {
        0
    }
}

/// `dry` through `name`'s rack, with its tail; `None` once canceled.
fn through(
    ask: &Ask,
    rack: &Rack,
    name: &str,
    dry: [Vec<f32>; 2],
    scratch: &Scratch,
    say: &dyn Fn(String),
) -> anyhow::Result<Option<[Vec<f32>; 2]>> {
    say(format!("{name}'s effects…"));
    let tail = tail_of(ask);
    (rack.render(dry, tail, &scratch.dir, &ask.cancel)).map_err(|e| anyhow::anyhow!("{name}'s effects: {e}"))
}

/// A blob that is a take's dry copy, by its key.
const DRY: &str = "dry/";

/// Decoded files, by blob.
type Audio = HashMap<String, Vec<Vec<f32>>>;

/// Track `i` as it sounds in the mix, through its inserts, at its volume and pan; `None` once canceled. `audio` keeps
/// only the files the tracks in `later` play too.
fn track(
    ask: &Ask,
    i: usize,
    pieces: Vec<Played>,
    later: &[(usize, Vec<Played>)],
    audio: &mut Audio,
    scratch: &Scratch,
    say: &dyn Fn(String),
) -> anyhow::Result<Option<[Vec<f32>; 2]>> {
    let track = &ask.song["tracks"][i];
    let id = track["id"].to_string();
    let rack = ask.heard.racks.iter().find(|r| r.0 == id).map(|r| &r.1);
    let live = rack.is_some_and(Rack::plays_notes);
    // an instrument plays the notes, whatever is bounced
    let pieces = if live { Vec::new() } else { pieces };
    for piece in &pieces {
        if ask.cancel.load(Relaxed) {
            return Ok(None);
        }
        if !audio.contains_key(&piece.blob) {
            let file = match piece.blob.strip_prefix(DRY) {
                Some(key) => dry_file(&ask.dir, key, "flac"),
                None => cache_file(&ask.dir, &piece.blob, piece.ext.as_deref().unwrap_or("flac")),
            }
            .ok_or_else(|| anyhow::anyhow!("a take has a bad name"))?;
            let a = load(&file).map_err(|e| anyhow::anyhow!("a take couldn't load ({e})"))?;
            audio.insert(piece.blob.clone(), a);
        }
    }
    // through inserts: the track alone into them, before its volume and pan, as the engine plays it
    let mut alone = track.clone();
    if rack.is_some() {
        (alone["gain"], alone["pan"]) = (json!(1), json!(0));
    }
    let alone = json!({ "tracks": [alone] });
    let out = render(&alone, &[(0, pieces)], ask.from, ask.to, |x| {
        audio.get(&x.blob).map(Vec::as_slice)
    })?;
    audio.retain(|blob, _| later.iter().flat_map(|(_, v)| v).any(|p| p.blob == *blob));
    let Some(rack) = rack else {
        return Ok(Some(out));
    };
    let name = track["name"].as_str().unwrap_or("a track");
    let what = if live { "instrument" } else { "effects" };
    say(format!("{name}'s {what}…"));
    let tail = tail_of(ask);
    let wet = if live {
        let mut notes = part::of_track(track, part::bpm(&ask.song));
        // as playback from there: a note already under way isn't started
        notes.retain(|n| n.start >= ask.from as f64);
        for n in &mut notes {
            n.start -= ask.from as f64;
        }
        let got = rack.render_notes(notes, ask.to - ask.from, tail, &scratch.dir, &ask.cancel);
        got.map(|g| {
            g.map(|(wet, late)| {
                if late {
                    scratch.late.borrow_mut().insert(name.to_owned());
                }
                wet
            })
        })
    } else {
        rack.render(out, tail, &scratch.dir, &ask.cancel)
    };
    let wet = wet.map_err(|e| anyhow::anyhow!("{name}'s {what}: {e}"))?;
    let Some(wet) = wet else { return Ok(None) };
    let mut after = track.clone();
    after["stereo"] = json!(true); // what the inserts gave
    let length = wet[0].len() as u64;
    let piece = Played {
        blob: String::new(),
        ext: None,
        start: ask.from as f64,
        at: 0.0,
        length: length as f64,
        gain: 1.0,
        fade_in: 0.0,
        fade_out: 0.0,
        dry_take: None,
    };
    let after = json!({ "tracks": [after] });
    Ok(Some(render(
        &after,
        &[(0, vec![piece])],
        ask.from,
        ask.from + length,
        |_| Some(&wet),
    )?))
}

/// The save dialog's file replaces what's there (it asked) only once whole; a stem never replaces a file.
fn write(dest: &Dest, name: &str, ext: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
    match dest {
        Dest::File(f) => replace(f, ext, |part| std::fs::write(part, bytes)),
        Dest::Folder(d) => write_new(d, &file_name(name), ext, bytes),
    }
}

/// Writes `file` through `<file>.part` (`write` makes it), renamed over `file` only once whole: a full disk never
/// loses the file it was replacing. A name typed without `.<ext>` (Windows' dialog doesn't add it) gets it, never
/// over a file the dialog didn't ask about. The path written.
pub fn replace(file: &Path, ext: &str, write: impl FnOnce(&Path) -> std::io::Result<()>) -> std::io::Result<PathBuf> {
    let typed = file.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext));
    let file = if typed {
        file.to_owned()
    } else {
        let base = file.file_name().map_or_default(|n| n.to_string_lossy().into_owned());
        let dir = file.parent().unwrap_or(Path::new("."));
        let new = write_new(dir, &base, ext, &[])?; // claims a free name
        let _ = std::fs::remove_file(&new);
        new
    };
    let part = file.with_extension(format!("{ext}.part"));
    if let Err(e) = write(&part).and_then(|()| std::fs::rename(&part, &file)) {
        let _ = std::fs::remove_file(&part); // ours, cut short
        return Err(e);
    }
    Ok(file)
}

/// The status line once it's done (today's words).
pub fn done_text(saved: &[PathBuf], clipped: bool, late: &str) -> String {
    let what = match saved {
        [one] => format!(
            "“{}”",
            one.file_name().map_or_default(|n| n.to_string_lossy().into_owned())
        ),
        many => format!("{} stems", many.len()),
    };
    format!(
        "{}{late}Saved {what}.",
        if clipped {
            "Export clipped: turn tracks down. "
        } else {
            ""
        }
    )
}

/// What to say of `tracks`, whose instruments never finished loading; nothing for none.
fn late_text(tracks: &[String]) -> String {
    if tracks.is_empty() {
        return String::new();
    }
    format!(
        "Still loading its sounds after a minute: {}. Listen for missing notes. ",
        tracks.join(", ")
    )
}

/// The default folder for the save dialog: Downloads.
pub fn downloads() -> PathBuf {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).unwrap_or_default();
    Path::new(&home).join("Downloads")
}

#[cfg(test)]
mod instrument_tests;

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use pf_core::jam::export::jobs;
    use pf_files::{Depth, wav_bytes};
    use serde_json::json;

    #[test]
    fn exports_stems_from_the_cache_into_a_folder() {
        let dir = std::env::temp_dir().join(format!("pf-export-run-{}", std::process::id()));
        let out = dir.join("out");
        std::fs::create_dir_all(dir.join("cache")).unwrap();
        std::fs::create_dir_all(&out).unwrap();
        let x: Vec<f32> = (0..4800).map(|i| (i as f32 * 0.01).sin()).collect();
        std::fs::write(
            dir.join("cache/b1.wav"),
            wav_bytes(&[x], Depth::Int24, 48_000, &mut || 0.0).unwrap(),
        )
        .unwrap();
        let song = Arc::new(json!({ "name": "Tune", "tracks": [
            { "id": 1, "name": "A", "gain": 2, "pan": 0, "stereo": true, "clips": [{ "id": 1, "blob": "b1", "ext": "wav", "start": 0, "length": 4800 }] },
            { "id": 2, "name": "B/C", "gain": 1, "pan": 0, "stereo": false, "clips": [{ "id": 2, "blob": "b1", "ext": "wav", "start": 2400, "length": 4800 }] }
        ]}));
        let ask = Ask {
            jobs: jobs(&song, true, 0, 7200, &[]).unwrap(),
            song,
            from: 0,
            to: 7200,
            heard: Heard::default(),
            tail: true,
            format: Format::Wav16,
            normalize: false,
            dir: dir.clone(),
            cancel: Arc::default(),
        };
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut saved = Vec::new();
        let (clipped, _) = work(&ask, &Dest::Folder(out.clone()), &tx, &mut saved)
            .unwrap()
            .unwrap();
        assert!(clipped, "a gain of 2 on a full-scale sine clips");
        let names: Vec<_> = saved
            .iter()
            .map(|f| f.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["Tune - A.wav", "Tune - B_C.wav"]);
        assert_eq!(std::fs::read(&saved[1]).unwrap().len(), 44 + 7200 * 2 * 2);
        assert_eq!(
            rx.try_recv().unwrap(),
            Note::Doing("Exporting stem 1 of 2: mixing…".into())
        );
        assert_eq!(
            done_text(&saved, clipped, &late_text(&["Drums".into()])),
            "Export clipped: turn tracks down. Still loading its sounds after a minute: Drums. Listen for missing notes. Saved 2 stems."
        );
        assert_eq!(done_text(&saved[..1], false, ""), "Saved “Tune - A.wav”.");

        // canceled: nothing more is written
        ask.cancel.store(true, Relaxed);
        let got = work(&ask, &Dest::Folder(out.clone()), &tx, &mut Vec::new()).unwrap();
        assert_eq!((got, std::fs::read_dir(&out).unwrap().count()), (None, 2));
        ask.cancel.store(false, Relaxed);

        // a take not in the cache says so
        std::fs::remove_file(dir.join("cache/b1.wav")).unwrap();
        assert!(work(&ask, &Dest::Folder(out.clone()), &tx, &mut Vec::new()).is_err());

        // the save dialog's file: replaced only once whole, its extension added when typed without one
        let f = out.join("Mine.wav");
        std::fs::write(&f, b"old").unwrap();
        assert!(replace(&f, "wav", |_| Err(std::io::Error::other("disk full"))).is_err());
        assert_eq!(std::fs::read(&f).unwrap(), b"old", "the old file is still there");
        assert_eq!(replace(&f, "wav", |p| std::fs::write(p, b"new")).unwrap(), f);
        assert_eq!(std::fs::read(&f).unwrap(), b"new");
        let typed = replace(&out.join("Mine"), "wav", |p| std::fs::write(p, b"x")).unwrap();
        assert_eq!(
            typed.file_name().unwrap(),
            "Mine (2).wav",
            "never over a file the dialog didn't ask about"
        );
        assert_eq!(std::fs::read_dir(&out).unwrap().count(), 4, "no .part left");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_quit_exports_folder_goes_at_launch_but_never_one_in_use() {
        let jam = std::env::temp_dir().join(format!("pf-export-scratch-{}", std::process::id()));
        let left = jam.join("export/1-0");
        std::fs::create_dir_all(&left).unwrap();
        std::fs::write(left.join("rack-in.f32"), b"x").unwrap();
        std::fs::write(left.with_extension("lock"), b"").unwrap();
        let running = Scratch::new(&jam).unwrap();
        clear_scratch(&jam);
        assert!(!left.exists() && !left.with_extension("lock").exists());
        assert!(running.dir.exists(), "another copy's");
        // a file in it held open: the folder stays, and its lock, so the next launch clears it
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let mut open = std::fs::OpenOptions::new();
            let scanner = (open
                .write(true)
                .create(true)
                .share_mode(0)
                .open(running.dir.join("held")))
            .unwrap();
            let dir = running.dir.clone();
            drop(running);
            assert!(dir.exists() && dir.with_extension("lock").exists());
            drop(scanner);
            clear_scratch(&jam);
        }
        #[cfg(not(windows))]
        drop(running);
        assert_eq!(std::fs::read_dir(jam.join("export")).unwrap().count(), 0);
        clear_scratch(&jam.join("none"));
        std::fs::remove_dir_all(&jam).unwrap();
    }

    /// For measuring an Export's memory (#1377's review): 12 stereo tracks of 5 minutes, each with an insert.
    #[test]
    #[ignore = "minutes long: run it alone and watch the process's peak memory"]
    fn twelve_tracks_of_five_minutes_with_inserts() {
        use pf_engine::{Client, Config, InputSpec, InsertSpec, MixSpec, Request, SlotSpec, StripSpec};
        let dir = std::env::temp_dir().join(format!("pf-export-memory-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("cache")).unwrap();
        let n = 48_000 * 300;
        {
            let side: Vec<f32> = (0..n).map(|i| (i as f32 * 0.03).sin() * 0.05).collect();
            let wav = wav_bytes(&[side.clone(), side], Depth::Int16, 48_000, &mut || 0.0).unwrap();
            for k in 0..12 {
                std::fs::write(dir.join(format!("cache/b{k}.wav")), &wav).unwrap();
            }
        }
        let (engine, _notices) = Client::start(Config {
            exe: crate::views::harness::engine_exe(),
            state_dir: dir.join("engine"),
            args: vec!["--test-inserts".into()],
        })
        .unwrap();
        let strip = StripSpec {
            id: 0,
            input: InputSpec::Mono(0),
            mix: MixSpec::default(),
            slots: vec![Some(SlotSpec {
                uid: "echo".into(),
                name: "echo".into(),
                insert: InsertSpec::Vst3 {
                    bundle: "pf-engine:test".into(),
                    class: "echo".into(),
                    component: Vec::new(),
                    controller: Vec::new(),
                    instrument: false,
                },
                bypass: false,
            })],
            instrument: false,
            gate: None,
        };
        engine.send(&Request::Strips { strips: vec![strip] });
        let rack = engine.jam().rack(0).unwrap();
        let tracks: Vec<Value> = (0..12)
            .map(|k| {
                json!({ "id": k, "name": format!("T{k}"), "gain": 1, "pan": 0, "stereo": true, "clips": [
                    { "id": 100 + k, "blob": format!("b{k}"), "ext": "wav", "start": 0, "length": n }] })
            })
            .collect();
        let song = Arc::new(json!({ "name": "Long", "tracks": tracks }));
        for stems in [false, true] {
            let ask = Ask {
                jobs: jobs(&song, stems, 0, n as u64, &[]).unwrap(),
                song: song.clone(),
                from: 0,
                to: n as u64,
                heard: Heard {
                    racks: (0..12).map(|k| (k.to_string(), rack.clone())).collect(),
                    ..Heard::default()
                },
                tail: true,
                format: Format::Flac,
                normalize: false,
                dir: dir.clone(),
                cancel: Arc::default(),
            };
            if stems != std::env::var_os("PF_STEMS").is_some() {
                continue;
            }
            let (tx, _rx) = mpsc::unbounded_channel();
            let mut saved = Vec::new();
            work(&ask, &Dest::Folder(dir.clone()), &tx, &mut saved)
                .unwrap()
                .unwrap();
            let sizes: Vec<_> = saved.iter().map(|f| std::fs::metadata(f).unwrap().len()).collect();
            assert!(sizes.iter().all(|s| *s > 0));
        }
        drop(engine);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #1346: an Export sounds as you hear the song: a track's inserts (its volume and pan after them) and Dry flips.
    #[test]
    #[allow(clippy::too_many_lines)] // one engine, one song, each way to export it
    fn a_track_goes_through_its_inserts_with_their_tail_and_a_cycle_ends_on_time() {
        use pf_engine::{Client, Config, InputSpec, InsertSpec, MixSpec, Request, SlotSpec, StripSpec};
        let dir = std::env::temp_dir().join(format!("pf-export-rack-{}", std::process::id()));
        let out = dir.join("out");
        for d in ["cache", "dry", "out"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        let level = |x: f32| [vec![x; 4_800]];
        let wav = wav_bytes(&level(0.5), Depth::Int24, 48_000, &mut || 0.0).unwrap();
        std::fs::write(dir.join("cache/b1.wav"), wav).unwrap();
        let dry = pf_files::flac_bytes(&level(0.25), 48_000).unwrap();
        std::fs::write(dir.join("dry/k1.flac"), dry).unwrap();
        let (engine, _notices) = Client::start(Config {
            exe: crate::views::harness::engine_exe(),
            state_dir: dir.join("engine"),
            args: vec!["--test-inserts".into()],
        })
        .unwrap();
        let strip = |class: &str| StripSpec {
            id: 0,
            input: InputSpec::Mono(0),
            mix: MixSpec::default(),
            slots: vec![Some(SlotSpec {
                uid: class.into(),
                name: class.into(),
                insert: InsertSpec::Vst3 {
                    bundle: "pf-engine:test".into(),
                    class: class.into(),
                    component: Vec::new(),
                    controller: Vec::new(),
                    instrument: false,
                },
                bypass: false,
            })],
            instrument: false,
            gate: None,
        };
        engine.send(&Request::Strips {
            strips: vec![strip("echo"), strip("abort")],
        });
        let rack = |k: usize| engine.jam().rack(k).unwrap();
        let song = Arc::new(json!({ "name": "Tune", "tracks": [
            { "id": 1, "name": "Echo", "gain": 0.5, "pan": -1, "stereo": false, "clips": [
                { "id": 7, "blob": "b1", "ext": "wav", "start": 0, "length": 4800, "dry": { "key": "k1" } }] },
            { "id": 2, "name": "Plain", "gain": 1, "pan": 0, "stereo": false, "clips": [
                { "id": 8, "blob": "b1", "ext": "wav", "start": 0, "length": 4800 }] }
        ]}));
        let export = |heard: Heard, tail: bool| {
            let ask = Ask {
                jobs: jobs(&song, false, 0, 4800, &[]).unwrap(),
                song: song.clone(),
                from: 0,
                to: 4800,
                heard,
                tail,
                format: Format::Flac,
                normalize: false,
                dir: dir.clone(),
                cancel: Arc::default(),
            };
            let (tx, _rx) = mpsc::unbounded_channel();
            let mut saved = Vec::new();
            work(&ask, &Dest::Folder(out.clone()), &tx, &mut saved).map(|_| load(&saved[0]).unwrap())
        };
        let near = |got: f32, want: f32| assert!((got - want).abs() < 1e-3, "{got} for {want}");
        let echo = |dry: Vec<Value>| Heard {
            racks: vec![("1".into(), rack(0))],
            dry,
            solo: vec![],
        };

        let song_out = export(echo(vec![]), true).unwrap();
        assert_eq!(song_out[0].len(), 9_600, "the echo rings past the song");
        near(song_out[0][100], 0.75); // the echo track at half, all left, over the plain one
        near(song_out[1][100], 0.5);
        near(song_out[0][9_000], 0.125);
        near(song_out[1][9_000], 0.0);
        assert_eq!(
            export(echo(vec![]), false).unwrap()[0].len(),
            4_800,
            "a Cycle is cut at its end"
        );
        near(export(echo(vec![json!(7)]), false).unwrap()[0][100], 0.625); // its dry copy

        let solo = Heard {
            solo: vec![json!(2)],
            ..echo(vec![])
        };
        near(export(solo, true).unwrap()[0][100], 0.5); // only the plain one

        // both in a group whose rack echoes: the sum goes through it once, as live
        let mut grouped = (*song).clone();
        grouped["groups"] = json!([{ "id": 9, "name": "Both", "tracks": [1, 2] }]);
        let ask = |stems: bool, racks| Ask {
            jobs: jobs(&grouped, stems, 0, 4800, &[]).unwrap(),
            song: Arc::new(grouped.clone()),
            from: 0,
            to: 4800,
            heard: Heard {
                racks,
                ..Heard::default()
            },
            tail: true,
            format: Format::Flac,
            normalize: false,
            dir: dir.clone(),
            cancel: Arc::default(),
        };
        let saved = |ask: Ask| {
            let (tx, _rx) = mpsc::unbounded_channel();
            let mut saved = Vec::new();
            work(&ask, &Dest::Folder(out.clone()), &tx, &mut saved).unwrap();
            saved
        };
        let dry = load(&saved(ask(false, vec![]))[0]).unwrap();
        let wet = load(&saved(ask(false, vec![("group9".into(), rack(0))]))[0]).unwrap();
        assert_eq!((dry[0].len(), wet[0].len()), (4_800, 9_600));
        for side in 0..2 {
            near(wet[side][100], dry[side][100]);
            near(wet[side][4_900], dry[side][100] * 0.5); // the test echo, of the two together
        }
        // stems: a file per track, without the group's rack, and the group's mix-down through it
        let files = saved(ask(true, vec![("group9".into(), rack(0))]));
        assert_eq!(files.len(), 3);
        assert!(files[2].to_string_lossy().contains("Tune - Both"), "{files:?}");
        assert_eq!(load(&files[0]).unwrap()[0].len(), 4_800);
        assert_eq!(load(&files[2]).unwrap(), wet);

        let crash = Heard {
            racks: vec![("1".into(), rack(1))],
            ..Heard::default()
        };
        assert_eq!(
            export(crash, true).unwrap_err().to_string(),
            "Echo's effects: a plug-in crashed"
        );
        drop(engine);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
