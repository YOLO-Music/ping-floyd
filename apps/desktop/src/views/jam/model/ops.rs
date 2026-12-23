//! The edits the keys and menus send, as the room takes them.
use super::{Clip, Song, TRIM_MIN, Track, arr, f};
use pf_core::jam::edit::{Edge, trimmed};
use pf_core::jam::rules::GAIN_MAX;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

pub(super) fn op(kind: &str, t: &Track, c: &Clip, more: Map<String, Value>) -> Value {
    let mut m = Map::new();
    m.insert("do".into(), json!(kind));
    m.insert("track".into(), t.id.clone());
    m.insert("clip".into(), c.id.clone());
    m.extend(more);
    Value::Object(m)
}

pub(super) fn fields(kv: &[(&str, Value)]) -> Map<String, Value> {
    kv.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect()
}

pub(super) fn pick(song: &Song, t: usize, c: usize) -> Result<(&Track, &Clip), String> {
    let tr = song.tracks.get(t).ok_or("That track is gone.")?;
    Ok((tr, tr.clips.get(c).ok_or("That take is gone.")?))
}

/// The selected regions, in song order.
pub fn picked<'a>(song: &'a Song, sel: &BTreeSet<String>) -> Vec<(&'a Track, &'a Clip)> {
    song.tracks
        .iter()
        .flat_map(|t| t.clips.iter().filter(|c| sel.contains(&c.key)).map(move |c| (t, c)))
        .collect()
}

/// Where copied regions land: each on its own track, the first at `at`, the others as far after it as they were.
pub fn pasted(copied: &[(Value, Value)], at: f64) -> Vec<(Value, Value, f64)> {
    let low = copied.iter().map(|(_, c)| f(c, "start")).fold(f64::INFINITY, f64::min);
    copied
        .iter()
        .map(|(t, c)| (t.clone(), c.clone(), (at.max(0.0) + f(c, "start") - low).round()))
        .collect()
}

/// The track with id `id` as the song has it.
pub fn track_raw(song: &Value, id: &Value) -> Option<Value> {
    arr(song, "tracks").iter().find(|t| t.get("id") == Some(id)).cloned()
}

/// A track's volume (dB; −60 is silence) as the song's op, within the room's 0…2.
pub fn volume_op(t: &Track, db: f64) -> Value {
    let g = if db <= -60.0 {
        0.0
    } else {
        10f64.powf(db / 20.0).min(2.0)
    };
    json!({ "do": "track", "track": t.id, "gain": (g * 1e4).round() / 1e4 })
}

/// A track's pan as the song's op: −1 … 1 in hundredths (the room's range).
pub fn pan_op(t: &Track, pan: f64) -> Value {
    json!({ "do": "track", "track": t.id, "pan": (pan.clamp(-1.0, 1.0) * 100.0).round() / 100.0 })
}

/// A track's pan as its readout says it: C, L30 or R30 (percent).
pub fn pan_text(pan: f64) -> String {
    let p = (pan * 100.0).round() as i32;
    match p {
        0 => "C".into(),
        p if p < 0 => format!("L{}", -p),
        p => format!("R{p}"),
    }
}

/// A track's volume in dB (−60 for silence).
pub fn volume_db(t: &Track) -> f64 {
    if t.gain <= 0.001 { -60.0 } else { 20.0 * t.gain.log10() }
}

/// S / Ctrl+T: split each selected region the playhead is inside.
pub fn split_ops(song: &Song, sel: &BTreeSet<String>, at: f64) -> Vec<Value> {
    let at = at.round();
    picked(song, sel)
        .into_iter()
        .filter(|(_, c)| at > c.start && at < c.end())
        .map(|(t, c)| op("split", t, c, fields(&[("at", json!(at))])))
        .collect()
}

/// Ctrl+J: join each selected region with the next part on its track that starts where it ends.
pub fn join_ops(song: &Song, sel: &BTreeSet<String>) -> Vec<Value> {
    picked(song, sel)
        .into_iter()
        .filter_map(|(t, c)| {
            let next = t.clips.iter().find(|n| n.key != c.key && n.start == c.end())?;
            Some(op("join", t, c, fields(&[("with", next.id.clone())])))
        })
        .collect()
}

/// ← → on the selection: a beat, Shift a bar, Alt 10 ms (sent at once: the core coalesces a run of nudges).
pub fn nudge_ops(song: &Song, sel: &BTreeSet<String>, by: f64) -> Vec<Value> {
    let all = picked(song, sel);
    let low = all.iter().map(|(_, c)| c.start).fold(f64::INFINITY, f64::min);
    let by = by.max(-low).round();
    if by == 0.0 {
        return Vec::new();
    }
    all.into_iter()
        .map(|(t, c)| op("clip", t, c, fields(&[("start", json!((c.start + by).round()))])))
        .collect()
}

