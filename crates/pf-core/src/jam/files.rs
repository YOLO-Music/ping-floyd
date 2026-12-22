//! The jam file cache: paths, the LRU cap and prefetch order (jam-next.md §1.4, §2.5).

use std::collections::{BTreeSet, VecDeque};
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::pass::{self, FileRef};
use super::rules::clips_of;

/// The cache's default cap: 10 GB.
pub const DEFAULT_CAP: u64 = 10 * 1024 * 1024 * 1024;

/// A name we put in a path: 1–64 of `[A-Za-z0-9_-]` (rules.rs's rule for dry keys). Blob ids come from the server.
pub fn safe_name(s: &str) -> bool {
    (1..=64).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
}

fn under(root: &Path, dir: &str, name: &str, ext: &str) -> Option<PathBuf> {
    (safe_name(name) && safe_name(ext)).then(|| root.join(dir).join(format!("{name}.{ext}")))
}

/// `bounces/<room>/<song>/`: what's rendered here and waits to upload. Track, clip and song ids count from 1 in every
/// room and song, so files named by them never share a folder.
pub fn bounce_dir(dir: &Path, room: &str, song: &str) -> PathBuf {
    let safe = |s: &str| -> String {
        let kept = |c: char| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' };
        s.chars().take(64).map(kept).collect()
    };
    // the room is an address: its end (the name) is what tells rooms apart, its start the server
    let hash = room.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    dir.join("bounces").join(format!("{hash:016x}")).join(safe(song))
}

/// `cache/<blob>.<ext>`: a downloaded file, never changed (blob ids are never reused).
pub fn cache_file(root: &Path, blob: &str, ext: &str) -> Option<PathBuf> {
    under(root, "cache", blob, ext)
}

/// Whether the blob's file is in the cache (whole: a download under way is a `.part`).
pub fn cached(root: &Path, blob: &str) -> bool {
    super::rules::EXTS
        .iter()
        .any(|e| cache_file(root, blob, e).is_some_and(|p| p.is_file()))
}

/// `cache/<blob>.<ext>.part`: a download under way.
pub fn part_file(root: &Path, blob: &str, ext: &str) -> Option<PathBuf> {
    cache_file(root, blob, ext).map(|p| p.with_extension(format!("{ext}.part")))
}

/// `peaks/<blob>.pk`.
pub fn peak_file(root: &Path, blob: &str) -> Option<PathBuf> {
    under(root, "peaks", blob, "pk")
}

/// A peak file holds one `(min, max)` pair per this many samples at 48 kHz.
pub const PEAK_BLOCK: usize = 256;

/// A peak file's bytes for a decoded file: `(min, max)` over every channel as `i8` (±127) per [`PEAK_BLOCK`] samples
/// of the file at 48 kHz (a file at another rate is read in proportion, so it lines up with the timeline).
pub fn peaks(d: &pf_files::Decoded) -> Vec<i8> {
    let ch = usize::from(d.channels.max(1));
    let frames = d.samples.len() / ch;
    if d.rate == 0 || frames == 0 {
        return Vec::new();
    }
    // the file's frames per timeline sample
    let scale = f64::from(d.rate) / f64::from(pf_files::RATE);
    let blocks = (frames as f64 / scale / PEAK_BLOCK as f64).ceil() as usize;
    let q = |x: f32| (x.clamp(-1.0, 1.0) * 127.0).round() as i8;
    let mut out = Vec::with_capacity(2 * blocks);
    for i in 0..blocks {
        let at = |i: usize| ((i * PEAK_BLOCK) as f64 * scale) as usize;
        let a = at(i).min(frames - 1);
        let b = at(i + 1).clamp(a + 1, frames);
        let (lo, hi) = d.samples[a * ch..b * ch]
            .iter()
            .fold((f32::MAX, f32::MIN), |(lo, hi), &x| (lo.min(x), hi.max(x)));
        out.extend([q(lo), q(hi)]);
    }
    out
}

/// `takes/<uuid>.<ext>`: a take's audio.
pub fn take_file(root: &Path, uuid: &str, ext: &str) -> Option<PathBuf> {
    under(root, "takes", uuid, ext)
}

