//! A region dragged out to the desktop, a folder or a DAW (today's `dragGrip`): the grip in a region's tools. The file
//! is made beforehand, 150 ms after the pointer rests on the grip (a rendered region up to 2 minutes; a longer one
//! when the grip is clicked): a MIDI region is a .mid of the notes it plays; a region that plays its whole file untouched is a copy of the cached file, in its own
//! format; any other is rendered alone (its window, gain, fades and comp, at unity and centre) as a WAV 24. Files wait
//! in `<jam>/drag/<id>/` (at most 8, the oldest goes; emptied at launch) and move to `<jam>/dragged/` once dragged out
//! (a DAW may read a dropped file in place: pruned past 30 days at launch, as is `paste/` past 7). Refused during a call with Low latency or app sound.
use std::collections::{HashSet, VecDeque};
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, AppContext, Context, Empty, Entity, EventEmitter, ExternalDragPayload, FileDragPaths, InteractiveElement,
    ParentElement, Role, StatefulInteractiveElement, Styled, div,
};
use pf_core::jam::export::{Format, Job, encode, file_name, parts, plain_clip, region, render};
use pf_core::jam::files::cache_file;
use pf_core::jam::midi_file;
use pf_core::jam::pass::notes_heard;
use serde_json::{Value, json};

use super::decode::load;
use super::run::{self, Ask, Dest, Heard, Note};
use crate::widgets::a11y::focus_ring;

const DOWNLOADING: &str = "the take is still downloading";

/// At most this many files wait to be dragged.
const READY: usize = 8;
/// A rendered region longer than this (2 minutes) is made on a click of the grip, not on hover.
const HOVER_MAX: f64 = 48_000.0 * 120.0;

/// How long a file dragged out stays (a DAW may read it in place), and a pasted region's source (Import reads it
/// until the upload lands, a relaunch included).
const DRAGGED_DAYS: u64 = 30;
const PASTE_DAYS: u64 = 7;

/// Deletes the folders in `base` last touched more than `days` ago (#1118); a missing `base` is nothing to do.
fn prune(base: &Path, days: u64) {
    prune_at(base, days, std::time::SystemTime::now());
}

