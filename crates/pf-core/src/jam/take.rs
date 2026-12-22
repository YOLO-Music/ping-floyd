//! Takes that never get lost: the sidecar journal and the outbox (jam-next.md §2.1).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::pass::{Pass, Span, TakePlace, take_place};

/// A take's truth, written at arm time next to its audio as `takes/<uuid>.json`; the engine appends each pass.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sidecar {
    pub id: String,
    pub room: String,
    pub song: String,
    /// The track id; null: a new track.
    pub track: Value,
    /// The record point (samples).
    pub start: i64,
    pub punch: Option<Span>,
    /// The strip's key.
    pub strip: String,
    /// "flac" or "wav".
    pub ext: String,
    /// The dry copy's key.
    pub dry: Option<String>,
    pub passes: Vec<Pass>,
    pub done: bool,
    /// Recorded without the room: it lands as its own take.
    pub offline: bool,
    /// A piece of a take a device reopen cut (#1245), armed onto a new track: the take before it, whose track it
    /// lands on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub join: Option<String>,
    /// "Upload takes: ask each time" (#1515): the recording it came from, to be asked about before it goes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<String>,
}

/// Where a take lands, from its own passes.
pub fn placement(s: &Sidecar) -> TakePlace {
    take_place(&s.passes, s.punch)
}

/// The room's words when an address's uploads for this minute are spent (10 a minute).
pub const UPLOADS_SPENT: &str = "Slow down: too many uploads this minute.";

/// The outbox's waits after a failure (ms); then the last one forever.
pub const BACKOFF: [u64; 4] = [10_000, 30_000, 120_000, 600_000];

/// When to try again after a failure, given the failures before it (an entry's `tries` before it's counted).
pub fn next_try(tries: u32, now: u64) -> u64 {
    now.saturating_add(BACKOFF[(tries as usize).min(BACKOFF.len() - 1)])
}

/// What a refusal of an outbox entry means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// Try again later: "Slow down", the network, anything unknown.
    Retry,
    /// A cap: the room's, the server's, a member's, the Drive's, or the song's or take folder's own.
    Full,
    /// The song was deleted.
    SongGone,
    /// The track was deleted: send it again once onto a new track (`track` null).
    TrackGone,
    /// A file or a place the room will never take.
    Never,
}

impl Refusal {
    /// Only a refusal a retry can't fix shows UI.
    pub fn shows_ui(self) -> bool {
        matches!(self, Refusal::Full | Refusal::SongGone | Refusal::Never)
    }
}

