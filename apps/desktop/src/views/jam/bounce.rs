//! MIDI auto bounce (#1134, today's rows 279-283): 1.5 s after an edit (or when a song opens with regions of ours
//! never bounced), each of our MIDI regions renders off the UI thread, with pf-core's synth or its track's plug-in, into
//! `bounces/` and goes up as the region's bounce, so everyone hears it.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

use gpui::Context;
use pf_core::jam::files::bounce_dir;
use pf_core::jam::pass::{BounceJob, bounce_job};
use pf_core::jam::state::JamCmd;
use pf_core::jam::synth;
use pf_engine::Rack;

use serde_json::Value;

use super::JamView;
use super::instrument::{HEARD, Here};
use super::mix::in_time;
use crate::jam_export::part;

/// How long after the last edit a region bounces.
const WAIT: Duration = Duration::from_millis(1_500);

/// One job for the render thread: its song, the folder it renders into, the job, its plug-in.
type Job = (String, PathBuf, BounceJob, Option<Rack>);

/// Regions waiting for their bounce, and the newest wait's number (an older wait finds it moved on).
#[derive(Default)]
pub(super) struct Bounces {
    pub(super) due: Vec<BounceJob>,
    wait: u64,
    /// The one renderer thread's queue: bounces go up in the order they were asked for.
    worker: Option<std::sync::mpsc::Sender<Job>>,
    /// How often its plug-in's sound had changed (`JamStripVm::turns`) at each region's last bounce.
    pub(super) made: std::collections::HashMap<String, u32>,
    /// Regions whose last bounce failed (Retry), and those rendering now.
    pub(super) failed: Vec<Value>,
    pub(super) running: Vec<Value>,
    /// Regions whose plug-in never finished loading for their last bounce.
    late: Vec<Value>,
}