/// `takes/<uuid>.json`: a take's sidecar.
pub fn sidecar_file(root: &Path, uuid: &str) -> Option<PathBuf> {
    take_file(root, uuid, "json")
}

/// `dry/<key>.<ext>`: a take's dry copy.
pub fn dry_file(root: &Path, key: &str, ext: &str) -> Option<PathBuf> {
    under(root, "dry", key, ext)
}

/// A cached blob, its size and when a song using it was last opened (the latest of them; `None`: never).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheFile {
    pub blob: String,
    pub bytes: u64,
    pub song_opened: Option<u64>,
}

/// The blobs to delete so the cache fits `cap`: the least recently opened songs' first, never one in `keep` (the open
/// song's files, the outbox's, takes, dry copies). Past the cap with only kept files left: what it could.
pub fn evict(files: &[CacheFile], keep: &BTreeSet<String>, cap: u64) -> Vec<String> {
    let mut total: u64 = files.iter().map(|f| f.bytes).sum();
    let mut old: Vec<&CacheFile> = files.iter().filter(|f| !keep.contains(&f.blob)).collect();
    old.sort_by(|a, b| a.song_opened.cmp(&b.song_opened).then_with(|| a.blob.cmp(&b.blob)));
    let mut out = Vec::new();
    for f in old {
        if total <= cap {
            break;
        }
        total -= f.bytes;
        out.push(f.blob.clone());
    }
    out
}

/// The song's files not in `have`, one per blob, in timeline order; Drive files too (the caller picks the URL).
/// Blob ids no path would take are left out.
pub fn wanted(song: &Value, have: &BTreeSet<String>) -> Vec<FileRef> {
    let mut all: Vec<FileRef> = clips_of(song)
        .flat_map(pass::files_of)
        .filter(|f| safe_name(&f.blob) && !have.contains(&f.blob))
        .collect();
    all.sort_by(|a, b| a.start.total_cmp(&b.start));
    let mut seen = BTreeSet::new();
    all.retain(|f| seen.insert(f.blob.clone()));
    all
}

/// Background downloads, one at a time; `paused` during a take or a share.
#[derive(Debug, Default)]
pub struct Prefetch {
    queue: VecDeque<FileRef>,
    busy: Option<String>,
    pub paused: bool,
    /// Blobs whose download failed: left alone until the user retries them.
    pub failed: BTreeSet<String>,
}

impl Prefetch {
    /// Queues the song's files not cached, behind what's queued.
    pub fn push(&mut self, song: &Value, have: &BTreeSet<String>) {
        for f in wanted(song, have) {
            self.add(f, have);
        }
    }

    /// Queues one file not cached (a dry take asked for).
    pub fn add(&mut self, f: FileRef, have: &BTreeSet<String>) {
        if safe_name(&f.blob)
            && !have.contains(&f.blob)
            && self.busy.as_ref() != Some(&f.blob)
            && !self.failed.contains(&f.blob)
            && !self.queue.iter().any(|q| q.blob == f.blob)
        {
            self.queue.push_back(f);
        }
    }

    /// The next file to download: `None` while paused, busy or empty.
    pub fn next_file(&mut self) -> Option<FileRef> {
        if self.paused || self.busy.is_some() {
            return None;
        }
        let f = self.queue.pop_front()?;
        self.busy = Some(f.blob.clone());
        Some(f)
    }

