//! What each member is shown: the list, a song and the record locks.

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
use crate::rules::{Who, my_key};

use serde_json::{Value, json};

use super::{JAM_LOCK_MS, JamMember, Lock, arr, byk, clips_of, copy_key, lanes_of, nn, set, tracks_of, truthy};

// ---------- lists and views

/// `welcome.jams` and `{ t: 'jams' }`: the list, without the tracks.
pub fn jam_list(songs: &[Value]) -> Value {
    Value::Array(
        songs
            .iter()
            .map(|s| {
                let mut o = json!({});
                for k in ["id", "name", "bpm", "beats", "by", "ts", "changed"] {
                    copy_key(&mut o, s, k);
                }
                set(&mut o, "trackCount", Value::from(tracks_of(s).len()));
                o
            })
            .collect(),
    )
}

fn strip_by_key(v: &Value) -> Value {
    match v {
        Value::Object(m) => Value::Object(
            m.iter()
                .filter(|(k, _)| k.as_str() != "byKey")
                .map(|(k, x)| (k.clone(), strip_by_key(x)))
                .collect(),
        ),
        Value::Array(a) => Value::Array(a.iter().map(strip_by_key).collect()),
        other => other.clone(),
    }
}

/// The song without any `byKey` (#317), made once per broadcast.
pub fn jam_shown(song: &Value) -> Value {
    strip_by_key(song)
}

/// A song as member `me` gets it: `shown` plus `mine` (the ids of what me made).
pub fn jam_song_for(song: &Value, me: &Who, shown: &Value) -> Value {
    let mut items: Vec<&Value> = vec![song];
    items.extend(tracks_of(song));
    let clips = clips_of(song);
    items.extend(clips.iter().copied());
    items.extend(clips.iter().flat_map(|c| lanes_of(c).iter()));
    items.extend(arr(song, "comments"));
    let mine: Vec<Value> = items
        .into_iter()
        .filter(|x| {
            if let Some(k) = byk(x) {
                my_key(Some(k), me)
            } else {
                truthy(x.get("by")) && x.get("by").and_then(Value::as_str) == Some(me.name.as_str())
            }
        })
        .map(|x| {
            nn(x.get("id"))
                .or_else(|| nn(x.get("blob")))
                .cloned()
                .unwrap_or(Value::Null)
        })
        .collect();
    let mut out = shown.clone();
    set(&mut out, "mine", Value::Array(mine));
    out
}

/// The live record locks among the members (an expired lock frees edits).
pub fn jam_locks_of(members: &[JamMember], now: u64) -> Vec<Lock> {
    members
        .iter()
        .filter_map(|m| {
            let l = m.jam_lock.as_ref()?;
            ((i128::from(now) - i128::from(l.since)) < i128::from(JAM_LOCK_MS)).then(|| Lock {
                id: m.id,
                name: m.name.clone(),
                song: l.song.clone(),
                tracks: l.tracks.clone(),
                takes: l.takes.unwrap_or(0),
            })
        })
        .collect()
}

/// The roster's `rec` (the song a member records in) and `recTracks`: `{}` when not recording.
pub fn rec_of(m: &JamMember, now: u64) -> Value {
    match &m.jam_lock {
        Some(l) if (i128::from(now) - i128::from(l.since)) < i128::from(JAM_LOCK_MS) => {
            let mut o = json!({ "rec": l.song });
            if let Some(t) = &l.tracks {
                set(&mut o, "recTracks", Value::Array(t.clone()));
            }
            o
        }
        _ => json!({}),
    }
}
