//! MIDI auto bounce (#1134, today's rows 279-283): 1.5 s after an edit (or when a song opens with regions of ours
//! never bounced), each of our MIDI regions on a built-in sound renders with pf-core's synth off the UI thread into
//! `bounces/` and goes up as the region's bounce, so everyone hears it.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::Context;
use pf_core::Command;
use pf_core::jam::pass::BounceJob;
use pf_core::jam::state::JamCmd;
use pf_core::jam::synth;

use super::JamView;

/// How long after the last edit a region bounces.
const WAIT: Duration = Duration::from_millis(1_500);

/// Regions waiting for their bounce, and the newest wait's number (an older wait finds it moved on).
#[derive(Default)]
pub(super) struct Bounces {
    due: Vec<BounceJob>,
    wait: u64,
    /// The one renderer thread's queue: bounces go up in the order they were asked for.
    worker: Option<std::sync::mpsc::Sender<BounceJob>>,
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
                    s.bounce_now();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn bounce_now(&mut self) {
        let Some(dir) = self.dir.clone() else { return }; // they wait for a folder
        if self.bounces.due.is_empty() {
            return;
        }
        let jobs = std::mem::take(&mut self.bounces.due);
        self.status = Some(format!("Bouncing {} MIDI region(s)…", jobs.len()));
        let commands = self.commands.clone();
        let worker = self.bounces.worker.get_or_insert_with(|| {
            let (tx, rx) = std::sync::mpsc::channel::<BounceJob>();
            std::thread::spawn(move || {
                for job in rx {
                    match render(&dir, &job) {
                        Ok((path, end)) => {
                            let tail = synth::TAIL;
                            let _ = commands.send(Command::Jam(JamCmd::Bounce { path, job, tail, end }));
                        }
                        Err(e) => tracing::warn!("jam: bounce of {} failed: {e}", job.name),
                    }
                }
            });
            tx
        });
        for job in jobs {
            let _ = worker.send(job);
        }
    }
}

/// Renders `job` into `bounces/<clip>-<v>.wav` under `dir`: its path and length in samples.
fn render(dir: &Path, job: &BounceJob) -> Result<(PathBuf, f64), String> {
    if job.length > pf_core::jam::rules::HOUR {
        return Err("a region past an hour isn't bounced".into());
    }
    let frames = (job.length.max(1.0) + synth::TAIL) as usize;
    let audio = synth::render(&job.notes, &job.kind, frames);
    let bytes =
        pf_files::wav_bytes(&[audio], pf_files::Depth::Int24, 48_000, &mut || 0.0).map_err(|e| e.to_string())?;
    let folder = dir.join("bounces");
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    // the ids are the room's (numbers or text): each character outside [A-Za-z0-9-] becomes `_`
    let safe = |v: &serde_json::Value| -> String {
        let t = v.as_str().map_or_else(|| v.to_string(), str::to_owned);
        t.chars()
            .take(40)
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' })
            .collect()
    };
    let stem = format!("{}_{}", safe(&job.track), safe(&job.clip));
    let path = folder.join(format!("{stem}.{}.wav", job.v));
    // written first, so a failed write leaves the region's older bounce in place; then the older ones go (the
    // room's copy is in the cache)
    std::fs::write(&path, bytes).map_err(|e| {
        let _ = std::fs::remove_file(&path); // a half-written file
        e.to_string()
    })?;
    if let Ok(old) = std::fs::read_dir(&folder) {
        for f in old.flatten() {
            if f.file_name().to_string_lossy().starts_with(&format!("{stem}.")) && f.path() != path {
                let _ = std::fs::remove_file(f.path());
            }
        }
    }
    Ok((path, frames as f64))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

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
        let (path, end) = render(&dir, &job).unwrap();
        assert_eq!(path, dir.join("bounces").join("1_c____1.3.wav"));
        assert_eq!(end, 48_000.0 + synth::TAIL);
        let audio = pf_files::decode_48k(std::fs::read(&path).unwrap(), Some("wav")).unwrap();
        assert_eq!(audio[0].len(), end as usize);
        assert!(audio[0][..24_000].iter().any(|s| s.abs() > 0.05));
        let again = BounceJob { v: 4.0, ..job };
        let (newer, _) = render(&dir, &again).unwrap();
        assert!(!path.exists() && newer.exists(), "only the newest bounce is kept");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
