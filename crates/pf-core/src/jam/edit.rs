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

/// One undo entry: a clip edit (`before`/`after`: the fields sent), a split/join (`at`: where the second part starts,
/// `whole`: the take before the split, `part`: the second part's id once joined), a move to another track (`track`:
/// the track it left, `part`: the one it went to, `before`/`after`: its start) or a copy (`track`, `clip`: the new
/// region, `at`: its start, `before`: the source's `track`, `clip` and `blob`), or a track moved to another place
/// (`track`: its id, `before`/`after`: its place, `at`; no `clip`), or a group's (see `EditKind`).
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
    Move,
    Copy,
    /// An empty MIDI region made (#1387): `clip` its id, `whole` its place.
    Make,
    Order,
    /// A track group (#672): `track` its number, `before`/`after` what it was (`None`: there was none).
    Group,
    /// Tracks reordered along with a group change: `before`/`after` `{order}`.
    Arrange,
    /// One track's volume, of a group's volume move (`before`/`after` `{gain}`, `at` when).
    Gain,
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
    if matches!(e.kind, EditKind::Group | EditKind::Arrange | EditKind::Gain) {
        return group_step(song, e, dir);
    }
    if e.kind == EditKind::Order {
        let (before, after) = (e.before.as_ref()?, e.after.as_ref()?);
        let (from, to) = if dir == Dir::Undo {
            (after, before)
        } else {
            (before, after)
        };
        let at = |m: &Map<String, Value>| m.get("at")?.as_u64().and_then(|i| usize::try_from(i).ok());
        let mut ids: Vec<Value> = list(song, "tracks")
            .iter()
            .filter_map(|t| get(t, "id").cloned())
            .collect();
        let (from, to) = (at(from)?, at(to)?);
        // still where it was put, and there's still such a place
        if !same(ids.get(from), Some(&e.track)) || to >= ids.len() {
            return None;
        }
        let id = ids.remove(from);
        ids.insert(to, id);
        return Some(json!({ "do": "order", "tracks": ids }));
    }
    if e.kind == EditKind::Move {
        let dest = e.part.as_ref()?;
        let (before, after) = (e.before.as_ref()?, e.after.as_ref()?);
        let (on, to, want, put) = if dir == Dir::Undo {
            (dest, &e.track, after, before)
        } else {
            (&e.track, dest, before, after)
        };
        let (clips, ci) = find(song, on, &e.clip)?;
        if !want.iter().all(|(k, v)| deep_eq(&field(&clips[ci], k), v)) {
            return None;
        }
        let mut m = Map::new();
        m.insert("do".to_owned(), json!("clip"));
        m.insert("track".to_owned(), on.clone());
        m.insert("clip".to_owned(), e.clip.clone());
        m.insert("to".to_owned(), to.clone());
        m.extend(put.clone());
        return Some(Value::Object(m));
    }
    if e.kind == EditKind::Make {
        let whole = e.whole?;
        if dir == Dir::Redo {
            list(song, "tracks")
                .iter()
                .find(|t| same(get(t, "id"), Some(&e.track)))?;
            return Some(json!({
                "do": "midi", "track": e.track, "start": super::js::n(whole.start),
                "length": super::js::n(whole.length), "notes": [],
            }));
        }
        // still as it was made: a friend may have drawn in it since
        let (clips, ci) = find(song, &e.track, &e.clip)?;
        let c = &clips[ci];
        if !list(c, "notes").is_empty() || nan(c, "start") != whole.start || nan(c, "length") != whole.length {
            return None;
        }
        return Some(json!({ "do": "delclip", "track": e.track, "clip": e.clip }));
    }
    if e.kind == EditKind::Copy {
        let (at, src) = (e.at?, e.before.as_ref()?);
        let mut m = Map::new();
        if dir == Dir::Undo {
            // the new region, still on its file where it was put: another's pick of the same id is left alone
            let (clips, ci) = find(song, &e.track, &e.clip)?;
            if num(&clips[ci], "start") != Some(at) || !same(get(&clips[ci], "blob"), src.get("blob")) {
                return None;
            }
            m.insert("do".to_owned(), json!("delclip"));
            m.insert("track".to_owned(), e.track.clone());
            m.insert("clip".to_owned(), e.clip.clone());
        } else {
            let (track, clip) = (src.get("track")?, src.get("clip")?);
            find(song, track, clip)?;
            m.insert("do".to_owned(), json!("copy"));
            m.insert("track".to_owned(), track.clone());
            m.insert("clip".to_owned(), clip.clone());
            m.insert("start".to_owned(), super::js::n(at));
            m.insert("to".to_owned(), e.track.clone());
        }
        return Some(Value::Object(m));
    }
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

fn group_of(song: &Value, id: &Value) -> Option<Map<String, Value>> {
    let g = list(song, "groups").iter().find(|g| same(get(g, "id"), Some(id)))?;
    let mut g = g.as_object()?.clone();
    g.remove("id");
    Some(g)
}

fn order_of(song: &Value) -> Vec<Value> {
    list(song, "tracks")
        .iter()
        .filter_map(|t| get(t, "id").cloned())
        .collect()
}

fn one(k: &str, v: Value) -> Map<String, Value> {
    Map::from_iter([(k.to_owned(), v)])
}

