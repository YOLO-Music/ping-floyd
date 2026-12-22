//! The jam folder's few file operations `JamState` does itself (native): sizes, the cache's list, a take moved into the
//! cache, a crashed WAV's length. On wasm there is no folder: every call is a no-op.

use super::take::Sidecar;

/// A take's sidecar and whether its audio is there; and how many sidecars couldn't be read.
pub struct Scan {
    pub takes: Vec<(Sidecar, bool)>,
    pub unreadable: usize,
}

/// Where the engine placed a take (pf-engine's `JamTakeDone`, in `<file>.done` or `<file>.rec`): `record::passes`'
/// inputs.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Deserialize)]
pub struct Placed {
    pub at: f64,
    pub head: f64,
    pub frames: f64,
    pub latency: f64,
    pub cycle: Option<(f64, f64)>,
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use std::fs;
    use std::io::{self, Read};
    use std::path::Path;

    use super::{Placed, Scan};
    use crate::jam::files::sidecar_file;
    use crate::jam::take::{self, Found, Sidecar};

    pub fn size(p: &Path) -> Option<u64> {
        fs::metadata(p).ok().map(|m| m.len())
    }

    pub fn exists(p: &Path) -> bool {
        p.is_file()
    }

    pub fn ensure(dir: &Path) {
        let _ = fs::create_dir_all(dir);
    }

    /// `cache/<blob>.<ext>`: each blob, its ext and its bytes (`.part` files are downloads that never ended).
    pub fn cache_list(dir: &Path) -> Vec<(String, String, u64)> {
        let Ok(rd) = fs::read_dir(dir.join("cache")) else {
            return Vec::new();
        };
        rd.filter_map(Result::ok)
            .filter_map(|e| {
                let p = e.path();
                if p.extension().is_some_and(|x| x == "part") {
                    return None;
                }
                Some((
                    p.file_stem()?.to_str()?.to_owned(),
                    p.extension()?.to_str()?.to_owned(),
                    e.metadata().ok()?.len(),
                ))
            })
            .collect()
    }

    /// The files and folders in `dir`; none when it can't be read.
    pub fn list(dir: &Path) -> Vec<std::path::PathBuf> {
        std::fs::read_dir(dir).map_or_else(|_| Vec::new(), |d| d.flatten().map(|e| e.path()).collect())
    }

    pub fn remove(p: &Path) {
        let _ = fs::remove_file(p);
    }

    pub fn copy(from: &Path, to: &Path) -> bool {
        // aside, then renamed: the peaks sweep reads the cache meanwhile (it skips `.part`), and half a file would
        // keep half a waveform for good
        let tmp = to.with_extension("copy.part");
        to.parent().is_none_or(|d| fs::create_dir_all(d).is_ok())
            && fs::copy(from, &tmp).is_ok()
            && fs::rename(&tmp, to).is_ok()
    }

    pub fn rename(from: &Path, to: &Path) -> bool {
        to.parent().is_none_or(|d| fs::create_dir_all(d).is_ok()) && fs::rename(from, to).is_ok()
    }

    pub fn scan(dir: &Path) -> Scan {
        let mut s = Scan {
            takes: Vec::new(),
            unreadable: 0,
        };
        for f in take::scan(dir) {
            match f {
                Found::Take { sidecar, audio } => s.takes.push((sidecar, audio)),
                Found::Unreadable { .. } => s.unreadable += 1,
            }
        }
        s
    }

    pub fn read_sidecar(dir: &Path, id: &str) -> Option<Sidecar> {
        take::read_sidecar(&sidecar_file(dir, id)?).ok()
    }

    pub fn write_sidecar(dir: &Path, s: &Sidecar) -> io::Result<()> {
        take::write_sidecar(dir, s)
    }

    pub fn drop_sidecar(dir: &Path, id: &str) {
        if let Some(p) = sidecar_file(dir, id) {
            remove(&p);
        }
    }

    /// `path` with `.<ext>` added.
    fn beside(p: &Path, ext: &str) -> std::path::PathBuf {
        let mut name = p.as_os_str().to_owned();
        name.push(".");
        name.push(ext);
        name.into()
    }

