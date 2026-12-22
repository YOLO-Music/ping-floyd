//! Rebounce (#1134, today's #514): a strip's rack rendered offline into a file, as fast as it runs. Each plug-in is
//! a second instance, made on the main thread with the live one's state; its processor runs on a thread of its own.
//! The live strip and the audio callback are never touched (no lock, no allocation there).
//!
//! The app learns the end from the disk, as a take's `.done`: `out` appears whole (written beside it, then renamed),
//! or `<out>.err` holds why not.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use pf_audio::{Insert, Planar};

use crate::insert::{BLOCK, Instance};
use crate::wire::JamRender;

/// The longest render: an hour at 48 kHz, as a jam region.
pub(crate) const MAX_FRAMES: u64 = 48_000 * 3_600;

/// A render under way: its instances stay on the main thread until the thread gave their processors back.
pub(crate) struct Running {
    _instances: Vec<Box<dyn Instance>>,
    token: Arc<()>,
}

impl Running {
    /// The thread is done with the processors: the instances may go.
    pub(crate) fn done(&self) -> bool {
        Arc::strong_count(&self.token) == 1
    }
}

/// Starts `r` through `chain` (processors of `instances`, each holding `token`).
pub(crate) fn start(
    r: JamRender,
    instances: Vec<Box<dyn Instance>>,
    token: Arc<()>,
    chain: Vec<Box<dyn Insert>>,
) -> Running {
    let out = r.out.clone();
    let spawned = std::thread::Builder::new().name("pf-render".into()).spawn(move || {
        // a panic (a decoder's, a plug-in's) still says so, or the app waits for a file that never comes (#1267)
        let got = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            pf_files::decode_48k_file(&r.source, u32::MAX)
                .map_err(|e| e.to_string())
                .and_then(|src| render(&src, r.from, r.length, r.tail, chain))
                .and_then(|out| write(&r.out, &out))
        }))
        .unwrap_or_else(|p| {
            let why = p
                .downcast_ref::<&str>()
                .map(|s| (*s).to_owned())
                .or_else(|| p.downcast_ref::<String>().cloned());
            Err(format!(
                "the rebounce stopped: {}",
                why.unwrap_or_else(|| "a panic".into())
            ))
        });
        match got {
            Ok(()) => unmark(&r.out),
            Err(e) => refuse(&r.out, &e),
        }
    });
    if let Err(e) = spawned {
        refuse(&out, &e.to_string()); // the closure (and the processors) went with it
    }
    Running {
        _instances: instances,
        token,
    }
}

/// Says why `out` won't come.
pub(crate) fn refuse(out: &Path, why: &str) {
    // written beside it and renamed, so the app never reads it half-written
    let mut part = err_path(out).into_os_string();
    part.push(".part");
    if std::fs::write(&part, why).is_ok() {
        let _ = std::fs::rename(&part, err_path(out));
    }
    unmark(out);
}

/// The render's marks go: it ended.
pub(crate) fn unmark(out: &Path) {
    let _ = std::fs::remove_file(run_path(out));
    let _ = std::fs::remove_file(started_path(out));
}

/// The client hands the render to an engine: a fresh `.run` mark (a dead app's `.started` there would fail it).
pub(crate) fn mark_handed(out: &Path) {
    unmark(out);
    let _ = std::fs::File::create(run_path(out));
}

/// The engine took the render up: its `.run` mark becomes `.started` (a dead engine's started one isn't sent
/// again; one it never started is).
pub(crate) fn mark_started(out: &Path) {
    // made, not renamed: a `.run` that couldn't go (a scanner holding it) still leaves `.started`, which wins
    let _ = std::fs::File::create(started_path(out));
    let _ = std::fs::remove_file(run_path(out));
}

/// The render's end is on disk: `out` came, or why not.
pub(crate) fn told(out: &Path) -> bool {
    out.exists() || err_path(out).exists()
}

/// Beside `out` from the client's send until the engine takes it up: the client's mark of a render handed off.
pub(crate) fn run_path(out: &Path) -> PathBuf {
    let mut p = out.as_os_str().to_owned();
    p.push(".run");
    PathBuf::from(p)
}

/// Beside `out` from the engine taking the render up until it told the end.
pub(crate) fn started_path(out: &Path) -> PathBuf {
    let mut p = out.as_os_str().to_owned();
    p.push(".started");
    PathBuf::from(p)
}

/// Where a render's failure is told.
pub(crate) fn err_path(out: &Path) -> PathBuf {
    let mut p = out.as_os_str().to_owned();
    p.push(".err");
    PathBuf::from(p)
}

