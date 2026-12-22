//! Off the audio thread: a song's files opened into its tracks and pieces.

use super::player::stem_of;
use super::{Loader, NoteEvent, Piece, STEMS, Song, Track, WHOLE, events, sample};
use crate::stream::{Pool, Source};
use crate::wire::JamTrack;
use pf_audio::Tags;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

impl Song {
    /// What the instrument on `stem` plays, if anything.
    pub(super) fn notes(&self, stem: usize, owners: &Tags) -> Option<&Arc<[NoteEvent]>> {
        let track = self.tracks.iter().find(|t| stem_of(t, owners) == Some(stem))?;
        Some(&track.notes).filter(|n| !n.is_empty())
    }

    /// Each streamed piece holds the frames playhead `at` reads (its first, if `at` is before it), so a jump there
    /// plays at once; a file several pieces share holds the earliest. `jump`: a seek or play just sent, whose frames
    /// the pieces under it decode first.
    pub(super) fn cue(&self, at: u64, jump: Option<u64>) {
        let streams = || {
            self.tracks
                .iter()
                .flat_map(|t| &t.pieces)
                .filter_map(|p| match &p.audio {
                    Source::Stream(s) => Some((p, s)),
                    Source::Whole(_) => None,
                })
        };
        for (_, s) in streams() {
            s.cue_at.store(crate::stream::NONE, Relaxed);
        }
        for (p, s) in streams().filter(|(p, _)| at < p.start + p.len) {
            s.cue_at.fetch_min(p.at + at.saturating_sub(p.start), Relaxed);
        }
        if let Some(j) = jump {
            for (p, s) in streams().filter(|(p, _)| (p.start..p.start + p.len).contains(&j)) {
                s.need.store(p.at + (j - p.start), Relaxed); // a hint: the callback's next read moves it on
            }
        }
    }
}

impl Loader {
    /// The song for `tracks`: muted tracks and pieces whose file won't decode are left out (told; tried again with
    /// the next song).
    pub(crate) fn song(&mut self, tracks: &[JamTrack]) -> Song {
        let (mut files, mut failed) = (HashMap::new(), HashSet::new());
        let mut song = Song::default();
        let mut kept = HashMap::new();
        for t in tracks.iter().filter(|t| !t.mute) {
            let stem = t.stem.filter(|&k| k < STEMS);
            // a racked track is read its rack's latency ahead: a stream of its own, kept while it names that rack
            // shortcut: a rack added or removed while playing reopens the track's long files, silent until they are
            // read again; hand the old stream over if that's heard
            let reader = stem.map(|k| if t.rack == 0 { (0, k) } else { (t.rack, 0) });
            let mut pieces = Vec::new();
            for p in &t.pieces {
                let at = sample(p.at);
                let offset = sample(p.start).cast_signed().wrapping_sub(at.cast_signed());
                let kept = [(WHOLE, None), (offset, reader)].into_iter().find_map(|(o, r)| {
                    let k = (p.path.clone(), o, r);
                    let s = files.get(&k).cloned().or_else(|| self.files.remove(&k))?;
                    Some((k, s))
                });
                let got = match kept {
                    Some(x) => Some(x),
                    None if failed.contains(&p.path) => None,
                    None => self.open(&p.path, at).map(|s| {
                        let (o, r) = if matches!(s, Source::Whole(_)) {
                            (WHOLE, None)
                        } else {
                            (offset, reader)
                        };
                        ((p.path.clone(), o, r), s)
                    }),
                };
                let Some((key, audio)) = got else {
                    failed.insert(p.path.clone());
                    continue;
                };
                files.insert(key, audio.clone());
                let frames = audio.frames();
                pieces.push(Piece {
                    start: sample(p.start),
                    at,
                    len: sample(p.len).min(frames.saturating_sub(at)),
                    gain: p.gain,
                    fade_in: sample(p.fade_in),
                    fade_out: sample(p.fade_out),
                    audio,
                });
            }
            song.stems |= stem.is_some();
            let mut notes: Arc<[NoteEvent]> = events(&t.notes).into();
            if let Some(k) = stem {
                if let Some(old) = self.notes.remove(&k).filter(|old| *old == notes) {
                    notes = old;
                }
                kept.insert(k, Arc::clone(&notes));
            }
            song.tracks.push(Track {
                notes,
                gain: t.gain as f32,
                bal: [(1.0 - t.pan).min(1.0) as f32, (1.0 + t.pan).min(1.0) as f32],
                mono: t.mono,
                pieces,
                stem,
                rack: t.rack,
            });
        }
        song.unread = failed.difference(&self.failed).cloned().collect();
        self.failed = failed;
        self.files = files; // files no song plays now go
        self.notes = kept;
        song
    }
}

impl Loader {
    pub(super) fn new(pool: Option<Pool>) -> Self {
        Self {
            pool,
            ..Self::default()
        }
    }

    /// `path` streamed (from `home` on) when long and there's a reader thread, else decoded whole.
    pub(super) fn open(&self, path: &Path, home: u64) -> Option<Source> {
        let open = || {
            #[cfg(test)]
            assert!(!path.ends_with("panics.wav"), "a decoder's panic");
            match &self.pool {
                Some(pool) => pool.open(path, home, u64::MAX),
                None => pf_files::Reader::open(path)
                    .map_err(|e| e.to_string())
                    .and_then(|mut r| crate::stream::whole(&mut r, u64::MAX)),
            }
        };
        // a decoder panic on a bad file fails that file, not every later song
        let got = std::panic::catch_unwind(std::panic::AssertUnwindSafe(open))
            .unwrap_or_else(|_| Err("the decoder failed on it".into()));
        got.map_err(|e| eprintln!("jam: {} plays silence: {e}", path.display())) // stderr is engine.log
            .ok()
    }
}