/// One region's edge trimmed to `to` (the take under it stays put); nothing when that changes nothing.
pub(super) fn trim_op(t: &Track, c: &Clip, edge: Edge, to: f64) -> Option<Value> {
    let p = trimmed(&c.raw, edge, to, TRIM_MIN);
    (p.start != c.start || p.length != c.length).then(|| {
        let more = fields(&[
            ("start", json!(p.start)),
            ("in", json!(p.at)),
            ("length", json!(p.length)),
        ]);
        op("clip", t, c, more)
    })
}

/// "Trim start / end to the playhead", on the selection.
pub fn trim_ops(song: &Song, sel: &BTreeSet<String>, edge: Edge, at: f64) -> Vec<Value> {
    picked(song, sel)
        .into_iter()
        .filter_map(|(t, c)| trim_op(t, c, edge, at.round()))
        .collect()
}

/// "Move to the playhead": the selection's first region to `at`, the others as far after it as they were.
pub fn move_ops(song: &Song, sel: &BTreeSet<String>, at: f64) -> Vec<Value> {
    let low = picked(song, sel)
        .iter()
        .map(|(_, c)| c.start)
        .fold(f64::INFINITY, f64::min);
    nudge_ops(song, sel, at - low)
}

/// The selection's gain moved by `db` (none: back to 0 dB), within the room's −60…+12 dB.
pub fn gain_ops(song: &Song, sel: &BTreeSet<String>, db: Option<f64>) -> Vec<Value> {
    picked(song, sel)
        .into_iter()
        .filter_map(|(t, c)| {
            let g = db.map_or(1.0, |d| {
                let now = (c.db() + d).clamp(-60.0, 20.0 * GAIN_MAX.log10());
                10f64.powf(now / 20.0)
            });
            let g = (g * 1e6).round() / 1e6;
            (g != c.gain).then(|| op("clip", t, c, fields(&[("gain", json!(g))])))
        })
        .collect()
}

/// The selection's fade in or out moved by `by` samples.
pub fn fade_ops(song: &Song, sel: &BTreeSet<String>, out: bool, by: f64) -> Vec<Value> {
    picked(song, sel)
        .into_iter()
        .filter_map(|(t, c)| {
            let (key, now, other) = if out {
                ("fadeOut", c.fade_out, c.fade_in)
            } else {
                ("fadeIn", c.fade_in, c.fade_out)
            };
            let to = (now + by).clamp(0.0, c.length - other).round();
            (to != now).then(|| op("clip", t, c, fields(&[(key, json!(to))])))
        })
        .collect()
}

/// Delete: the selection (the rules refuse what isn't yours, with their words).
pub fn delete_ops(song: &Song, sel: &BTreeSet<String>) -> Vec<Value> {
    picked(song, sel)
        .into_iter()
        .map(|(t, c)| op("delclip", t, c, Map::new()))
        .collect()
}

/// A lane's ×: delete that pass (the room lets only its recorder, or an admin, and keeps one).
pub fn dellane_op(t: &Track, c: &Clip, k: usize) -> Value {
    op("dellane", t, c, fields(&[("lane", json!(k))]))
}

/// Whether lane `k` of `c` is mine, by the song's `mine` list (today's canDelLane): its own file when it names a
/// maker, else the clip.
pub fn lane_mine(src: &Value, c: &Clip, k: usize, admin: bool) -> bool {
    if admin {
        return true;
    }
    let l = &c.raw["lanes"][k];
    let own = l.get("by").and_then(Value::as_str).is_some_and(|b| !b.is_empty());
    let x = if own { l.get("blob") } else { c.raw.get("id") };
    x.is_some_and(|x| arr(src, "mine").contains(x))
}

/// A take folder's lane header: that whole pass plays.
pub fn lane_op(song: &Song, t: usize, c: usize, k: usize) -> Option<Value> {
    let (tr, cl) = pick(song, t, c).ok()?;
    (!cl.comp.is_empty() || cl.lane.unwrap_or(0) != k).then(|| op("clip", tr, cl, fields(&[("lane", json!(k))])))
}

/// A track's M lamp (the song's mute, for everyone).
pub fn mute_op(t: &Track) -> Value {
    json!({ "do": "track", "track": t.id, "mute": !t.mute })
}