    /// The download of `blob` ended (done or failed: a failed one comes back with the song's next push).
    pub fn done(&mut self, blob: &str) {
        if self.busy.as_deref() == Some(blob) {
            self.busy = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn peaks_are_min_and_max_per_256_samples_at_48k() {
        let mut s = vec![0f32; 600];
        (s[10], s[300], s[599]) = (0.5, -1.0, 2.0);
        let d = pf_files::Decoded {
            samples: s,
            rate: 48_000,
            channels: 1,
        };
        assert_eq!(peaks(&d), vec![0, 64, -127, 0, 0, 127]);
        // stereo at 24 kHz: 300 frames are 600 timeline samples, 3 blocks; the right channel counts too
        let st: Vec<f32> = (0..600).map(|i| if i == 1 { -0.5 } else { 0.0 }).collect();
        let d = pf_files::Decoded {
            samples: st,
            rate: 24_000,
            channels: 2,
        };
        assert_eq!(peaks(&d), vec![-64, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn paths_refuse_unsafe_names() {
        let root = Path::new("jam");
        assert_eq!(
            cache_file(root, "ab_C-1", "flac"),
            Some(root.join("cache").join("ab_C-1.flac"))
        );
        assert_eq!(part_file(root, "b", "wav"), Some(root.join("cache").join("b.wav.part")));
        assert_eq!(peak_file(root, "b"), Some(root.join("peaks").join("b.pk")));
        assert_eq!(take_file(root, "u", "wav"), Some(root.join("takes").join("u.wav")));
        assert_eq!(sidecar_file(root, "u"), Some(root.join("takes").join("u.json")));
        assert_eq!(dry_file(root, "k", "flac"), Some(root.join("dry").join("k.flac")));
        for bad in ["", "..", "../x", "a/b", "a\\b", "a.b", "C:", "é", &"a".repeat(65)] {
            assert!(!safe_name(bad), "{bad}");
            assert_eq!(cache_file(root, bad, "wav"), None);
            assert_eq!(peak_file(root, bad), None);
            assert_eq!(dry_file(root, "k", bad), None);
        }
        assert!(safe_name(&"a".repeat(64)));
    }

    fn cf(blob: &str, bytes: u64, song_opened: Option<u64>) -> CacheFile {
        CacheFile {
            blob: blob.into(),
            bytes,
            song_opened,
        }
    }

    #[test]
    fn evicts_oldest_opened_first_and_never_kept() {
        let files = [
            cf("new", 4, Some(30)),
            cf("old", 4, Some(10)),
            cf("never", 4, None),
            cf("open", 4, Some(1)),
        ];
        let keep = BTreeSet::from(["open".to_owned()]);
        assert_eq!(evict(&files, &keep, 16), Vec::<String>::new());
        assert_eq!(evict(&files, &keep, 12), ["never"]);
        assert_eq!(evict(&files, &keep, 7), ["never", "old", "new"]);
        assert_eq!(evict(&files, &keep, 0), ["never", "old", "new"]);
        assert_eq!(DEFAULT_CAP, 10_737_418_240);
    }

    fn song() -> Value {
        json!({"tracks": [
            {"clips": [
                {"blob": "late", "ext": "flac", "start": 96000},
                {"blob": "folder", "ext": "flac", "start": 10, "lanes": [
                    {"blob": "folder", "start": 10}, {"blob": "retake", "ext": "wav", "start": 20, "drive": true}
                ]}
            ]},
            {"clips": [
                {"blob": "first", "ext": "wav", "start": 0},
                {"blob": "../evil", "start": 1},
                {"notes": [0, 1, 60, 100], "start": 2},
                {"blob": "late", "ext": "flac", "start": 5}
            ]}
        ]})
    }

    #[test]
    fn wanted_is_uncached_deduped_in_timeline_order() {
        let have = BTreeSet::from(["folder".to_owned()]);
        let w: Vec<(String, f64, bool)> = wanted(&song(), &have)
            .into_iter()
            .map(|f| (f.blob, f.start, f.drive))
            .collect();
        assert_eq!(
            w,
            [
                ("first".into(), 0.0, false),
                ("late".into(), 5.0, false),
                ("retake".into(), 20.0, true)
            ]
        );
    }

    #[test]
    fn prefetch_one_at_a_time_and_pauses() {
        let mut p = Prefetch::default();
        p.push(&song(), &BTreeSet::new());
        p.paused = true;
        assert_eq!(p.next_file(), None);
        p.paused = false;
        let a = p.next_file().map(|f| f.blob);
        assert_eq!(a.as_deref(), Some("first"));
        assert_eq!(p.next_file(), None, "one at a time");
        p.push(&song(), &BTreeSet::new());
        p.done("first");
        let order: Vec<String> = std::iter::from_fn(|| {
            let f = p.next_file()?;
            p.done(&f.blob);
            Some(f.blob)
        })
        .collect();
        assert_eq!(order, ["late", "folder", "retake"], "the busy one isn't queued twice");
    }
}
