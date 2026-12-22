//! What is under the pointer, and what a drag from there would do.
use super::ops::{fields, op, pick, picked};
use super::{
    CYCLE_H, CycleMode, EDGE, FADE_GRAB, Geo, LANE_H, NAME_H, PUNCH_H, RULER_H, Row, Song, TRIM_MIN, Track, snap,
};
use pf_core::jam::edit::{Edge, trimmed};
use pf_core::jam::pass::{TooManyPieces, swipe_comp};
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// Which part of a region the pointer is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Body,
    TrimStart,
    TrimEnd,
    FadeIn,
    FadeOut,
    /// The ▸ on the name strip: opens or closes its take folder.
    Fold,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Hit {
    /// The cycle strip at a sample.
    Cycle(f64),
    /// The punch strip under it (a ruler while Punch is off).
    Punch(f64),
    /// The ruler under it: seeks.
    Ruler(f64),
    Region {
        t: usize,
        c: usize,
        part: Part,
    },
    /// A take folder's lane `k` (newest on top) under region `c`; `head`: its header (picks the whole take).
    Lane {
        t: usize,
        c: usize,
        k: usize,
        head: bool,
    },
    /// A track's lane where no region is.
    Empty {
        t: usize,
    },
    /// Under the last track.
    Below,
}

/// What is at `(x, y)`: `x` from the lanes' left edge, `y` from the ruler's top; `y0` the vertical scroll.
pub fn hit(song: &Song, g: &Geo, rows: &[Row], open: &BTreeSet<String>, x: f64, y: f32, y0: f32) -> Hit {
    let at = g.at(x);
    if y < CYCLE_H {
        return Hit::Cycle(at);
    }
    if y < CYCLE_H + PUNCH_H {
        return Hit::Punch(at);
    }
    if y < RULER_H {
        return Hit::Ruler(at);
    }
    let y = y - RULER_H + y0;
    let Some(t) = rows.iter().position(|r| y >= r.y && y < r.y + r.h) else {
        return Hit::Below;
    };
    let r = rows[t];
    let (ry, track) = (y - r.y, &song.tracks[t]);
    for (c, clip) in track.clips.iter().enumerate().rev() {
        let (x0, x1) = (g.x(clip.start), g.x(clip.end()));
        if x < x0 - 1.0 || x > x1 + 1.0 {
            continue;
        }
        if ry < r.base {
            let (near0, near1) = (x - x0 < f64::from(EDGE), x1 - x < f64::from(EDGE));
            let fi = g.x(clip.start + clip.fade_in);
            let fo = g.x(clip.end() - clip.fade_out);
            let mid = f64::midpoint(x0, x1);
            let part = if ry < NAME_H && clip.lanes.len() > 1 && x - x0 < 14.0 {
                Part::Fold
            } else if ry < NAME_H && (x - fi).abs() < f64::from(FADE_GRAB) && x < mid {
                Part::FadeIn
            } else if ry < NAME_H && (x - fo).abs() < f64::from(FADE_GRAB) && x >= mid {
                Part::FadeOut
            } else if near0 && (!near1 || x - x0 < x1 - x) {
                Part::TrimStart
            } else if near1 {
                Part::TrimEnd
            } else {
                Part::Body
            };
            return Hit::Region { t, c, part };
        }
        if open.contains(&clip.key) && clip.lanes.len() > 1 {
            let row = ((ry - r.base) / LANE_H) as usize;
            if row < clip.lanes.len() {
                // newest on top
                let k = clip.lanes.len() - 1 - row;
                return Hit::Lane {
                    t,
                    c,
                    k,
                    head: x - x0 < 56.0,
                };
            }
        }
    }
    Hit::Empty { t }
}

/// A pointer gesture in progress.
#[derive(Debug, Clone, PartialEq)]
pub enum Drag {
    /// The regions picked (track, clip, start before), moved by `by` samples and `dt` tracks down (negative: up), as
    /// far as the pointer went from the row `t0` it was pressed on. `grab`: the pick under the pointer. `copy` (Alt):
    /// they stay, and new regions on the same files land there.
    Move {
        picks: Vec<(usize, usize, f64)>,
        from: f64,
        by: f64,
        t0: usize,
        dt: isize,
        grab: usize,
        copy: bool,
    },
    Trim {
        t: usize,
        c: usize,
        edge: Edge,
        to: f64,
    },
    Fade {
        t: usize,
        c: usize,
        out: bool,
        to: f64,
    },
    Swipe {
        t: usize,
        c: usize,
        k: usize,
        x0: f64,
        x1: f64,
    },
    /// A brace: the cycle, or the punch range (`punch`).
    Cycle {
        punch: bool,
        mode: CycleMode,
        from: f64,
        was: Option<(f64, f64)>,
        now: f64,
    },
    /// The ruler: the playhead follows.
    Scrub,
    /// A box drawn from an empty lane: the regions it touches get selected. Samples across, the rows' y (scroll
    /// included) down.
    Marquee {
        x0: f64,
        y0: f32,
        x1: f64,
        y1: f32,
    },
}