    /// What the engine left of a take the app never landed (it quit mid-take, or before reading the `.done`): its
    /// `<file>.done`, else its `<file>.rec` with the frames its FLAC's header has (every whole frame on disk), as
    /// the engine's restart does (no frames: it never tapped). `None`: neither file (an older take), or its
    /// length can't be read.
    pub fn kept_take(p: &Path) -> Option<Placed> {
        if let Some(d) = fs::read(beside(p, "done"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
        {
            return Some(d);
        }
        let rec: Option<Placed> = serde_json::from_slice(&fs::read(beside(p, "rec")).ok()?).ok()?;
        let Some(r) = rec else { return Some(Placed::default()) };
        #[allow(clippy::cast_precision_loss)] // samples: far under 2^53
        take_frames(p).map(|n| Placed { frames: n as f64, ..r })
    }

    /// A take file's frames, from its header; `None`: it can't be read, or it says 0 over seconds of audio.
    pub fn take_frames(p: &Path) -> Option<u64> {
        if p.extension().is_some_and(|x| x == "wav") {
            return wav_frames(p);
        }
        pf_files::flac_length(p).filter(|n| *n > 0 || size(p).is_some_and(|b| b < 1 << 16))
    }

    /// The engine's `<file>.done` and `<file>.rec`, once the take's sidecar holds what they said.
    pub fn drop_kept(p: &Path) {
        remove(&beside(p, "done"));
        remove(&beside(p, "rec"));
    }

    /// A WAV's frames, from its header; a take cut off mid-write (its sizes never filled in) from the file's length.
    pub fn wav_frames(p: &Path) -> Option<u64> {
        let mut head = [0u8; 4096];
        let n = fs::File::open(p).and_then(|mut f| f.read(&mut head)).ok()?;
        let h = &head[..n];
        if h.get(..4) != Some(b"RIFF") || h.get(8..12) != Some(b"WAVE") {
            return None;
        }
        let le32 = |i: usize| Some(u32::from_le_bytes(h.get(i..i + 4)?.try_into().ok()?));
        let (mut i, mut frame) = (12, None);
        while i + 8 <= h.len() {
            let len = le32(i + 4)?;
            match h.get(i..i + 4)? {
                b"fmt " => {
                    let ch = u64::from(u16::from_le_bytes(h.get(i + 10..i + 12)?.try_into().ok()?));
                    let bits = u64::from(u16::from_le_bytes(h.get(i + 22..i + 24)?.try_into().ok()?));
                    frame = Some(ch * bits.div_ceil(8)).filter(|f| *f > 0);
                }
                b"data" => {
                    let rest = size(p)?.saturating_sub(i as u64 + 8);
                    let data = if len == 0 || len == u32::MAX {
                        rest
                    } else {
                        u64::from(len).min(rest)
                    };
                    return Some(data / frame?);
                }
                _ => {}
            }
            i += 8 + len as usize + (len as usize & 1);
        }
        None
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use native::*;

#[cfg(target_arch = "wasm32")]
mod web {
    use std::io;
    use std::path::Path;

    use super::{Placed, Scan};
    use crate::jam::take::Sidecar;

    pub fn size(_: &Path) -> Option<u64> {
        None
    }
    pub fn exists(_: &Path) -> bool {
        false
    }
    pub fn ensure(_: &Path) {}
    pub fn cache_list(_: &Path) -> Vec<(String, String, u64)> {
        Vec::new()
    }
    pub fn list(_: &Path) -> Vec<std::path::PathBuf> {
        Vec::new()
    }
    pub fn remove(_: &Path) {}
    pub fn rename(_: &Path, _: &Path) -> bool {
        false
    }
    pub fn copy(_: &Path, _: &Path) -> bool {
        false
    }
    pub fn scan(_: &Path) -> Scan {
        Scan {
            takes: Vec::new(),
            unreadable: 0,
        }
    }
    pub fn read_sidecar(_: &Path, _: &str) -> Option<Sidecar> {
        None
    }
    pub fn write_sidecar(_: &Path, _: &Sidecar) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    pub fn drop_sidecar(_: &Path, _: &str) {}
    pub fn take_frames(_: &Path) -> Option<u64> {
        None
    }
    pub fn kept_take(_: &Path) -> Option<Placed> {
        None
    }
    pub fn drop_kept(_: &Path) {}
}

#[cfg(target_arch = "wasm32")]
pub use web::*;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn a_cut_off_wav_counts_its_frames_from_the_file() {
        let dir = std::env::temp_dir().join(format!("pf-wav-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("t.wav");
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF\0\0\0\0WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&[1, 0, 2, 0]); // PCM, stereo
        b.extend_from_slice(&48_000u32.to_le_bytes());
        b.extend_from_slice(&(48_000u32 * 6).to_le_bytes());
        b.extend_from_slice(&[6, 0, 24, 0]); // 6-byte frames, 24 bits
        b.extend_from_slice(b"data\0\0\0\0");
        b.extend(std::iter::repeat_n(0u8, 6 * 100));
        std::fs::write(&p, &b).unwrap();
        assert_eq!(wav_frames(&p), Some(100));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_copy_into_the_cache_never_writes_in_place() {
        let dir = std::env::temp_dir().join(format!("pf-disk-copy-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (from, to, other) = (dir.join("from.wav"), dir.join("b.wav"), dir.join("other.wav"));
        std::fs::write(&from, b"new").unwrap();
        std::fs::write(&to, b"old").unwrap();
        std::fs::hard_link(&to, &other).unwrap();
        assert!(super::copy(&from, &to));
        assert_eq!(std::fs::read(&to).unwrap(), b"new");
        assert_eq!(std::fs::read(&other).unwrap(), b"old"); // renamed over it, not written into it
        let _ = std::fs::remove_dir_all(&dir);
    }
}