/// The undo entries of a change to the song's groups, from the song before and after it.
pub fn group_edits(a: &Value, b: &Value) -> Vec<Edit> {
    let entry = |kind, track: Value, before, after| Edit {
        kind,
        track,
        clip: Value::Null,
        before,
        after,
        at: None,
        whole: None,
        part: None,
    };
    let mut ids: Vec<&Value> = Vec::new();
    for id in [a, b]
        .iter()
        .flat_map(|s| list(s, "groups"))
        .filter_map(|g| get(g, "id"))
    {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    let mut out: Vec<Edit> = ids
        .into_iter()
        .filter_map(|id| {
            let (x, y) = (group_of(a, id), group_of(b, id));
            (x != y).then(|| entry(EditKind::Group, id.clone(), x, y))
        })
        .collect();
    let (x, y) = (order_of(a), order_of(b));
    if x != y {
        let (x, y) = (Some(one("order", x.into())), Some(one("order", y.into())));
        out.push(entry(EditKind::Arrange, Value::Null, x, y));
    }
    out
}

fn group_step(song: &Value, e: &Edit, dir: Dir) -> Option<Value> {
    let (from, to) = if dir == Dir::Undo {
        (&e.after, &e.before)
    } else {
        (&e.before, &e.after)
    };
    match e.kind {
        EditKind::Arrange => {
            let order = |m: &Option<Map<String, Value>>| m.as_ref()?.get("order")?.as_array().cloned();
            (order_of(song) == order(from)?).then(|| json!({ "do": "order", "tracks": order(to) }))
        }
        EditKind::Gain => {
            let t = list(song, "tracks")
                .iter()
                .find(|t| same(get(t, "id"), Some(&e.track)))?;
            let gain = |m: &Option<Map<String, Value>>| m.as_ref()?.get("gain").cloned();
            same(Some(&field(t, "gain")), gain(from).as_ref())
                .then(|| json!({ "do": "track", "track": e.track, "gain": gain(to) }))
        }
        _ => {
            if group_of(song, &e.track) != *from {
                return None;
            }
            let mut m = to.clone().unwrap_or_else(|| {
                // there was none before: ungroup
                Map::from_iter([("tracks".to_owned(), json!([]))])
            });
            m.insert("do".to_owned(), json!("group"));
            m.insert("group".to_owned(), e.track.clone());
            Some(Value::Object(m))
        }
    }
}

/// What `remap_part` needs to find a split's new second part in the room's reply.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PartRef {
    pub part: Value,
    pub track: Value,
    /// Null: an empty MIDI region made, `part` its guessed id.
    pub clip: Value,
    pub at: f64,
    /// A copy: the track it lands on (`track`/`clip` are its source).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dest: Option<Value>,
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
            dest: None,
        }),
        Some("copy") => copy_ref(e, msg),
        Some("midi") => make_ref(e),
        _ => None,
    }
}

/// A copy sent (a paste, or a redo of one): its new region's id is the room's to give, so entries naming the old one
/// are pointed at it once it shows.
pub fn copy_ref(e: &Edit, msg: &Value) -> Option<PartRef> {
    Some(PartRef {
        part: e.clip.clone(),
        track: get(msg, "track")?.clone(),
        clip: get(msg, "clip")?.clone(),
        at: num(msg, "start")?,
        dest: Some(get(msg, "to").or_else(|| get(msg, "track"))?.clone()),
    })
}

/// The undo entry for `msg`'s empty MIDI region on `track`, `id` its guessed id.
pub fn make_edit(track: &Value, id: Value, msg: &Value) -> Edit {
    Edit {
        kind: EditKind::Make,
        track: track.clone(),
        clip: id,
        before: None,
        after: None,
        at: None,
        whole: Some(Whole {
            start: nan(msg, "start"),
            length: nan(msg, "length"),
        }),
        part: None,
    }
}

/// [`copy_ref`] for an empty MIDI region.
pub fn make_ref(e: &Edit) -> Option<PartRef> {
    Some(PartRef {
        part: e.clip.clone(),
        track: e.track.clone(),
        clip: Value::Null,
        at: e.whole?.start,
        dest: None,
    })
}

/// The MIDI region of mine that `r` asked for: ids count up, so it has the guessed one or a later.
fn made<'a>(song: &'a Value, r: &PartRef) -> Option<&'a Value> {
    let t = list(song, "tracks")
        .iter()
        .find(|t| same(get(t, "id"), Some(&r.track)))?;
    let id = list(t, "clips")
        .iter()
        .filter(|c| get(c, "notes").is_some() && num(c, "start") == Some(r.at))
        .filter_map(|c| get(c, "id"))
        .find(|id| id.as_f64() >= r.part.as_f64() && list(song, "mine").iter().any(|m| same(Some(m), Some(id))))?;
    Some(id)
}

/// Entries naming the old part name the new one: true once that part is in the song.
pub fn remap_part(song: &Value, r: &PartRef, stacks: &mut [&mut Vec<Edit>]) -> bool {
    if r.clip.is_null() {
        let id = made(song, r);
        if let Some(id) = id {
            rename(stacks, &r.part, id);
        }
        return id.is_some();
    }
    let Some((clips, ci)) = find(song, &r.track, &r.clip) else {
        return false;
    };
    let c = &clips[ci];
    let (on, skip) = match &r.dest {
        Some(d) => {
            let Some(t) = list(song, "tracks").iter().find(|t| same(get(t, "id"), Some(d))) else {
                return false;
            };
            (list(t, "clips"), get(c, "id"))
        }
        None => (clips, None),
    };
    let Some(b) = on.iter().enumerate().find(|(i, x)| {
        (r.dest.is_some() || *i != ci)
            && !(skip.is_some() && same(get(x, "id"), skip))
            && same(get(x, "blob"), get(c, "blob"))
            && num(x, "start") == Some(r.at)
    }) else {
        return false;
    };
    rename(stacks, &r.part, get(b.1, "id").unwrap_or(&Value::Null));
    true
}

fn rename(stacks: &mut [&mut Vec<Edit>], old: &Value, new: &Value) {
    for e in stacks.iter_mut().flat_map(|s| s.iter_mut()) {
        if same(Some(&e.clip), Some(old)) {
            e.clip = new.clone();
        }
    }
}