/// The track row under `y` (from the first row's top, scroll included), the nearest when it is above or below them all.
pub fn row_at(rows: &[Row], y: f32) -> usize {
    rows.iter()
        .position(|r| r.h > 0.0 && y < r.y + r.h)
        .unwrap_or_else(|| rows.len().saturating_sub(1))
}

/// How far a move goes: whole beats unless free, never taking a region before the song.
pub(super) fn move_by(song: &Song, picks: &[(usize, usize, f64)], by: f64, free: bool) -> f64 {
    let by = if free {
        by.round()
    } else {
        (by / song.beat()).round() * song.beat()
    };
    let low = picks.iter().map(|p| p.2).fold(f64::INFINITY, f64::min);
    by.max(-low).round()
}

/// The track row and the sample a dragged region (or its trimmed edge) is at: where its tag and grid line go.
pub fn drag_at(song: &Song, d: &Drag, free: bool) -> Option<(usize, f64)> {
    match d {
        Drag::Move {
            picks,
            by,
            t0,
            dt,
            grab,
            ..
        } => {
            let to = t0.saturating_add_signed(*dt).min(song.tracks.len().checked_sub(1)?);
            Some((to, picks.get(*grab)?.2 + move_by(song, picks, *by, free)))
        }
        Drag::Trim { t, c, edge, to } => {
            let (_, cl) = pick(song, *t, *c).ok()?;
            let p = trimmed(&cl.raw, *edge, snap(song, *to, free), TRIM_MIN);
            Some((
                *t,
                if *edge == Edge::Start {
                    p.start
                } else {
                    p.start + p.length
                },
            ))
        }
        _ => None,
    }
}

/// The selected regions moved (or copied) onto each other track that takes their kind: the take menu's way to do what a
/// drag across lanes does.
pub fn onto<'a>(song: &'a Song, sel: &BTreeSet<String>, copy: bool) -> Vec<(&'a Track, Vec<Value>)> {
    let picks = picked(song, sel);
    let kind = if copy { "copy" } else { "clip" };
    song.tracks
        .iter()
        .filter(|to| picks.iter().all(|(t, _)| t.instrument == to.instrument))
        .map(|to| {
            let ops = picks
                .iter()
                .filter(|(t, _)| t.id != to.id)
                .map(|(t, c)| {
                    let at = fields(&[("start", json!(c.start.round())), ("to", to.id.clone())]);
                    op(kind, t, c, at)
                })
                .collect::<Vec<_>>();
            (to, ops)
        })
        .filter(|(_, ops)| !ops.is_empty())
        .collect()
}

