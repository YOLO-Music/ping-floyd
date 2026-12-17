//! A region dragged out to the desktop, a folder or a DAW (today's `dragGrip`): the grip in a region's tools. The file
//! is made beforehand, 150 ms after the pointer rests on the grip (a rendered region up to 2 minutes; a longer one
//! when the grip is clicked): a region that plays its whole file untouched is a copy of the cached file, in its own
//! format; any other is rendered alone (its window, gain, fades and comp, at unity and centre) as a WAV 24. Files wait
//! in `<jam>/drag/<id>/` (at most 8, the oldest goes; emptied at launch) and move to `<jam>/dragged/` once dragged out
//! (a DAW may read a dropped file in place: pruned past 30 days at launch, as is `paste/` past 7). Refused during a call with Low latency or app sound.
// shortcut: a MIDI region drags out as a WAV of its bounce, not today's .mid; upgrade with an SMF writer (parity row
// "Drag a MIDI region out as a .mid file").
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AppContext, Context, Empty, Entity, EventEmitter, ExternalDragPayload, FileDragPaths, InteractiveElement,
    ParentElement, Role, StatefulInteractiveElement, Styled, div,
};
use pf_core::jam::export::{Format, encode, file_name, parts, plain_clip, region, render};
use pf_core::jam::files::cache_file;
use serde_json::{Value, json};

use super::decode::load;
use crate::widgets::a11y::focus_ring;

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

/// A region to drag out: the song, its track and the clip.
#[derive(Clone)]
pub struct Region {
    /// The open song.
    pub song: Arc<Value>,
    /// The region's track, as the song has it.
    pub track: Value,
    /// The region (a clip), as the song has it.
    pub clip: Value,
}

impl Region {
    /// One key per song, file name and clip state: an edited region is a new file.
    fn key(&self) -> String {
        let (name, ..) = region(&self.song, &self.track, &self.clip);
        json!([self.song.get("id"), name, self.clip]).to_string()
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
                    Ok(f) => {
                        d.ready.push_back((key, f));
                        while d.ready.len() > READY {
                            if let Some((_, old)) = d.ready.pop_front() {
                                let _ = std::fs::remove_dir_all(old.parent().unwrap_or(&old));
                            }
                        }
                        if then {
                            cx.emit(DragNote(
                                "Ready: drag it onto your desktop, a folder or your DAW.".into(),
                            ));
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

/// The region's file under `<base>/<id>/` (dragging: `<dir>/drag`; a paste keeps its own), `dir` the jam folder.
pub(crate) fn make(dir: &Path, base: &Path, r: &Region) -> anyhow::Result<PathBuf> {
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
    if plain_clip(&r.clip) {
        let from = cache_file(dir, blob, ext).ok_or_else(|| anyhow::anyhow!("the take has a bad name"))?;
        let to = folder.join(format!("{}.{ext}", file_name(&name)));
        std::fs::copy(&from, &to).map_err(|_| anyhow::anyhow!("the take isn't loaded yet"))?; // a copy: a DAW that edits it leaves the cache alone
        return Ok(to);
    }
    let p = parts(&one, None, &[], from, to);
    let mut audio = std::collections::HashMap::new();
    for piece in p.iter().flat_map(|(_, v)| v) {
        if !audio.contains_key(&piece.blob) {
            let f = cache_file(dir, &piece.blob, piece.ext.as_deref().unwrap_or("flac"))
                .ok_or_else(|| anyhow::anyhow!("the take has a bad name"))?;
            audio.insert(piece.blob.clone(), load(&f)?);
        }
    }
    let channels = render(&one, &p, from, to, |x| audio.get(&x.blob).map(Vec::as_slice))?;
    let (bytes, _) = encode(channels, Format::Wav24, false, &mut |_| {})?;
    let to = folder.join(format!("{}.wav", file_name(&name)));
    std::fs::write(&to, bytes)?;
    Ok(to)
}

/// The grip (⇱) for region `r`, as a button a screen reader finds. Resting on it makes the file; dragging it out of
/// the window hands the file to the OS; a click makes it and says when it's ready. `call_sound`: in a call with a Low
/// latency or app strip, which a drag would pause.
pub fn grip(
    out: &Entity<DragOut>,
    id: impl Into<gpui::ElementId>,
    r: Region,
    call_sound: bool,
    by: &str,
) -> gpui::Stateful<gpui::Div> {
    let bar = region(&r.song, &r.track, &r.clip).0;
    let bar = bar.rsplit(" - ").next().unwrap_or_default().to_owned();
    let long = !plain_clip(&r.clip) && r.clip.get("length").and_then(Value::as_f64).unwrap_or(0.0) > HOVER_MAX;
    let key = r.key();
    let (o1, o2, o3) = (out.clone(), out.clone(), out.clone());
    let (r1, r2, r3) = (r.clone(), r.clone(), r);
    focus_ring(div().id(id))
        .role(Role::Button)
        .aria_label(format!("Drag the take by {by} at {bar} out as a file"))
        .px_1()
        .child("⇱")
        .on_hover(move |on, _, cx| {
            let key = r1.key();
            o1.update(cx, |d, _| d.hover = on.then(|| key.clone()));
            if !*on || long {
                return;
            }
            let (o, r) = (o1.clone(), r1.clone());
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
            o2.update(cx, |d, cx| {
                if d.file(&r2.key()).is_some() {
                    cx.emit(DragNote(
                        "Drag this onto your desktop, a folder or your DAW for a file of this region.".into(),
                    ));
                } else {
                    cx.emit(DragNote("Making the file… drag it when ready.".into()));
                    d.prepare(&r2, true, cx);
                }
            });
        })
        .on_drag(key, |_, _, _, cx| cx.new(|_| Empty))
        .external_drag_payload(move |key: &String, _, cx| {
            o3.update(cx, |d, cx| {
                if call_sound {
                    cx.emit(DragNote(
                        "Drag regions out after the call (it would pause your sound for friends).".into(),
                    ));
                    return None;
                }
                let Some(f) = d.hand_out(key) else {
                    cx.emit(DragNote("Making the file… drag it when ready.".into()));
                    d.prepare(&r3, true, cx);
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
        };
        let f = make(&dir, &dir.join("drag"), &plain).unwrap();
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
                clip: json!({})
            }
            .key()
        );
        let f = make(&dir, &dir.join("drag"), &edited).unwrap();
        let b = std::fs::read(&f).unwrap();
        assert_eq!(b.len(), 44 + 4800 * 2 * 3, "stereo 24-bit, unity and centre");
        assert_eq!(u16::from_le_bytes([b[34], b[35]]), 24);

        let mut d = DragOut::new(dir.clone());
        assert!(!dir.join("drag").exists(), "emptied at launch");
        let f = make(&dir, &dir.join("drag"), &edited).unwrap();
        d.ready.push_back(("k".into(), f));
        let out = d.hand_out("k").unwrap();
        assert!(out.starts_with(dir.join("dragged")) && out.exists());
        assert!(d.hand_out("k").is_none());
        std::fs::remove_dir_all(&dir).unwrap();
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
