//! Editing helpers from renderer/jam-pass.ts: a trim's window, and undo/redo of your own edits (an entry is the message
//! that takes it back, or nothing when someone changed that take since: their edit is never undone).

// A line-for-line port of JavaScript: its exact float compares, its short names and its long switch stay as they are, so
// the two read side by side (and the fixtures hold them equal).
#![allow(
    clippy::float_cmp,
    clippy::many_single_char_names,
    clippy::too_many_lines,
    clippy::cast_possible_wrap
)]

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::js::{deep_eq, get, list, nan, num, round, same, truthy};
use super::pass::Pass;

/// One undo entry: a clip edit (`before`/`after`: the fields sent) or a split/join (`at`: where the second part starts,
/// `whole`: the take before the split, `part`: the second part's id once joined).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Edit {
    pub kind: EditKind,
    pub track: Value,
    pub clip: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<Map<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<Map<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub whole: Option<Whole>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EditKind {
    Clip,
    Split,
    Join,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Whole {
    pub start: f64,
    pub length: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    Undo,
    Redo,
}

/// Which edge a trim drags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Start,
    End,
}

/// A clip's window with one edge dragged to sample `to`, bounded by what was recorded (a loop take's playing pass, else
/// the file as far as the room knows it), never before the song, never shorter than `min`.
pub fn trimmed(c: &Value, edge: Edge, to: f64, min: f64) -> Pass {
    let (start, at, length) = (nan(c, "start"), nan(c, "in"), nan(c, "length"));
    let lane = num(c, "lane")
        .filter(|k| *k >= 0.0 && k.fract() == 0.0)
        .and_then(|k| get(c, "lanes").and_then(|l| l.get(k as usize)))
        .filter(|l| truthy(Some(l)));
    let end = start + length;
    let min = min.min(length);
    let midi = truthy(get(c, "notes"));
    // a MIDI region renders anew: any length, and its start may go back past its bounce
    let lo = if midi {
        f64::NEG_INFINITY
    } else {
        lane.map_or(0.0, |l| at.min(nan(l, "in")))
    };
    let hi = if midi {
        f64::INFINITY
    } else {
        match lane {
            Some(l) => (at + length).max(nan(l, "in") + nan(l, "length")),
            None => num(c, "end").unwrap_or(at + length),
        }
    };
    match edge {
        Edge::Start => {
            let s = round((end - min).min(to.max(0.0).max(start - (at - lo))));
            Pass {
                start: s,
                at: at + s - start,
                length: end - s,
            }
        }
        Edge::End => Pass {
            start,
            at,
            length: round(min.max((to - start).min(hi - at))),
        },
    }
}

/// A field as an edit reads it: gain 1, comp none, notes none and the rest 0 when unset.
fn field(c: &Value, k: &str) -> Value {
    match get(c, k).filter(|v| !v.is_null()) {
        Some(v) => v.clone(),
        None => match k {
            "gain" => json!(1),
            "comp" => Value::Null,
            "notes" => json!([]),
            _ => json!(0),
        },
    }
}

fn fields(c: &Value, keys: &[&str]) -> Map<String, Value> {
    keys.iter().map(|k| ((*k).to_owned(), field(c, k))).collect()
}

/// The undo entry for a clip edit `change` sent for clip `c` on track `track` (`was`: the clip before, when not `c`).
pub fn clip_edit(track: &Value, c: &Value, change: &Map<String, Value>, was: Option<&Value>) -> Edit {
    let was = was.unwrap_or(c);
    let keys: Vec<&str> = change.keys().map(String::as_str).collect();
    let mut before = fields(was, &keys);
    if change.contains_key("lane") {
        before.extend(fields(was, &["start", "in", "length"])); // a pick may cut or shift a trimmed window
    }
    if truthy(get(was, "comp")) && ["in", "length", "lane"].iter().any(|k| change.contains_key(*k)) {
        before.insert("comp".to_owned(), was["comp"].clone()); // the room cuts or clears it
    }
    let after = fields(&Value::Object(change.clone()), &keys);
    Edit {
        kind: EditKind::Clip,
        track: track.clone(),
        clip: get(c, "id").cloned().unwrap_or(Value::Null),
        before: Some(before),
        after: Some(after),
        at: None,
        whole: None,
        part: None,
    }
}