/// What a finished drag sends (today's op frames, without `t` and `song`), or the status line's words.
pub fn ops_of(song: &Song, d: &Drag, free: bool) -> Result<Vec<Value>, String> {
    Ok(match d {
        Drag::Move {
            picks, by, dt, copy, ..
        } => {
            let by = move_by(song, picks, *by, free);
            if by == 0.0 && *dt == 0 {
                return Ok(Vec::new());
            }
            let mut ops = Vec::new();
            for (t, c, s0) in picks {
                let Ok((tr, cl)) = pick(song, *t, *c) else { continue };
                let kind = if *copy { "copy" } else { "clip" };
                let mut o = op(kind, tr, cl, fields(&[("start", json!((s0 + by).round()))]));
                if *dt != 0 {
                    // regions keep their kind: audio on audio tracks, MIDI on instrument tracks (the room says so too)
                    let to = t
                        .checked_add_signed(*dt)
                        .and_then(|i| song.tracks.get(i))
                        .ok_or("There is no track there.")?;
                    if to.instrument != tr.instrument {
                        return Err(if tr.instrument {
                            "A MIDI region goes on an instrument track.".to_owned()
                        } else {
                            "Audio goes on an audio track: this one plays an instrument.".to_owned()
                        });
                    }
                    o["to"] = to.id.clone();
                }
                ops.push(o);
            }
            ops
        }
        Drag::Trim { t, c, edge, to } => {
            let (tr, cl) = pick(song, *t, *c)?;
            let p = trimmed(&cl.raw, *edge, snap(song, *to, free), TRIM_MIN);
            if p.start == cl.start && p.length == cl.length {
                return Ok(Vec::new());
            }
            vec![op(
                "clip",
                tr,
                cl,
                fields(&[
                    ("start", json!(p.start)),
                    ("in", json!(p.at)),
                    ("length", json!(p.length)),
                ]),
            )]
        }
        Drag::Fade { t, c, out, to } => {
            let (tr, cl) = pick(song, *t, *c)?;
            let to = snap(song, *to, free);
            let (key, len) = if *out {
                ("fadeOut", (cl.end() - to).clamp(0.0, cl.length - cl.fade_in))
            } else {
                ("fadeIn", (to - cl.start).clamp(0.0, cl.length - cl.fade_out))
            };
            vec![op("clip", tr, cl, fields(&[(key, json!(len.round()))]))]
        }
        Drag::Swipe { t, c, k, x0, x1 } => {
            let (tr, cl) = pick(song, *t, *c)?;
            let grid = if free { 1.0 } else { song.beat() };
            match swipe_comp(&cl.raw, *k, *x0, *x1, grid) {
                Err(TooManyPieces) => return Err("A comp has 32 pieces at most.".into()),
                Ok(comp) if comp.as_ref() == cl.raw.get("comp").filter(|v| !v.is_null()) => Vec::new(),
                Ok(comp) => vec![op("clip", tr, cl, fields(&[("comp", comp.unwrap_or(Value::Null))]))],
            }
        }
        Drag::Cycle { .. } | Drag::Scrub | Drag::Marquee { .. } => Vec::new(),
    })
}

/// The song as a drag in progress will leave it (drawn under the pointer; the core predicts it once it's sent).
pub fn preview(song: &Song, d: &Drag, free: bool) -> Option<Song> {
    let ops = ops_of(song, d, free).ok().filter(|o| !o.is_empty())?;
    let mut out = song.clone();
    for o in &ops {
        let Some((t, c)) = out.find(&o["clip"].to_string()) else {
            continue;
        };
        // a copy: the region stays, a second one lands (its own key: the same element twice otherwise)
        if o["do"] == "copy" {
            let mut cl = out.tracks[t].clips[c].clone();
            cl.key.push_str("+copy");
            cl.start = o["start"].as_f64().unwrap_or(cl.start);
            let to = out.tracks.iter().position(|x| Some(&x.id) == o.get("to")).unwrap_or(t);
            out.tracks[to].clips.push(cl);
            continue;
        }
        // across tracks: the region leaves its row for the one it went to
        if let Some(to) = out
            .tracks
            .iter()
            .position(|x| Some(&x.id) == o.get("to"))
            .filter(|to| *to != t)
        {
            let cl = out.tracks[t].clips.remove(c);
            out.tracks[to].clips.push(cl);
            let c = out.tracks[to].clips.len() - 1;
            out.tracks[to].clips[c].start = o["start"].as_f64().unwrap_or(out.tracks[to].clips[c].start);
            continue;
        }
        let cl = &mut out.tracks[t].clips[c];
        let start = o["start"].as_f64().unwrap_or(cl.start);
        // a trim from the start shifts what file sample each clip sample plays
        if o.get("in").is_some() {
            for s in &mut cl.segs {
                s.off += start - cl.start;
            }
        }
        cl.start = start;
        cl.length = o["length"].as_f64().unwrap_or(cl.length);
        cl.fade_in = o["fadeIn"].as_f64().unwrap_or(cl.fade_in);
        cl.fade_out = o["fadeOut"].as_f64().unwrap_or(cl.fade_out);
    }
    Some(out)
}

/// The regions a marquee touches: samples `[a, b]` across, the rows' y `[y0, y1]` (scroll included) down.
pub fn marquee(song: &Song, rows: &[Row], (a, b): (f64, f64), (y0, y1): (f32, f32)) -> BTreeSet<String> {
    let (a, b, y0, y1) = (a.min(b), a.max(b), y0.min(y1), y0.max(y1));
    song.tracks
        .iter()
        .zip(rows)
        .filter(|(_, r)| r.h > 0.0 && r.y < y1 && r.y + r.base > y0)
        .flat_map(|(t, _)| {
            t.clips
                .iter()
                .filter(|c| c.start < b && c.end() > a)
                .map(|c| c.key.clone())
        })
        .collect()
}
