//! Takes held for an answer (#1515) play with the song, on this computer only: nobody can choose Upload or Discard for
//! a take they can't hear. Laid over the core's plan on its way to the engine, as your solo is, so the song itself, an
//! Export and what friends play never have them.

use pf_core::jam::engine::{Mix, Piece, TrackPlan};
use pf_core::jam::vm::WaitingVm;
use serde_json::Value;

/// One held take, where it lands.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Held {
    song: String,
    /// None: a new track.
    track: Option<Value>,
    /// It was recorded over a region, which is still there under it.
    over: bool,
    piece: Piece,
}

impl Held {
    pub(super) fn of(&self, song: &str) -> bool {
        self.song == song
    }

    /// It lands on `track` of `song`.
    pub(super) fn on(&self, song: &str, track: &Value) -> bool {
        self.of(song) && self.track.as_ref() == Some(track)
    }
}

pub(super) fn held(waiting: &[WaitingVm]) -> Vec<Held> {
    (waiting.iter())
        .flat_map(|w| w.takes.iter().enumerate().map(move |(i, t)| (w, i, t)))
        .map(|(w, i, t)| Held {
            song: w.song.clone(),
            track: t.track.clone(),
            over: t.over,
            piece: Piece {
                id: format!("held:{}:{i}", w.id),
                path: t.path.clone(),
                start: t.start,
                at: t.at,
                len: t.length,
                gain: 1.0,
                fade_in: 0.0,
                fade_out: 0.0,
            },
        })
        .collect()
}

/// `plan` with `song`'s held takes on their tracks, a new one each for those without; none: it has none.
pub(super) fn lay(plan: &[TrackPlan], held: &[Held], song: &str) -> Option<Vec<TrackPlan>> {
    let mut mine = held.iter().filter(|h| h.of(song)).peekable();
    mine.peek()?;
    let mut plan = plan.to_vec();
    for h in mine {
        if let Some(t) = plan.iter_mut().find(|t| h.on(song, &t.id)) {
            if h.over {
                let (a, b) = (h.piece.start, h.piece.start + h.piece.len);
                t.pieces = std::mem::take(&mut t.pieces)
                    .into_iter()
                    .flat_map(|p| around(p, a, b))
                    .collect();
            }
            t.pieces.push(h.piece.clone());
        } else {
            plan.push(TrackPlan {
                id: h.piece.id.clone().into(),
                mix: Mix {
                    gain: 1.0,
                    pan: 0.0,
                    mono: false,
                    mute: false,
                    eq: None,
                },
                pieces: vec![h.piece.clone()],
            });
        }
    }
    Some(plan)
}

/// What of `p` is outside `[a, b)`.
fn around(p: Piece, a: f64, b: f64) -> Vec<Piece> {
    let end = p.start + p.len;
    if end <= a || p.start >= b {
        return vec![p];
    }
    let mut out = Vec::new();
    if p.start < a {
        out.push(Piece {
            len: a - p.start,
            fade_out: 0.0,
            ..p.clone()
        });
    }
    if end > b {
        out.push(Piece {
            id: format!("{}:after", p.id),
            start: b,
            at: p.at + (b - p.start),
            len: end - b,
            fade_in: 0.0,
            ..p
        });
    }
    out
}

#[cfg(test)]
#[allow(clippy::float_cmp)]
mod tests {
    use super::*;
    use pf_core::jam::vm::WaitingTake;
    use serde_json::json;

    fn waiting(track: Option<Value>, over: bool) -> Vec<Held> {
        let take = WaitingTake {
            track,
            start: 100.0,
            length: 50.0,
            at: 7.0,
            path: "takes/t.flac".into(),
            over,
        };
        held(&[WaitingVm {
            id: "r".into(),
            song: "s".into(),
            takes: vec![take],
        }])
    }

    fn plan() -> Vec<TrackPlan> {
        let song = json!({ "id": "s", "tracks": [{ "id": 1, "gain": 0.5, "clips": [
            { "id": 2, "blob": "b", "ext": "wav", "start": 0, "in": 10, "length": 400 }] }] });
        pf_core::jam::engine::plan(&song, &[], |_| Some("cache/b.wav".into()))
    }

    /// (path, start, where in the file, length) of a track's pieces.
    fn pieces(t: &TrackPlan) -> Vec<(&str, f64, f64, f64)> {
        (t.pieces.iter())
            .map(|p| (p.path.as_str(), p.start, p.at, p.len))
            .collect()
    }

    #[test]
    fn a_held_take_plays_on_its_track_in_place_of_what_it_was_recorded_over() {
        let take = ("takes/t.flac", 100.0, 7.0, 50.0);
        let laid = lay(&plan(), &waiting(Some(json!(1)), true), "s").unwrap();
        assert_eq!((laid.len(), laid[0].mix.gain), (1, 0.5), "with the track's own mix");
        assert_eq!(
            pieces(&laid[0]),
            [
                ("cache/b.wav", 0.0, 10.0, 100.0),
                ("cache/b.wav", 150.0, 160.0, 250.0),
                take
            ]
        );
        let beside = lay(&plan(), &waiting(Some(json!(1)), false), "s").unwrap();
        assert_eq!(pieces(&beside[0]), [("cache/b.wav", 0.0, 10.0, 400.0), take]);
    }

    #[test]
    fn a_held_take_without_its_track_plays_on_one_of_its_own() {
        for track in [None, Some(json!(9))] {
            let laid = lay(&plan(), &waiting(track, false), "s").unwrap();
            assert_eq!((laid.len(), laid[1].mix.gain, laid[1].pieces.len()), (2, 1.0, 1));
        }
        assert!(
            lay(&plan(), &waiting(None, false), "another").is_none(),
            "another song's stays out"
        );
    }
}
