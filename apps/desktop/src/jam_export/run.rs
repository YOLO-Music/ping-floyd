//! An Export's work, off the UI thread: each job's files decoded once (from the jam cache), mixed, encoded and
//! written, telling the popover how far it got.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use pf_core::jam::export::{Format, Job, encode, file_name, parts, render, write_new};
use pf_core::jam::files::cache_file;
use serde_json::Value;
use tokio::sync::mpsc;

use super::decode::load;

/// What an Export was asked to do.
pub struct Ask {
    pub song: Arc<Value>,
    pub jobs: Vec<Job>,
    pub from: u64,
    pub to: u64,
    pub solo: Vec<Value>,
    pub format: Format,
    pub normalize: bool,
    /// The jam folder: the cache is under it.
    pub dir: PathBuf,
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
    Done { saved: Vec<PathBuf>, clipped: bool },
    Failed(String),
}

/// Runs the export on its own thread; `tx` hears each step and then `Done` or `Failed`.
pub fn start(ask: Ask, dest: Dest, tx: mpsc::UnboundedSender<Note>) {
    std::thread::spawn(move || {
        let mut saved = Vec::new();
        let end = match work(&ask, &dest, &tx, &mut saved) {
            Ok(clipped) => Note::Done { saved, clipped },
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

/// The files, each pushed to `saved` once written; whether any clipped.
fn work(ask: &Ask, dest: &Dest, tx: &mpsc::UnboundedSender<Note>, saved: &mut Vec<PathBuf>) -> anyhow::Result<bool> {
    let mut audio: HashMap<String, Vec<Vec<f32>>> = HashMap::new();
    let mut clipped = false;
    let n = ask.jobs.len();
    for (k, job) in ask.jobs.iter().enumerate() {
        audio.clear(); // a stem decodes only its own track's files: not every track's held to the last stem
        let of = if n > 1 {
            format!("stem {} of {n}: ", k + 1)
        } else {
            String::new()
        };
        let _ = tx.send(Note::Doing(format!("Exporting {of}mixing…")));
        let p = parts(&ask.song, job.only.as_ref(), &ask.solo, ask.from, ask.to);
        for piece in p.iter().flat_map(|(_, v)| v) {
            if !audio.contains_key(&piece.blob) {
                let ext = piece.ext.as_deref().unwrap_or("flac");
                let file =
                    cache_file(&ask.dir, &piece.blob, ext).ok_or_else(|| anyhow::anyhow!("a take has a bad name"))?;
                let a = load(&file).map_err(|e| anyhow::anyhow!("a take couldn't load ({e})"))?;
                audio.insert(piece.blob.clone(), a);
            }
        }
        let channels = render(&ask.song, &p, ask.from, ask.to, |x| {
            audio.get(&x.blob).map(Vec::as_slice)
        })?;
        let _ = tx.send(Note::Doing(format!("Exporting {of}saving…")));
        let mut pc = None;
        let (bytes, c) = encode(channels, ask.format, ask.normalize, &mut |f| {
            let now = (f * 10.0).floor() as u32 * 10; // every 10%
            if pc != Some(now) {
                pc = Some(now);
                let _ = tx.send(Note::Doing(format!("Exporting {of}encoding MP3… {now}%")));
            }
        })?;
        clipped |= c;
        saved.push(write(dest, &job.name, ask.format.ext(), &bytes)?);
    }
    Ok(clipped)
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
pub fn done_text(saved: &[PathBuf], clipped: bool) -> String {
    let what = match saved {
        [one] => format!(
            "“{}”",
            one.file_name().map_or_default(|n| n.to_string_lossy().into_owned())
        ),
        many => format!("{} stems", many.len()),
    };
    format!(
        "{}Saved {what}.",
        if clipped {
            "Export clipped: turn tracks down. "
        } else {
            ""
        }
    )
}

/// The default folder for the save dialog: Downloads.
pub fn downloads() -> PathBuf {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).unwrap_or_default();
    Path::new(&home).join("Downloads")
}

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
            jobs: jobs(&song, true, 0, 7200).unwrap(),
            song,
            from: 0,
            to: 7200,
            solo: vec![],
            format: Format::Wav16,
            normalize: false,
            dir: dir.clone(),
        };
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut saved = Vec::new();
        let clipped = work(&ask, &Dest::Folder(out.clone()), &tx, &mut saved).unwrap();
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
            done_text(&saved, clipped),
            "Export clipped: turn tracks down. Saved 2 stems."
        );
        assert_eq!(done_text(&saved[..1], false), "Saved “Tune - A.wav”.");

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
}
