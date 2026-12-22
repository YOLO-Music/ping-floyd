//! The jam room's engine commands and events (jam-next.md §1.3) as plain data: PR B maps them onto pf-engine's wire.
//! The core only says what the song plays; it never touches audio. Paths are the cache's (`files`), which the engine
//! checks sit under the jam folders.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::pass::{Played, playable};

/// One piece the engine plays: a cache file's window with its gain and fades (`pass::Played`, with a path and an id).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Piece {
    /// Stable while the piece is unchanged (its content), so a patch can name what went.
    pub id: String,
    pub path: String,
    pub start: f64,
    #[serde(rename = "in")]
    pub at: f64,
    pub len: f64,
    pub gain: f64,
    pub fade_in: f64,
    pub fade_out: f64,
}

/// A track's mix (the strip's settings in the song).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Mix {
    pub gain: f64,
    pub pan: f64,
    pub mono: bool,
    pub mute: bool,
    pub eq: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackPlan {
    pub id: Value,
    pub mix: Mix,
    pub pieces: Vec<Piece>,
}

/// What a take records into.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArmTake {
    pub strip: String,
    pub path: String,
    pub dry_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum RenderJob {
    Mixdown {
        from: f64,
        to: f64,
        format: String,
        normalize: bool,
    },
    Stem {
        track: Value,
        format: String,
    },
    Region {
        clip: Value,
    },
    Midi {
        notes: Vec<f64>,
        sound: Value,
        pre: f64,
        tail: f64,
    },
}

/// App → engine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum EngineCmd {
    SongLoad {
        key: String,
        tracks: Vec<TrackPlan>,
    },
    /// Applied without resetting the stream: only the windows it touches are refilled.
    SongPatch {
        upsert: Vec<(Value, Piece)>,
        remove: Vec<String>,
        mix: Vec<(Value, Mix)>,
    },
    Play {
        from: f64,
        at: Option<u64>,
    },
    Stop,
    Seek(f64),
    Loop(Option<(f64, f64)>),
    Tempo {
        bpm: f64,
        beats: f64,
    },
    Click {
        on: bool,
        level: f64,
    },
    CountIn(u32),
    Punch(Option<(f64, f64)>),
    Arm {
        takes: Vec<ArmTake>,
        adjust: f64,
    },
    Record {
        on: bool,
    },
    Render {
        id: String,
        job: RenderJob,
        out: String,
    },
    Peaks {
        path: String,
        out: String,
    },
    Measure {
        strip: String,
    },
    GroupClick(Option<(u64, f64, f64)>),
}

/// A take's file as the engine closed it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TakeFile {
    pub strip: String,
    pub path: String,
    pub latency: f64,
    pub passes: Vec<super::pass::Pass>,
    pub dropped: u64,
    pub underruns: u64,
}

/// Engine → app.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum EngineEvent {
    TakeProgress { take: String, bytes: u64, passes: u32 },
    TakeDone { takes: Vec<TakeFile> },
    RenderProgress { id: String, done: f64 },
    RenderDone { id: String },
    RenderError { id: String, error: String },
    PeaksDone { path: String },
    MeasureDone { round_trip: f64, reported: f64 },
    Faulted(String),
}

/// Where the engine's jam commands go: the real engine's client (PR B) or a fake in tests.
pub trait JamEngine {
    fn send(&mut self, cmd: EngineCmd);
}

/// Keeps what it was told, for tests (and for a core without an engine: the web, a test client).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FakeEngine {
    pub sent: Vec<EngineCmd>,
}

impl JamEngine for FakeEngine {
    fn send(&mut self, cmd: EngineCmd) {
        self.sent.push(cmd);
    }
}

fn piece_of(p: &Played, path: String) -> Piece {
    // the content is the identity: a moved or trimmed piece is a new one, an untouched one keeps its id
    let id = format!(
        "{}@{}+{}:{}x{}/{}/{}{}",
        p.blob,
        p.start,
        p.at,
        p.length,
        p.gain,
        p.fade_in,
        p.fade_out,
        // a dry piece plays the take as it is until its dry file has landed: the file is part of what it is
        p.dry_take
            .as_deref()
            .map_or_else(String::new, |d| format!("~{d}@{path}"))
    );
    Piece {
        id,
        path,
        start: p.start,
        at: p.at,
        len: p.length,
        gain: p.gain,
        fade_in: p.fade_in,
        fade_out: p.fade_out,
    }
}