/// `src` (mono or stereo, 48 kHz) from frame `from` for `length` frames, then `tail` frames of silence, through
/// `chain` in order: stereo, the chain's latency taken off the front so it lands in time. Drops the chain.
pub(crate) fn render(
    src: &[Vec<f32>],
    from: u64,
    length: u64,
    tail: u64,
    mut chain: Vec<Box<dyn Insert>>,
) -> Result<[Vec<f32>; 2], String> {
    let total = length.saturating_add(tail);
    if total == 0 || total > MAX_FRAMES {
        return Err("a rebounce is up to an hour".into());
    }
    let (l_src, r_src) = match src {
        [l] => (l, l),
        [l, r, ..] => (l, r),
        [] => return Err("the take has no audio".into()),
    };
    let latency: usize = chain.iter().map(|i| i.latency_frames()).sum();
    let (from, length, total) = (from as usize, length as usize, total as usize);
    let mut out = [Vec::with_capacity(total), Vec::with_capacity(total)];
    let mut buf = vec![0.0f32; 2 * BLOCK];
    let mut pos = 0;
    while pos < total + latency {
        let n = BLOCK.min(total + latency - pos);
        let (l, r) = buf[..2 * n].split_at_mut(n);
        for i in 0..n {
            let k = pos + i;
            let at = from + k;
            (l[i], r[i]) = if k < length {
                (
                    l_src.get(at).copied().unwrap_or(0.0),
                    r_src.get(at).copied().unwrap_or(0.0),
                )
            } else {
                (0.0, 0.0)
            };
        }
        let mut p = Planar::try_new(&mut buf[..2 * n], n).ok_or("a block of no frames")?;
        for insert in &mut chain {
            insert.process(&mut p);
        }
        let skip = latency.saturating_sub(pos).min(n);
        let (l, r) = buf[..2 * n].split_at(n);
        out[0].extend_from_slice(&l[skip..]);
        out[1].extend_from_slice(&r[skip..]);
        pos += n;
    }
    drop(chain); // the processors go back before the instances (Running::done)
    Ok(out)
}

/// `audio` as a 24-bit WAV at `out`, written beside it and renamed, so a half-written file never shows.
/// shortcut: 24-bit clamps a rack louder than full scale; a float WAV if rebounces clip in practice.
fn write(out: &Path, audio: &[Vec<f32>; 2]) -> Result<(), String> {
    let bytes = pf_files::wav_bytes(audio, pf_files::Depth::Int24, 48_000, &mut || 0.0).map_err(|e| e.to_string())?;
    let mut part = out.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    std::fs::write(&part, bytes)
        .and_then(|()| std::fs::rename(&part, out))
        .map_err(|e| {
            let _ = std::fs::remove_file(&part);
            e.to_string()
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Halves the level, `lat` frames late.
    struct Half {
        lat: usize,
        line: Vec<[f32; 2]>,
        pos: usize,
    }

    impl Insert for Half {
        fn process(&mut self, audio: &mut Planar<'_>) {
            let n = audio.frames();
            for i in 0..n {
                let x = [audio.channel(0).unwrap()[i], audio.channel(1).unwrap()[i]];
                let y = self.line[self.pos];
                self.line[self.pos] = x;
                self.pos = (self.pos + 1) % self.line.len();
                audio.channel_mut(0).unwrap()[i] = y[0] * 0.5;
                audio.channel_mut(1).unwrap()[i] = y[1] * 0.5;
            }
        }
        fn latency_frames(&self) -> usize {
            self.lat
        }
        fn set_bypass(&mut self, _: bool) {}
    }

    fn half(lat: usize) -> Box<dyn Insert> {
        Box::new(Half {
            lat,
            line: vec![[0.0; 2]; lat.max(1)],
            pos: 0,
        })
    }

    #[test]
    fn a_rebounce_runs_the_chain_in_time_past_its_latency() {
        // a ramp, mono: from frame 100, 3000 frames (over a block), 50 of tail, through two latent halvings
        let src = vec![(0..5_000).map(|i| i as f32 / 5_000.0).collect::<Vec<_>>()];
        let [l, r] = render(&src, 100, 3_000, 50, vec![half(1), half(37)]).unwrap();
        assert_eq!(l.len(), 3_050);
        for k in [0, 1, 999, 2_999] {
            let want = (100 + k) as f32 / 5_000.0 * 0.25;
            assert!(
                (l[k] - want).abs() < 1e-6 && (r[k] - want).abs() < 1e-6,
                "frame {k}: {} vs {want}",
                l[k]
            );
        }
        assert!(l[3_000..].iter().all(|s| *s == 0.0), "the tail is the chain's");
    }

    #[test]
    fn a_failed_render_says_why_beside_the_file() {
        let dir = std::env::temp_dir().join(format!("pf-render-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("rb.wav");
        assert!(render(&[], 0, 10, 0, Vec::new()).is_err());
        assert!(render(&[vec![0.0]], 0, MAX_FRAMES, 1, Vec::new()).is_err());
        let r = JamRender {
            strip: 0,
            source: dir.join("missing.wav"),
            from: 0,
            length: 10,
            tail: 0,
            out: out.clone(),
        };
        let token = Arc::new(());
        let running = start(r, Vec::new(), token, Vec::new());
        for _ in 0..200 {
            if err_path(&out).exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(running.done());
        assert!(!out.exists() && err_path(&out).exists());
        write(&out, &[vec![0.25; 10], vec![0.25; 10]]).unwrap();
        let back = pf_files::decode_48k(std::fs::read(&out).unwrap(), Some("wav")).unwrap();
        assert_eq!(back[0].len(), 10);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