impl JamView {
    /// `jobs` bounce once no edit came for [`WAIT`]; a region's newer job replaces its older one.
    pub(super) fn bounce_later(&mut self, jobs: Vec<BounceJob>, cx: &mut Context<Self>) {
        for j in jobs {
            self.bounces.due.retain(|d| d.clip != j.clip);
            self.bounces.due.push(j);
        }
        self.bounces.wait += 1;
        let wait = self.bounces.wait;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(WAIT).await;
            let _ = this.update(cx, |s, cx| {
                if s.bounces.wait == wait {
                    s.bounce_now(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Bounce now and Retry: region `clip`'s bounce, whoever's it is, at once.
    pub(super) fn bounce_region(&mut self, clip: &Value, cx: &mut Context<Self>) {
        if self.saving() {
            return cx.notify();
        }
        let Some(job) = self.src.as_ref().and_then(|s| bounce_job(s, clip)) else {
            return;
        };
        self.bounces.due.retain(|d| d.clip != job.clip);
        self.bounces.due.push(job);
        self.bounce_now(cx);
        cx.notify();
    }

    fn bounce_now(&mut self, cx: &mut Context<Self>) {
        let Some(dir) = self.dir.clone() else { return }; // they wait for a folder
        if self.bounces.due.is_empty() {
            return;
        }
        // a plug-in's regions wait until it runs here
        let mut jobs = Vec::new();
        for job in std::mem::take(&mut self.bounces.due) {
            if job.kind != "plugin" {
                jobs.push((job, None));
            } else if let Some((rack, turns)) = self.bouncer(&job.track) {
                self.bounces.made.insert(job.clip.to_string(), turns);
                jobs.push((job, Some(rack)));
            } else {
                self.bounces.due.push(job);
            }
        }
        if jobs.is_empty() {
            return;
        }
        self.status = Some(format!("Bouncing {} MIDI region(s)…", jobs.len()));
        let worker = self.bounces.worker.get_or_insert_with(|| {
            // each job with its song: a result for a song no longer open is dropped (clip ids are per song)
            let (tx, rx) = std::sync::mpsc::channel::<Job>();
            let (done_tx, mut done) = tokio::sync::mpsc::unbounded_channel();
            std::thread::spawn(move || {
                for (song, folder, job, rack) in rx {
                    let got = render(&folder, &job, rack.as_ref());
                    let clip = job.clip.clone();
                    match got {
                        Ok((path, end, late)) => {
                            let _ = done_tx.send((song, clip, Ok((path, job, end, late))));
                        }
                        Err(e) => {
                            tracing::warn!("jam: bounce of {} failed: {e}", job.name);
                            let e = format!("Couldn't bounce {}: {e}", job.name);
                            let _ = done_tx.send((song, clip, Err(e)));
                        }
                    }
                }
            });
            cx.spawn(async move |this, cx| {
                while let Some((song, clip, err)) = done.recv().await {
                    let gone = this.update(cx, |s, cx| {
                        // the core uploads into the open song: a bounce of another's would land on the wrong region
                        if s.player.song() != song {
                            return;
                        }
                        // one entry per job: a region queued twice stays Bouncing until its last ends
                        if let Some(i) = s.bounces.running.iter().position(|c| *c == clip) {
                            s.bounces.running.remove(i);
                        }
                        s.bounces.failed.retain(|c| *c != clip);
                        s.bounces.late.retain(|c| *c != clip);
                        if let Err(e) = err {
                            s.bounces.failed.push(clip);
                            s.status = Some(e);
                            cx.notify();
                            return;
                        }
                        if let Ok((path, job, end, late)) = err {
                            if late {
                                s.status = Some(format!(
                                    "{}'s plug-in was still loading its sounds after a minute: listen for missing notes.",
                                    job.name
                                ));
                                s.bounces.late.push(clip);
                            }
                            s.send(JamCmd::Bounce {
                                path,
                                tail: (end - job.length.max(1.0).floor()).max(0.0),
                                job,
                                end,
                            });
                        }
                        if s.bounces.running.is_empty()
                            && s.status.as_deref().is_some_and(|t| t.starts_with("Bouncing "))
                        {
                            s.status = None; // only our own line
                        }
                        cx.notify();
                    });
                    if gone.is_err() {
                        break;
                    }
                }
            })
            .detach();
            tx
        });
        let song = self.player.song().to_owned();
        let folder = bounce_dir(&dir, &self.vm.room, &song);
        for (job, rack) in jobs {
            self.bounces.running.push(job.clip.clone());
            let _ = worker.send((song.clone(), folder.clone(), job, rack));
        }
    }

    /// The rack that bounces track `id`'s regions, and how often its sound changed so far: the instrument alone, as its
    /// effects are only yours. `None` while it doesn't run here.
    fn bouncer(&self, id: &Value) -> Option<(Rack, u32)> {
        let (_, Here::Plays(k)) = self.instrument(id)? else {
            return None;
        };
        let key = id.to_string();
        let racks = self.player.racks(self.mix.first);
        let rack = racks.iter().find(|r| r.0 == key)?.1.only(true)?;
        Some((rack, self.mix.racks.get(k)?.turns))
    }

    /// Whether region `clip`'s plug-in was set to another sound since its bounce.
    // shortcut: known while the app runs; a hash of the state beside the bounce if people miss it after a restart
    fn sound_changed(&self, clip: &Value, stem: usize) -> bool {
        let made = self.bounces.made.get(&clip.to_string()).copied().unwrap_or(0);
        self.mix.racks.get(stem).is_some_and(|r| r.turns > made)
    }

    /// Whether "Bounce now" would do something for region `c`: a MIDI one not bounced as it now stands, which this
    /// app can play, and not on its way.
    pub(super) fn offers_bounce(&self, c: &super::model::Clip) -> bool {
        let Some(job) = self.src.as_ref().filter(|_| c.midi).and_then(|s| bounce_job(s, &c.id)) else {
            return false;
        };
        let plugin = self.instrument(&job.track);
        let done = c.raw.get("blob").is_some_and(|v| !v.is_null()) && c.raw.get("stale") != Some(&Value::Bool(true));
        let changed = matches!(plugin, Some((_, Here::Plays(k))) if self.sound_changed(&c.id, k));
        plugin.is_none_or(|p| matches!(p.1, Here::Plays(_)))
            && !self.bounces.running.contains(&c.id)
            && (!done || changed || self.bounces.late.contains(&c.id) || self.bounces.failed.contains(&c.id))
    }

    /// A MIDI region's bounce on the region bar: its state (not bounced, out of date, someone else's app to do it,
    /// bouncing, failed) and Bounce now, or Retry after a failure.
    pub(super) fn bounce_state(&self, c: &super::model::Clip, cx: &mut Context<Self>) -> Option<gpui::Div> {
        use gpui::{ParentElement, Styled, div, prelude::*, rgb};
        let job = self
            .src
            .as_ref()
            .filter(|_| c.midi)
            .and_then(|s| bounce_job(s, &c.id))?;
        let plugin = self.instrument(&job.track);
        // no button that does nothing
        let can = plugin.as_ref().is_none_or(|p| matches!(p.1, Here::Plays(_)));
        let changed = matches!(plugin, Some((_, Here::Plays(k))) if self.sound_changed(&c.id, k));
        let me = self.vm.me.as_str();
        let old = c.raw.get("stale").is_some_and(|v| v.as_bool() == Some(true));
        let blob = c.raw.get("blob").is_some_and(|v| !v.is_null());
        let failed = self.bounces.failed.contains(&c.id);
        let running = self.bounces.running.contains(&c.id);
        let state = if running {
            "Bouncing…".to_owned()
        } else if failed {
            "The bounce failed".to_owned()
        } else if blob && !old {
            if changed {
                "Its sound changed since the bounce".to_owned()
            } else if self.bounces.late.contains(&c.id) {
                "Notes may be missing".to_owned()
            } else {
                return None;
            }
        } else if c.by != me && !c.by.is_empty() {
            format!("Waiting for {}'s app to bounce", c.by)
        } else if let Some((name, _)) = plugin.filter(|_| !can) {
            format!("Needs {name} to bounce")
        } else if blob {
            "Out of date".to_owned()
        } else {
            "Not bounced yet".to_owned()
        };
        let clip = c.id.clone();
        let (id, label, tip) = if failed {
            ("jam-bounce-retry", "Retry", "Bounce it again")
        } else {
            ("jam-bounce-now", "Bounce now", "Bounce it here now, whoever's it is")
        };
        Some(
            div()
                .flex()
                .items_center()
                .gap_1()
                .min_w(super::u(0.))
                .child(
                    div()
                        .min_w(super::u(0.))
                        .truncate()
                        .text_size(super::u(11.))
                        .text_color(rgb(crate::palette::pal().muted))
                        .child(state),
                )
                .when(!running && can, |d| {
                    d.child(
                        super::btn(id, label, tip).on_click(cx.listener(move |s, _, _, cx| s.bounce_region(&clip, cx))),
                    )
                }),
        )
    }
}

/// Removes the `*.tmp` folders a render left in `folder` when the app quit in it: those older than an hour, which no
/// render lasts (`in_time`), so never one in use.
pub(super) fn sweep(folder: &Path, now: std::time::SystemTime) {
    for f in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let old = f.metadata().is_ok_and(|m| {
            let age = m.modified().ok().and_then(|t| now.duration_since(t).ok());
            m.is_dir() && age.is_some_and(|a| a > Duration::from_secs(3_600))
        });
        if old && f.path().extension().is_some_and(|e| e == "tmp") {
            let _ = std::fs::remove_dir_all(f.path());
        }
    }
}

/// Tells apart two bounces made within one millisecond.
static MADE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Renders `job` into a new `<track>_<clip>.<version>.<ms>.wav` in `folder` (`bounce_dir`): its path, its length in
/// samples, and whether its plug-in never finished loading. Nothing is written over or deleted: an older one may still
/// wait to upload, which only the core knows.
fn render(folder: &Path, job: &BounceJob, rack: Option<&Rack>) -> Result<(PathBuf, f64, bool), String> {
    if job.length > pf_core::jam::rules::HOUR {
        return Err("a region past an hour isn't bounced".into());
    }
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    // the ids are the room's (numbers or text): each character outside [A-Za-z0-9-] becomes `_`
    let safe = |v: &serde_json::Value| -> String {
        let t = v.as_str().map_or_else(|| v.to_string(), str::to_owned);
        t.chars()
            .take(40)
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' })
            .collect()
    };
    let stem = format!("{}_{}", safe(&job.track), safe(&job.clip));
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let n = MADE.fetch_add(1, Relaxed); // two within one millisecond
    let path = folder.join(format!("{stem}.{}.{ms}-{n}.wav", job.v));
    let length = job.length.max(1.0);
    let (audio, late) = if let Some(rack) = rack {
        let files = folder.join(format!("{stem}.{}.tmp", job.v));
        std::fs::create_dir_all(&files).map_err(|e| e.to_string())?;
        let notes = part::notes(&job.notes, 0.0);
        let got = in_time(|cancel| rack.render_notes(notes, length as u64, pf_engine::MAX_TAIL, &files, cancel));
        let _ = std::fs::remove_dir_all(&files);
        // shortcut: a plug-in louder than full scale clips in its bounce; float files when the room takes them
        let (audio, late) = got?.ok_or("its plug-in took too long")?;
        if !audio.iter().flatten().any(|s| s.abs() > HEARD) {
            return Err("its plug-in made no sound. Open its window and pick a kit or a sound.".into());
        }
        (audio.to_vec(), late)
    } else {
        let frames = (length + synth::TAIL) as usize;
        (vec![synth::render(&job.notes, &job.kind, frames)], false)
    };
    let frames = audio[0].len();
    let bytes = pf_files::wav_bytes(&audio, pf_files::Depth::Int24, 48_000, &mut || 0.0).map_err(|e| e.to_string())?;
    std::fs::write(&path, bytes).map_err(|e| {
        let _ = std::fs::remove_file(&path); // a half-written file
        e.to_string()
    })?;
    Ok((path, frames as f64, late))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_render_cut_by_a_quit_is_swept_later_and_nothing_else() {
        let dir = std::env::temp_dir().join(format!("pf-bounce-sweep-{}", std::process::id()));
        for d in ["rb-0-1.tmp", "kept"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
            std::fs::write(dir.join(d).join("rack-in.f32"), b"raw").unwrap();
        }
        std::fs::write(dir.join("rb-0-1.wav"), b"wav").unwrap();
        let now = std::time::SystemTime::now();
        sweep(&dir, now);
        assert!(dir.join("rb-0-1.tmp").exists(), "it may be rendering");
        sweep(&dir, now + Duration::from_secs(7_200));
        let left = ["rb-0-1.tmp", "kept", "rb-0-1.wav"].map(|f| dir.join(f).exists());
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(left, [false, true, true]);
    }

    #[test]
    fn a_bounce_renders_the_region_and_its_tail_into_a_wav() {
        let dir = std::env::temp_dir().join(format!("pf-bounce-{}", std::process::id()));
        let job = BounceJob {
            track: json!(1),
            clip: json!("c/../1"),
            v: 3.0,
            name: "Bass".into(),
            kind: "bass".into(),
            notes: vec![0.0, 24_000.0, 40.0, 100.0],
            length: 48_000.0,
        };
        let (path, end, _) = render(&dir, &job, None).unwrap();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        assert!(path.parent() == Some(&dir) && name.starts_with("1_c____1.3."), "{name}");
        assert_eq!(end, 48_000.0 + synth::TAIL);
        let audio = pf_files::decode_48k(std::fs::read(&path).unwrap(), Some("wav")).unwrap();
        assert_eq!(audio[0].len(), end as usize);
        assert!(audio[0][..24_000].iter().any(|s| s.abs() > 0.05));
        // ids count from 1 in each song, and a bounce waits in the outbox by its path: none is written over or deleted
        for v in [3.0, 4.0] {
            let (next, ..) = render(&dir, &BounceJob { v, ..job.clone() }, None).unwrap();
            assert!(next != path && next.exists() && path.exists(), "{v}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_plug_ins_bounce_is_stereo_with_its_tail_and_silence_isnt_uploaded() {
        let dir = std::env::temp_dir().join(format!("pf-bounce-synth-{}", std::process::id()));
        let job = BounceJob {
            track: json!(1),
            clip: json!(5),
            v: 1.0,
            name: "Lead".into(),
            kind: "plugin".into(),
            notes: vec![0.0, 24_000.0, 64.0, 100.0],
            length: 48_000.0,
        };
        let (_synth, rack) = crate::views::harness::stand_in(&dir.join("synth"), "synth", true);
        let (path, end, _) = render(&dir, &job, Some(&rack)).unwrap();
        let audio = pf_files::decode_48k(std::fs::read(path).unwrap(), Some("wav")).unwrap();
        assert_eq!((audio.len(), audio[0].len() as f64), (2, end));
        assert!((audio[0][0] - 0.5).abs() < 1e-3 && (audio[1][24_000] - 0.5).abs() < 1e-3);
        let (_kit, silent) = crate::views::harness::stand_in(&dir.join("kit"), "kit", true);
        let why = render(&dir, &job, Some(&silent)).unwrap_err();
        assert!(why.contains("pick a kit or a sound"), "{why}");
        std::fs::remove_dir_all(&dir).ok();
    }
}