fn mix_of(t: &Value) -> Mix {
    Mix {
        gain: t.get("gain").and_then(Value::as_f64).unwrap_or(1.0),
        pan: t.get("pan").and_then(Value::as_f64).unwrap_or(0.0),
        mono: t.get("stereo") == Some(&Value::Bool(false)),
        mute: t.get("mute") == Some(&Value::Bool(true)),
        eq: t.get("eq").filter(|e| !e.is_null()).cloned(),
    }
}

/// The engine's plan for a song: `playable` per track, each piece's file through `path` (a dry take's own when this
/// computer has it). A piece whose file isn't cached (`path` None) is left out until it is.
pub fn plan(song: &Value, dry: &[Value], path: impl Fn(&Played) -> Option<String>) -> Vec<TrackPlan> {
    let tracks = song
        .get("tracks")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    tracks
        .iter()
        .zip(playable(song, dry))
        .map(|(t, ps)| TrackPlan {
            id: t.get("id").cloned().unwrap_or(Value::Null),
            mix: mix_of(t),
            pieces: ps.iter().filter_map(|p| path(p).map(|f| piece_of(p, f))).collect(),
        })
        .collect()
}

/// The patch from plan `a` to plan `b` (the same tracks or not), or `None` when the tracks themselves changed (added,
/// removed or reordered): then a full load.
pub fn patch(a: &[TrackPlan], b: &[TrackPlan]) -> Option<EngineCmd> {
    if a.len() != b.len() || a.iter().zip(b).any(|(x, y)| x.id != y.id) {
        return None;
    }
    let (mut upsert, mut remove, mut mix) = (Vec::new(), Vec::new(), Vec::new());
    for (x, y) in a.iter().zip(b) {
        // by set: a song's pieces per track can be many, and this runs on every change
        let had: std::collections::HashSet<&str> = x.pieces.iter().map(|p| p.id.as_str()).collect();
        let has: std::collections::HashSet<&str> = y.pieces.iter().map(|p| p.id.as_str()).collect();
        remove.extend(
            x.pieces
                .iter()
                .filter(|p| !has.contains(p.id.as_str()))
                .map(|p| p.id.clone()),
        );
        upsert.extend(
            y.pieces
                .iter()
                .filter(|q| !had.contains(q.id.as_str()))
                .map(|q| (y.id.clone(), q.clone())),
        );
        if x.mix != y.mix {
            mix.push((y.id.clone(), y.mix.clone()));
        }
    }
    Some(EngineCmd::SongPatch { upsert, remove, mix })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn song(start: u32, gain: f64) -> Value {
        json!({ "id": "s", "tracks": [
            { "id": 1, "gain": gain, "clips": [{ "id": 2, "blob": "b1", "ext": "wav", "start": start, "in": 0, "length": 480 }] },
            { "id": 3, "clips": [{ "id": 4, "blob": "b2", "ext": "wav", "start": 0, "in": 0, "length": 480 }] },
        ] })
    }

    #[test]
    fn a_move_patches_one_piece_and_keeps_the_rest() {
        let path = |p: &Played| Some(format!("cache/{}", p.blob));
        let (a, b) = (plan(&song(0, 1.0), &[], path), plan(&song(960, 0.5), &[], path));
        let Some(EngineCmd::SongPatch { upsert, remove, mix }) = patch(&a, &b) else {
            panic!("no patch")
        };
        assert_eq!((upsert.len(), remove.len(), mix.len()), (1, 1, 1));
        assert_eq!(upsert[0].1.start, 960.0);
        assert_eq!(remove[0], a[0].pieces[0].id);
        // a track added is a full load
        assert!(patch(&a, &b[..1]).is_none());
        // a file not cached yet is left out
        let none = plan(&song(0, 1.0), &[], |p: &Played| (p.blob == "b2").then(|| "x".into()));
        assert_eq!(none[0].pieces.len(), 0);
    }

    /// A track of many pieces patches in linear time (a relayed song can hold any number): one moved, one each way.
    #[test]
    fn a_patch_of_many_pieces_names_only_what_changed() {
        let clips = |moved: u32| -> Value {
            let c: Vec<Value> = (0..20_000u32)
                .map(|i| json!({ "id": i + 10, "blob": "b1", "ext": "wav", "start": if i == 0 { moved } else { i * 1000 }, "in": 0, "length": 480 }))
                .collect();
            json!({ "id": "s", "tracks": [{ "id": 1, "clips": c }] })
        };
        let path = |p: &Played| Some(format!("cache/{}", p.blob));
        let (a, b) = (plan(&clips(0), &[], path), plan(&clips(500), &[], path));
        let Some(EngineCmd::SongPatch { upsert, remove, .. }) = patch(&a, &b) else {
            panic!("no patch")
        };
        assert_eq!((upsert.len(), remove.len()), (1, 1));
    }
}