/// One take folder (the room won't join parts whose lanes differ).
pub fn same_lanes(a: &Value, b: &Value) -> bool {
    let lanes = |c: &Value| get(c, "lanes").filter(|v| !v.is_null()).cloned().unwrap_or(Value::Null);
    deep_eq(&lanes(a), &lanes(b))
}

fn find<'a>(song: &'a Value, track: &Value, clip: &Value) -> Option<(&'a [Value], usize)> {
    let t = list(song, "tracks").iter().find(|t| same(get(t, "id"), Some(track)))?;
    let clips = list(t, "clips");
    Some((clips, clips.iter().position(|c| same(get(c, "id"), Some(clip)))?))
}

/// The message that takes `e` back (undo) or again (redo), or `None` when the take changed since.
pub fn edit_step(song: &Value, e: &Edit, dir: Dir) -> Option<Value> {
    let (clips, ci) = find(song, &e.track, &e.clip)?;
    let c = &clips[ci];
    let is = |want: &Map<String, Value>| want.iter().all(|(k, v)| deep_eq(&field(c, k), v));
    let mut head = Map::new();
    head.insert("do".to_owned(), json!("clip"));
    head.insert("track".to_owned(), e.track.clone());
    head.insert("clip".to_owned(), e.clip.clone());
    if e.kind == EditKind::Clip {
        let (before, after) = (e.before.as_ref()?, e.after.as_ref()?);
        let (from, to) = if dir == Dir::Undo {
            (after, before)
        } else {
            (before, after)
        };
        if !is(from) {
            return None;
        }
        head.extend(to.clone());
        return Some(Value::Object(head));
    }
    let whole = e.whole?;
    if (e.kind == EditKind::Split) == (dir == Dir::Redo) {
        let mut w = Map::new();
        w.insert("start".to_owned(), json!(whole.start));
        w.insert("length".to_owned(), json!(whole.length));
        if !is(&w) {
            return None;
        }
        head.insert("do".to_owned(), json!("split"));
        head.insert("at".to_owned(), e.at.map_or(Value::Null, super::js::n));
        return Some(Value::Object(head));
    }
    // the second part: the same file right after it on the timeline and in the file, no fade at the seam, the same gain
    let at = e.at?;
    let (start, length, cin) = (nan(c, "start"), nan(c, "length"), nan(c, "in"));
    let gain = |x: &Value| num(x, "gain").unwrap_or(1.0);
    if start != whole.start || start + length != at || truthy(get(c, "fadeOut")) {
        return None;
    }
    let b = clips.iter().enumerate().find(|(i, x)| {
        *i != ci
            && same(get(x, "blob"), get(c, "blob"))
            && num(x, "start") == Some(at)
            && num(x, "in") == Some(cin + length)
            && !truthy(get(x, "fadeIn"))
            && gain(x) == gain(c)
            && same_lanes(x, c)
    })?;
    head.insert("do".to_owned(), json!("join"));
    head.insert("with".to_owned(), get(b.1, "id").cloned().unwrap_or(Value::Null));
    Some(Value::Object(head))
}

/// What `remap_part` needs to find a split's new second part in the room's reply.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PartRef {
    pub part: Value,
    pub track: Value,
    pub clip: Value,
    pub at: f64,
}

/// Sending a step: a join remembers the part it removes; a split that brings one back gets a new id from the room.
pub fn step_sent(e: &mut Edit, msg: &Value) -> Option<PartRef> {
    match get(msg, "do").and_then(Value::as_str) {
        Some("join") => {
            e.part = get(msg, "with").cloned();
            None
        }
        Some("split") => Some(PartRef {
            part: e.part.clone()?,
            track: e.track.clone(),
            clip: e.clip.clone(),
            at: e.at?,
        }),
        _ => None,
    }
}

/// Entries naming the old part name the new one: true once that part is in the song.
pub fn remap_part(song: &Value, r: &PartRef, stacks: &mut [&mut Vec<Edit>]) -> bool {
    let Some((clips, ci)) = find(song, &r.track, &r.clip) else {
        return false;
    };
    let c = &clips[ci];
    let Some(b) = clips
        .iter()
        .enumerate()
        .find(|(i, x)| *i != ci && same(get(x, "blob"), get(c, "blob")) && num(x, "start") == Some(r.at))
    else {
        return false;
    };
    let id = get(b.1, "id").cloned().unwrap_or(Value::Null);
    for e in stacks.iter_mut().flat_map(|s| s.iter_mut()) {
        if same(Some(&e.clip), Some(&r.part)) {
            e.clip = id.clone();
        }
    }
    true
}
