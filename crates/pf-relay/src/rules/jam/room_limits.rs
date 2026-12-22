//! The files songs hold, and what a room, a member and a song may hold.

#![allow(
    missing_docs,
    clippy::too_many_lines,
    clippy::float_cmp,
    clippy::similar_names,
    clippy::many_single_char_names,
    clippy::needless_pass_by_value,
    clippy::items_after_statements,
    clippy::type_complexity,
    clippy::too_many_arguments,
    clippy::unnecessary_wraps,
    clippy::collapsible_if,
    clippy::collapsible_else_if,
    clippy::manual_clamp,
    clippy::cast_possible_wrap,
    clippy::option_option,
    clippy::chunks_exact_to_as_chunks,
    clippy::doc_markdown,
    clippy::map_unwrap_or,
    clippy::single_match_else
)]
use crate::rules::Who;

use serde_json::Value;
use std::collections::{HashMap, HashSet};

use super::{JamCaps, clips_of, eqv, fnum, is_midi, js_max, js_round, lanes_of, nn, set, set_f, truthy};

pub(super) fn mb(n: f64) -> String {
    format!("{} MB", js_round(n / 1_048_576.0) as i64)
}

fn gb(n: f64) -> String {
    format!("{} GB", js_round(n / 1_073_741_824.0) as i64)
}

pub(super) fn restale(c: &Value) -> Value {
    if !is_midi(c) {
        return c.clone();
    }
    let mut n = c.clone();
    let v = nn(c.get("v")).and_then(Value::as_f64).unwrap_or(0.0);
    set_f(&mut n, "v", v + 1.0);
    set(&mut n, "stale", Value::Bool(true));
    n
}

// ---------- files and caps

/// Every file a clip plays, one per blob (a retake lane's own entry over the window's).
pub(super) fn files_of(c: &Value) -> Vec<Value> {
    let mut all: Vec<&Value> = vec![c];
    all.extend(lanes_of(c));
    uniq_by_blob(all.into_iter().filter(|x| truthy(x.get("blob"))).cloned().collect())
}

fn blob_key(x: &Value) -> Option<String> {
    x.get("blob").map(Value::to_string)
}

/// A JS `Map` keyed by blob: the first key's place, the last value.
fn uniq_by_blob(items: Vec<Value>) -> Vec<Value> {
    let mut out: Vec<Value> = vec![];
    let mut at: HashMap<Option<String>, usize> = HashMap::new();
    for x in items {
        let k = blob_key(&x);
        if let Some(&p) = at.get(&k) {
            if let Some(slot) = out.get_mut(p) {
                *slot = x;
            }
        } else {
            at.insert(k, out.len());
            out.push(x);
        }
    }
    out
}

fn files_in<'a>(songs: impl Iterator<Item = &'a Value>) -> Vec<Value> {
    songs
        .flat_map(|s| clips_of(s).into_iter().flat_map(files_of).collect::<Vec<_>>())
        .collect()
}

/// Every file the room's songs play.
pub fn jam_files(songs: &[Value]) -> Vec<Value> {
    files_in(songs.iter())
}

/// What deleting `gone` frees, given the songs after the change: `(freed, trash)` blob ids no clip or lane still plays.
pub(super) fn freed_of<'a>(gone: &[Value], songs: impl Iterator<Item = &'a Value>) -> (Vec<Value>, Vec<Value>) {
    let used: HashSet<Option<String>> = files_in(songs).iter().map(blob_key).collect();
    let free = uniq_by_blob(gone.iter().filter(|c| !used.contains(&blob_key(c))).cloned().collect());
    let pick = |drive: bool| {
        free.iter()
            .filter(|c| truthy(c.get("drive")) == drive)
            .map(|c| c.get("blob").cloned().unwrap_or(Value::Null))
            .collect()
    };
    (pick(false), pick(true))
}

pub(super) fn segments_of(song: &Value) -> f64 {
    clips_of(song)
        .iter()
        .map(|c| {
            let n = c.get("comp").and_then(Value::as_array).map_or(0, Vec::len);
            if n == 0 { 1.0 } else { n as f64 }
        })
        .sum()
}

pub(super) fn end_of(c: &Value, blob: Option<&Value>) -> f64 {
    let blob = blob.or_else(|| c.get("blob"));
    let own = if eqv(blob, c.get("blob")) {
        nn(c.get("end"))
            .and_then(Value::as_f64)
            .unwrap_or_else(|| fnum(c, "in") + fnum(c, "length"))
    } else {
        0.0
    };
    js_max(
        std::iter::once(own).chain(
            lanes_of(c)
                .iter()
                .filter(|l| eqv(nn(l.get("blob")).or_else(|| c.get("blob")), blob))
                .map(|l| fnum(l, "in") + fnum(l, "length")),
        ),
    )
}

/// Bytes stored in the room (or by one name); a blob several clips play counts once; riffs in chat too.
pub fn jam_used(songs: &[Value], by: Option<&str>, riffs: &[Value], drive: bool) -> f64 {
    used_in(songs.iter(), by, riffs, drive)
}

fn used_in<'a>(songs: impl Iterator<Item = &'a Value>, by: Option<&str>, riffs: &[Value], drive: bool) -> f64 {
    let mut all = files_in(songs);
    all.extend(riffs.iter().cloned());
    uniq_by_blob(all)
        .iter()
        .filter(|f| {
            truthy(f.get("drive")) == drive && by.is_none_or(|b| f.get("by").and_then(Value::as_str) == Some(b))
        })
        .map(|f| nn(f.get("size")).and_then(Value::as_f64).unwrap_or(0.0))
        .sum()
}

pub(super) fn room_check<'a>(
    songs: impl Iterator<Item = &'a Value> + Clone,
    size: f64,
    name: Option<&str>,
    caps: &JamCaps,
) -> Option<String> {
    if caps.drive {
        if used_in(songs.clone(), None, &caps.kept, true) + size > caps.drive_max {
            return Some(format!(
                "The room's Google Drive is full ({} for the room): delete some takes or kept files first.",
                gb(caps.drive_max)
            ));
        }
        if used_in(songs, name, &caps.kept, true) + size > caps.drive_max / 2.0 {
            return Some(format!(
                "You have {} in the room's Google Drive: delete some of yours first.",
                gb(caps.drive_max / 2.0)
            ));
        }
        return None;
    }
    if used_in(songs.clone(), None, &caps.riffs, false) + size > caps.room_max {
        return Some(format!(
            "The room is full ({} of recordings): delete a song or some takes first.",
            mb(caps.room_max)
        ));
    }
    if used_in(songs, name, &caps.riffs, false) + size > caps.member_max {
        return Some(format!(
            "You have {} of recordings in this room: delete some of yours first.",
            mb(caps.member_max)
        ));
    }
    None
}

/// The room's and the member's budgets for `size` more bytes: an error message, or `None`.
pub fn jam_room(songs: &[Value], size: f64, me: &Who, caps: &JamCaps) -> Option<String> {
    room_check(songs.iter(), size, Some(me.name.as_str()), caps)
}