fn prune_at(base: &Path, days: u64, now: std::time::SystemTime) {
    let Some(old) = now.checked_sub(Duration::from_secs(days * 86_400)) else {
        return;
    };
    for e in std::fs::read_dir(base).into_iter().flatten().flatten() {
        if e.metadata().and_then(|m| m.modified()).is_ok_and(|m| m < old) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// What is dragged out: the song, a track and one of its regions, or (`clip` null) the whole track.
#[derive(Clone)]
pub struct Region {
    /// The open song.
    pub song: Arc<Value>,
    /// The region's track, as the song has it.
    pub track: Value,
    /// The region (a clip), as the song has it; null: the whole track.
    pub clip: Value,
    /// Your racks and Dry flips: a whole track goes through them, as its stem in an Export does.
    pub heard: Heard,
}

impl Region {
    /// One key per song, file name and clip state: an edited region is a new file.
    fn key(&self) -> String {
        let (name, ..) = region(&self.song, &self.track, &self.clip);
        // a whole track is as new as its regions and its level
        let what = if self.clip.is_null() { &self.track } else { &self.clip };
        // the tempo: a track's notes play at it
        let mut key = json!([self.song.get("id"), self.song.get("bpm"), name, what]).to_string();
        if self.clip.is_null() {
            // and as its inserts and Dry flips (a plug-in's state is long: hashed)
            let id = self.track["id"].to_string();
            let mut h = DefaultHasher::new();
            // the bytes as they are: writing a state of several MB out as text on each hover stalls the window
            self.heard.racks.iter().find(|r| r.0 == id).hash(&mut h);
            self.heard.dry.hash(&mut h);
            key += &h.finish().to_string();
        }
        key
    }

    /// Samples of audio the file holds.
    fn length(&self) -> f64 {
        let of = |c: &Value, k: &str| c.get(k).and_then(Value::as_f64).unwrap_or(0.0);
        match self.track.get("clips").and_then(Value::as_array) {
            Some(all) if self.clip.is_null() => {
                all.iter().map(|c| of(c, "start") + of(c, "length")).fold(0.0, f64::max)
            }
            _ => of(&self.clip, "length"),
        }
    }
}

/// A line for the jam room's status line ("Making the file… drag it when ready.").
#[derive(Debug, Clone, PartialEq)]
pub struct DragNote(pub String);

/// The files made for dragging regions out.
pub struct DragOut {
    dir: PathBuf,
    /// Region key and its file, oldest first.
    ready: VecDeque<(String, PathBuf)>,
    making: HashSet<String>,
    /// The grip the pointer rests on: a file is made only if it's still there after 150 ms.
    hover: Option<String>,
}

impl EventEmitter<DragNote> for DragOut {}

impl DragOut {
    /// For the jam folder `dir`: what an earlier run left in `drag/` goes.
    pub fn new(dir: PathBuf) -> Self {
        let _ = std::fs::remove_dir_all(dir.join("drag")); // absent the first time
        super::run::clear_scratch(&dir);
        prune(&dir.join("dragged"), DRAGGED_DAYS);
        prune(&dir.join("paste"), PASTE_DAYS);
        Self {
            dir,
            ready: VecDeque::new(),
            making: HashSet::new(),
            hover: None,
        }
    }

    fn file(&self, key: &str) -> Option<&PathBuf> {
        self.ready.iter().find(|(k, _)| k == key).map(|(_, f)| f)
    }

    /// Makes the region's file on its own thread, unless it's ready or under way. `then`: say "Ready" when done.
    fn prepare(&mut self, r: &Region, then: bool, cx: &mut Context<Self>) {
        let key = r.key();
        if self.file(&key).is_some() || !self.making.insert(key.clone()) {
            return;
        }
        let (dir, r) = (self.dir.clone(), r.clone());
        let (tx, rx) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || {
            let _ = tx.send(make(&dir, &dir.join("drag"), &r).map_err(|e| e.to_string())); // the view went: nobody waits
        });
        cx.spawn(async move |this, cx| {
            let made = rx.await.unwrap_or_else(|_| Err("it stopped unexpectedly".into())); // a panic: never stuck
            this.update(cx, |d, cx| {
                d.making.remove(&key);
                match made {
                    Ok((f, late)) => {
                        d.ready.push_back((key, f));
                        while d.ready.len() > READY {
                            if let Some((_, old)) = d.ready.pop_front() {
                                let _ = std::fs::remove_dir_all(old.parent().unwrap_or(&old));
                            }
                        }
                        if then || !late.is_empty() {
                            cx.emit(DragNote(format!(
                                "{late}Ready: drag it onto your desktop, a folder or your DAW."
                            )));
                        }
                    }
                    Err(e) => cx.emit(DragNote(format!("Couldn't make the file to drag: {e}"))),
                }
            })
            .ok();
        })
        .detach();
    }

    /// The OS takes the drag: the file moves to `dragged/` (kept past a quit) and is no longer offered again.
    fn hand_out(&mut self, key: &str) -> Option<PathBuf> {
        let at = self.ready.iter().position(|(k, _)| k == key)?;
        let (_, file) = self.ready.remove(at)?;
        let (folder, name) = (file.parent()?, file.file_name()?);
        let to = self.dir.join("dragged").join(folder.file_name()?);
        std::fs::create_dir_all(self.dir.join("dragged")).ok()?;
        std::fs::rename(folder, &to).ok()?;
        Some(to.join(name))
    }
}

/// The region's file, and what to say of instruments that never finished loading (or nothing), under `<base>/<id>/` (dragging: `<dir>/drag`; a paste keeps its own), `dir` the jam folder.
pub(crate) fn make(dir: &Path, base: &Path, r: &Region) -> anyhow::Result<(PathBuf, String)> {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let (name, one, from, to) = region(&r.song, &r.track, &r.clip);
    let id = format!(
        "{:x}-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos()),
        N.fetch_add(1, std::sync::atomic::Ordering::Relaxed) // two threads in one clock tick
    );
    let folder = base.join(id);
    std::fs::create_dir_all(&folder)?;
    let blob = r.clip.get("blob").and_then(Value::as_str).unwrap_or("");
    let ext = r.clip.get("ext").and_then(Value::as_str).unwrap_or("flac");
    let whole = r.clip.is_null();
    // a MIDI region: the notes it plays, as a .mid
    if r.clip.get("notes").is_some_and(|n| !n.is_null()) {
        let num = |k: &str| r.song.get(k).and_then(Value::as_f64);
        let bpm = num("bpm").unwrap_or(100.0);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a meter
        let beats = num("beats").map_or(4, |b| b as u32);
        let drums = r.track.pointer("/sound/kind").and_then(Value::as_str) == Some("drums");
        let part = r.track.get("name").and_then(Value::as_str).unwrap_or("");
        let notes = notes_heard(&r.clip, bpm);
        anyhow::ensure!(!notes.is_empty(), "the region has no notes");
        let to = folder.join(format!("{}.mid", file_name(&name)));
        std::fs::write(&to, midi_file::write(part, drums, &notes, bpm, beats))?;
        return Ok((to, String::new()));
    }
    if !whole && plain_clip(&r.clip) {
        let from = cache_file(dir, blob, ext).ok_or_else(|| anyhow::anyhow!("the take has a bad name"))?;
        let to = folder.join(format!("{}.{ext}", file_name(&name)));
        std::fs::copy(&from, &to).map_err(|_| anyhow::anyhow!(DOWNLOADING))?; // a copy: a DAW that edits it leaves the cache alone
        return Ok((to, String::new()));
    }
    // the whole track is its stem, the Export popover's own work: from bar 1 so it lines up in a DAW
    if whole {
        let title = r.song.get("name").and_then(Value::as_str).filter(|s| !s.is_empty());
        let track = r.track.get("name").and_then(Value::as_str).unwrap_or("");
        let name = format!("{} - {track}", title.unwrap_or("Song"));
        let only = r.track.get("id").cloned();
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // samples, whole and positive
        let length = r.length().round() as u64;
        let p = parts(&r.song, only.as_ref(), &[], 0, length);
        let live = only.as_ref().is_some_and(|id| r.heard.live(&r.song).contains(id));
        anyhow::ensure!(live || !p.is_empty(), "there is no audio on the track");
        for piece in p.iter().flat_map(|(_, v)| v) {
            let f = cache_file(dir, &piece.blob, piece.ext.as_deref().unwrap_or("flac"))
                .ok_or_else(|| anyhow::anyhow!("the take has a bad name"))?;
            anyhow::ensure!(f.is_file(), DOWNLOADING);
        }
        let to = folder.join(format!("{}.wav", file_name(&name)));
        let ask = Ask {
            song: r.song.clone(),
            jobs: vec![Job {
                only,
                name,
                group: false,
            }],
            from: 0,
            to: length,
            heard: Heard {
                solo: Vec::new(), // the track dragged, whatever is soloed
                ..r.heard.clone()
            },
            tail: true,
            format: Format::Wav24,
            normalize: false,
            dir: dir.to_owned(),
            cancel: Arc::default(),
        };
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        run::start(ask, Dest::File(to.clone()), tx);
        while let Some(note) = rx.blocking_recv() {
            match note {
                Note::Done { late, .. } => return Ok((to, late)),
                Note::Failed(e) => anyhow::bail!(e),
                Note::Doing(_) | Note::Canceled { .. } => {}
            }
        }
        anyhow::bail!("it stopped unexpectedly");
    }
    let p = parts(&one, None, &[], from, to);
    anyhow::ensure!(!p.is_empty(), "there is no audio on the track");
    let mut audio = std::collections::HashMap::new();
    for piece in p.iter().flat_map(|(_, v)| v) {
        if !audio.contains_key(&piece.blob) {
            let f = cache_file(dir, &piece.blob, piece.ext.as_deref().unwrap_or("flac"))
                .ok_or_else(|| anyhow::anyhow!("the take has a bad name"))?;
            anyhow::ensure!(f.is_file(), DOWNLOADING);
            audio.insert(piece.blob.clone(), load(&f)?);
        }
    }
    let channels = render(&one, &p, from, to, |x| audio.get(&x.blob).map(Vec::as_slice))?;
    let (bytes, _) = encode(channels, Format::Wav24, false, &mut |_| {})?;
    let to = folder.join(format!("{}.wav", file_name(&name)));
    std::fs::write(&to, bytes)?;
    Ok((to, String::new()))
}

/// What the drag carries: nothing, each grip knows its own region.
struct Grip;

/// The grip (⇱) for what `of` names, as a button. Resting on it makes the file; dragging it out of
/// the window hands the file to the OS; a click makes it and says when it's ready. `of` is asked only then (it
/// copies and serializes a whole track). `call_sound`: in a call with a Low latency or app strip, which a drag
/// would pause.
pub fn grip(
    out: &Entity<DragOut>,
    id: impl Into<gpui::ElementId>,
    label: String,
    of: impl Fn(&App) -> Option<Region> + 'static,
    call_sound: bool,
) -> gpui::Stateful<gpui::Div> {
    let of = std::rc::Rc::new(of);
    let (o1, o2, o3) = (out.clone(), out.clone(), out.clone());
    let (r1, r2, r3) = (of.clone(), of.clone(), of);
    focus_ring(div().id(id))
        .role(Role::Button)
        .aria_label(label)
        .px_1()
        .child("⇱")
        .on_hover(move |on, _, cx| {
            let r = if *on { r1(cx) } else { None };
            let key = r.as_ref().map(Region::key);
            o1.update(cx, |d, _| d.hover.clone_from(&key));
            let (Some(r), Some(key)) = (r, key) else { return };
            // a long one is rendered only when asked for
            // a MIDI region is a .mid of its notes: nothing to render, whatever its length
            let midi = r.clip.get("notes").is_some_and(|n| !n.is_null());
            if (r.clip.is_null() || !(midi || plain_clip(&r.clip))) && r.length() > HOVER_MAX {
                return;
            }
            let o = o1.clone();
            cx.spawn(async move |cx| {
                cx.background_executor().timer(Duration::from_millis(150)).await; // not every pointer passing by
                o.update(cx, |d, cx| {
                    if d.hover.as_deref() == Some(key.as_str()) {
                        d.prepare(&r, false, cx);
                    }
                });
            })
            .detach();
        })
        .on_click(move |_, _, cx| {
            let Some(r) = r2(cx) else { return };
            o2.update(cx, |d, cx| {
                if d.file(&r.key()).is_some() {
                    cx.emit(DragNote(
                        "Drag this onto your desktop, a folder or your DAW to get the file.".into(),
                    ));
                } else {
                    cx.emit(DragNote("Making the file… drag it when ready.".into()));
                    d.prepare(&r, true, cx);
                }
            });
        })
        .on_drag(Grip, |_, _, _, cx| cx.new(|_| Empty))
        .external_drag_payload(move |_: &Grip, _, cx| {
            let r = r3(cx)?;
            o3.update(cx, |d, cx| {
                if call_sound {
                    cx.emit(DragNote(
                        "Drag files out after the call (it would pause your sound for friends).".into(),
                    ));
                    return None;
                }
                let Some(f) = d.hand_out(&r.key()) else {
                    cx.emit(DragNote("Making the file… drag it when ready.".into()));
                    d.prepare(&r, true, cx);
                    return None;
                };
                Some(ExternalDragPayload::Files(FileDragPaths::new([(f, false)])))
            })
        })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use pf_files::{Depth, wav_bytes};

    #[test]
    fn a_midi_region_is_a_mid_of_the_notes_it_plays() {
        let dir = std::env::temp_dir().join(format!("pf-drag-mid-{}", std::process::id()));
        let region = Region {
            song: Arc::new(json!({ "id": "s", "name": "Tune", "bpm": 120, "beats": 4 })),
            track: json!({ "id": 1, "name": "Keys", "sound": { "kind": "keys" } }),
            // one beat long (24000 samples at 120 BPM): the note past its end is not played
            clip: json!({ "id": 2, "start": 0, "length": 24_000, "notes": [0, 960, 60, 100, 960, 480, 62, 100] }),
            heard: Heard::default(),
        };
        let f = make(&dir, &dir.join("drag"), &region).unwrap().0;
        assert_eq!(f.file_name().unwrap(), "Tune - Keys - bar 1.mid");
        let got = midi_file::read(&std::fs::read(f).unwrap()).unwrap();
        assert_eq!(got.parts[0].notes, [0.0, 480.0, 60.0, 100.0]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_plain_region_is_a_copy_and_an_edited_one_a_wav_24() {
        let dir = std::env::temp_dir().join(format!("pf-drag-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("cache")).unwrap();
        let x: Vec<f32> = (0..9600).map(|i| (i as f32 * 0.02).sin() * 0.5).collect();
        let wav = wav_bytes(std::slice::from_ref(&x), Depth::Int16, 48_000, &mut || 0.0).unwrap();
        std::fs::write(dir.join("cache/b1.wav"), &wav).unwrap();
        let song = Arc::new(json!({ "id": "s", "name": "Tune", "bpm": 120, "beats": 4 }));
        let track = json!({ "id": 1, "name": "Gtr/Lead", "gain": 0.5, "pan": -1, "stereo": false });
        let plain = Region {
            song: song.clone(),
            track: track.clone(),
            clip: json!({ "id": 1, "blob": "b1", "ext": "wav", "start": 96_000, "length": 9600 }),
            heard: Heard::default(),
        };
        let f = make(&dir, &dir.join("drag"), &plain).unwrap().0;
        assert_eq!(f.file_name().unwrap(), "Tune - Gtr_Lead - bar 2.wav");
        assert_eq!(std::fs::read(&f).unwrap(), wav, "its own file, as is");

        let edited = Region {
            clip: json!({ "id": 1, "blob": "b1", "ext": "wav", "start": 0, "in": 100, "length": 4800, "gain": 0.5 }),
            ..plain
        };
        assert_ne!(
            edited.key(),
            Region {
                song,
                track,
                clip: json!({}),
                heard: Heard::default()
            }
            .key()
        );
        let f = make(&dir, &dir.join("drag"), &edited).unwrap().0;
        let b = std::fs::read(&f).unwrap();
        assert_eq!(b.len(), 44 + 4800 * 2 * 3, "stereo 24-bit, unity and centre");
        assert_eq!(u16::from_le_bytes([b[34], b[35]]), 24);

        let mut d = DragOut::new(dir.clone());
        assert!(!dir.join("drag").exists(), "emptied at launch");
        let f = make(&dir, &dir.join("drag"), &edited).unwrap().0;
        d.ready.push_back(("k".into(), f));
        let out = d.hand_out("k").unwrap();
        assert!(out.starts_with(dir.join("dragged")) && out.exists());
        assert!(d.hand_out("k").is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_whole_track_is_one_wav_from_bar_1_of_only_its_takes() {
        let dir = std::env::temp_dir().join(format!("pf-drag-track-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("cache")).unwrap();
        let x = vec![0.25_f32; 4800];
        let wav = wav_bytes(std::slice::from_ref(&x), Depth::Int16, 48_000, &mut || 0.0).unwrap();
        std::fs::write(dir.join("cache/b1.wav"), &wav).unwrap();
        let clip = |at: u32| json!({ "id": at, "blob": "b1", "ext": "wav", "start": at, "length": 4800 });
        let track = json!({ "id": 1, "name": "Gtr", "clips": [clip(0), clip(9600)] });
        let other = json!({ "id": 2, "name": "Vox", "clips": [clip(48_000)] });
        let song = Arc::new(json!({ "id": "s", "name": "Tune", "bpm": 120, "beats": 4, "tracks": [track, other] }));
        let r = Region {
            song,
            track: track.clone(),
            clip: Value::Null,
            heard: Heard::default(),
        };
        let f = make(&dir, &dir.join("drag"), &r).unwrap().0;
        assert_eq!(f.file_name().unwrap(), "Tune - Gtr.wav");
        assert_eq!(std::fs::read(&f).unwrap().len(), 44 + 14_400 * 2 * 3);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_whole_track_dragged_out_goes_through_its_inserts() {
        use pf_engine::{Client, Config, InputSpec, InsertSpec, MixSpec, Request, SlotSpec, StripSpec};
        let dir = std::env::temp_dir().join(format!("pf-drag-rack-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("cache")).unwrap();
        let wav = wav_bytes(&[vec![0.5_f32; 4800]], Depth::Int24, 48_000, &mut || 0.0).unwrap();
        std::fs::write(dir.join("cache/b1.wav"), wav).unwrap();
        let (engine, _notices) = Client::start(Config {
            exe: crate::views::harness::engine_exe(),
            state_dir: dir.join("engine"),
            args: vec!["--test-inserts".into()],
        })
        .unwrap();
        engine.send(&Request::Strips {
            strips: vec![StripSpec {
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
            }],
        });
        let track = json!({ "id": 1, "name": "Gtr", "clips": [
            { "id": 7, "blob": "b1", "ext": "wav", "start": 0, "length": 4800 }] });
        let mut r = Region {
            song: Arc::new(json!({ "id": "s", "name": "Tune", "tracks": [track.clone()] })),
            track,
            clip: Value::Null,
            heard: Heard::default(),
        };
        let dry_key = r.key();
        r.heard.racks = vec![("1".into(), engine.jam().rack(0).unwrap())];
        assert_ne!(
            r.key(),
            dry_key,
            "a file made without the inserts is not handed out with them"
        );
        let f = make(&dir, &dir.join("drag"), &r).unwrap().0;
        assert!(
            std::fs::metadata(&f).unwrap().len() > 44 + 4800 * 2 * 3,
            "the echo rings on"
        );
        drop(engine);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn folders_past_their_days_are_pruned() {
        let dir = std::env::temp_dir().join(format!("pf-prune-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("paste/a")).unwrap();
        let days = |d: u64| std::time::SystemTime::now() + Duration::from_secs(d * 86_400);
        prune_at(&dir.join("paste"), PASTE_DAYS, days(PASTE_DAYS - 1));
        assert!(dir.join("paste/a").exists(), "still young");
        prune_at(&dir.join("paste"), PASTE_DAYS, days(PASTE_DAYS + 1));
        assert!(!dir.join("paste/a").exists(), "past its days");
        prune(&dir.join("nothing"), 1); // a folder that was never made is fine
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