/// Sorts the room's words (rules.rs) into what the outbox does next.
pub fn classify(error_text: &str) -> Refusal {
    let starts = |p: &[&str]| p.iter().any(|p| error_text.starts_with(p));
    if error_text == "That song is gone." {
        Refusal::SongGone
    } else if error_text == "That track is gone." {
        Refusal::TrackGone
    } else if starts(&["You have "]) && error_text.contains(" uploads going") {
        Refusal::Retry
    } else if starts(&[
        "The room is full",
        "You have ",
        "The room's Google Drive is full",
        "The server is full of recordings",
        "A song holds ",
        "A song plays ",
        "A take folder holds ",
    ]) {
        Refusal::Full
    } else if starts(&[
        "WAV, AIFF, FLAC, Ogg or MP3 only.",
        "A bounce is FLAC or WAV.",
        "A dry take is FLAC or WAV.",
        "A file can be up to",
        "That take's dry copy has a bad name",
        "That file isn't ",
    ]) || error_text.contains(" has no place on the timeline")
    {
        Refusal::Never
    } else {
        Refusal::Retry
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use disk::{Found, read_sidecar, scan, write_sidecar};

#[cfg(not(target_arch = "wasm32"))]
mod disk {
    use std::fs;
    use std::io::{self, Write};
    use std::path::{Path, PathBuf};

    use super::Sidecar;
    use crate::jam::files::{sidecar_file, take_file};

    /// A sidecar found by [`scan`].
    #[derive(Debug, Clone, PartialEq)]
    #[allow(clippy::large_enum_variant)] // a handful per launch scan: boxing buys nothing
    pub enum Found {
        /// `audio`: its take file exists.
        Take { sidecar: Sidecar, audio: bool },
        /// Skipped, never deleted.
        Unreadable { path: PathBuf, error: String },
    }

    impl Found {
        /// A take the app never finished whose audio is there: placed from its own passes and queued.
        pub fn crashed(&self) -> bool {
            matches!(self, Found::Take { sidecar, audio: true } if !sidecar.done)
        }
    }

    fn bad(e: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
        io::Error::new(io::ErrorKind::InvalidData, e)
    }

    /// Writes `takes/<id>.json` under the jam root: a `.tmp` first, renamed over, so a crash leaves the old or the new.
    pub fn write_sidecar(root: &Path, s: &Sidecar) -> io::Result<()> {
        let path = sidecar_file(root, &s.id).ok_or_else(|| bad("a take id no path takes"))?;
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        let mut f = fs::File::create(&tmp)?;
        f.write_all(&serde_json::to_vec(s).map_err(bad)?)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, &path)
    }

    pub fn read_sidecar(path: &Path) -> io::Result<Sidecar> {
        serde_json::from_slice(&fs::read(path)?).map_err(bad)
    }

    fn found(root: &Path, path: PathBuf) -> Found {
        let take = read_sidecar(&path).and_then(|s| {
            // its own name, so a later write can't land on another take's file
            if path.file_stem().and_then(|n| n.to_str()) != Some(s.id.as_str()) {
                return Err(bad("its id isn't its file name"));
            }
            let audio = take_file(root, &s.id, &s.ext).ok_or_else(|| bad("a bad id or ext"))?;
            Ok((audio.is_file(), s))
        });
        match take {
            Ok((audio, sidecar)) => Found::Take { sidecar, audio },
            Err(e) => Found::Unreadable {
                path,
                error: e.to_string(),
            },
        }
    }

    /// Every `takes/*.json` under the jam root, by name.
    pub fn scan(root: &Path) -> Vec<Found> {
        let dir = root.join("takes");
        let entries = match fs::read_dir(&dir) {
            Ok(e) => e,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Vec::new(),
            Err(e) => {
                return vec![Found::Unreadable {
                    path: dir,
                    error: e.to_string(),
                }];
            }
        };
        let mut paths: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .collect();
        paths.sort();
        paths.into_iter().map(|p| found(root, p)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // the room's words, exactly as rules.rs says them
    #[test]
    fn classify_rules_messages() {
        let cases = [
            (
                "The room's Google Drive is full (10 GB for the room): delete some takes or kept files first.",
                Refusal::Full,
            ),
            (
                "You have 5 GB in the room's Google Drive: delete some of yours first.",
                Refusal::Full,
            ),
            (
                "The room is full (200 MB of recordings): delete a song or some takes first.",
                Refusal::Full,
            ),
            (
                "You have 100 MB of recordings in this room: delete some of yours first.",
                Refusal::Full,
            ),
            ("A song holds 16 tracks. Delete one first.", Refusal::Full),
            (
                "A song holds 256 takes, counting the takes being recorded. Delete some first.",
                Refusal::Full,
            ),
            ("A take folder holds 16 takes. Delete some first.", Refusal::Full),
            (
                "A song plays 512 pieces at most: join or delete some first.",
                Refusal::Full,
            ),
            (
                "The server is full of recordings (all rooms together): delete a song, some takes or riffs first.",
                Refusal::Full,
            ),
            ("You have 3 uploads going: wait for one to finish.", Refusal::Retry),
            ("That take has no place on the timeline.", Refusal::Never),
            ("That bounce has no place on the timeline.", Refusal::Never),
            ("That take's dry copy has a bad name.", Refusal::Never),
            ("A bounce is FLAC or WAV.", Refusal::Never),
            ("That file isn't wav audio.", Refusal::Never),
            ("That song is gone.", Refusal::SongGone),
            ("That track is gone.", Refusal::TrackGone),
            ("WAV, AIFF, FLAC, Ogg or MP3 only.", Refusal::Never),
            ("A file can be up to 1 GB.", Refusal::Never),
            ("A file can be up to 50 MB.", Refusal::Never),
            ("Slow down.", Refusal::Retry),
            ("connection reset", Refusal::Retry),
            ("", Refusal::Retry),
        ];
        for (text, want) in cases {
            assert_eq!(classify(text), want, "{text}");
        }
        assert!(Refusal::Full.shows_ui() && Refusal::SongGone.shows_ui() && Refusal::Never.shows_ui());
        assert!(!Refusal::Retry.shows_ui() && !Refusal::TrackGone.shows_ui());
    }

    #[test]
    fn backoff_steps() {
        let waits: Vec<u64> = (0..7).map(|t| next_try(t, 1_000) - 1_000).collect();
        assert_eq!(waits, [10_000, 30_000, 120_000, 600_000, 600_000, 600_000, 600_000]);
        assert_eq!(next_try(u32::MAX, u64::MAX), u64::MAX);
    }

    fn sidecar(id: &str, done: bool) -> Sidecar {
        Sidecar {
            id: id.into(),
            room: "r".into(),
            song: "s".into(),
            track: json!(null),
            start: 96_000,
            punch: Some(Span {
                start: 96_000.0,
                end: 144_000.0,
            }),
            strip: "in-1".into(),
            ext: "wav".into(),
            dry: Some("d-1".into()),
            passes: vec![
                Pass {
                    start: 90_000.0,
                    at: 0.0,
                    length: 60_000.0,
                },
                Pass {
                    start: 90_000.0,
                    at: 60_000.0,
                    length: 60_000.0,
                },
            ],
            done,
            offline: false,
            join: None,
            ask: None,
        }
    }

    #[test]
    fn placement_cuts_to_the_punch() {
        let p = placement(&sidecar("a", true));
        let lanes = p.lanes.unwrap_or_default();
        assert_eq!(lanes.len(), 2);
        assert_eq!(
            lanes[0],
            Pass {
                start: 96_000.0,
                at: 6_000.0,
                length: 48_000.0
            }
        );
        assert_eq!(p.lane, Some(1));
    }

    #[test]
    fn sidecar_json_is_camel_case() {
        let v = serde_json::to_value(sidecar("a", false)).unwrap();
        assert_eq!(v["passes"][1]["in"], json!(60_000.0));
        assert_eq!(v["dry"], json!("d-1"));
        assert!(v.get("offline").is_some() && v.get("done").is_some());
    }

    #[cfg(not(target_arch = "wasm32"))]
    mod disk {
        use std::fs;
        use std::path::PathBuf;

        use super::super::*;
        use super::sidecar;

        struct Dir(PathBuf);
        impl Drop for Dir {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        fn temp(name: &str) -> Dir {
            let d = std::env::temp_dir().join(format!("pf-take-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&d);
            Dir(d)
        }

        #[test]
        fn sidecar_round_trip_and_atomic_write() {
            let d = temp("rt");
            let mut s = sidecar("0b7c6f1e-aaaa-4bbb-8ccc-123456789abc", false);
            write_sidecar(&d.0, &s).unwrap();
            s.passes.pop();
            s.done = true;
            write_sidecar(&d.0, &s).unwrap();
            let path = d.0.join("takes").join(format!("{}.json", s.id));
            assert_eq!(read_sidecar(&path).unwrap(), s);
            let names: Vec<_> = fs::read_dir(d.0.join("takes"))
                .unwrap()
                .map(|e| e.unwrap().file_name())
                .collect();
            assert_eq!(names.len(), 1, "no .tmp left: {names:?}");
            let mut bad = sidecar("../x", false);
            assert!(write_sidecar(&d.0, &bad).is_err());
            bad.id = String::new();
            assert!(write_sidecar(&d.0, &bad).is_err());
        }

        #[test]
        fn scan_finds_crashed_takes_and_skips_bad_ones() {
            let d = temp("scan");
            assert_eq!(scan(&d.0), Vec::<Found>::new(), "no takes folder yet");
            write_sidecar(&d.0, &sidecar("crashed", false)).unwrap();
            write_sidecar(&d.0, &sidecar("finished", true)).unwrap();
            write_sidecar(&d.0, &sidecar("no-audio", false)).unwrap();
            let takes = d.0.join("takes");
            fs::write(takes.join("crashed.wav"), b"RIFF").unwrap();
            fs::write(takes.join("finished.wav"), b"RIFF").unwrap();
            fs::write(takes.join("junk.json"), b"{not json").unwrap();
            fs::write(
                takes.join("renamed.json"),
                serde_json::to_vec(&sidecar("other", false)).unwrap(),
            )
            .unwrap();
            fs::write(takes.join("half.json.tmp"), b"{").unwrap();

            let found = scan(&d.0);
            let crashed: Vec<&str> = found
                .iter()
                .filter(|f| f.crashed())
                .filter_map(|f| match f {
                    Found::Take { sidecar, .. } => Some(sidecar.id.as_str()),
                    Found::Unreadable { .. } => None,
                })
                .collect();
            assert_eq!(crashed, ["crashed"]);
            let bad: Vec<PathBuf> = found
                .iter()
                .filter_map(|f| match f {
                    Found::Unreadable { path, .. } => Some(path.clone()),
                    Found::Take { .. } => None,
                })
                .collect();
            assert_eq!(bad, [takes.join("junk.json"), takes.join("renamed.json")]);
            assert_eq!(found.len(), 5);
            assert!(takes.join("junk.json").exists(), "never deleted");
        }
    }
}
