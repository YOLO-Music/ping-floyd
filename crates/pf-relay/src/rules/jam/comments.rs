//! The `comment` change.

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
use crate::rules::str_of;

use serde_json::{Value, json};

use super::{
    Cx, Extra, HOUR, JAM_COLORS, JAM_COMMENT_CHARS, JAM_COMMENT_TEXT, JAM_COMMENTS, JAM_REPLIES, NOTE_COST, arr,
    by_key_into, chars, clips_of, del, eqv, err, fnum, jam_int, nn, note_clean, numv, replace_at, set, set_f, set_opt,
    tracks_of,
};

// ---------- notes (song comments)

fn comment_chars(all: &[Value]) -> usize {
    all.iter()
        .map(|n| {
            NOTE_COST
                + chars(str_of(n.get("text")))
                + arr(n, "replies")
                    .iter()
                    .map(|x| NOTE_COST + chars(str_of(x.get("text"))))
                    .sum::<usize>()
        })
        .sum()
}

/// Where a note starts on the timeline.
pub fn comment_at(song: &Value, n: &Value) -> f64 {
    let c = n
        .get("clip")
        .and_then(|id| clips_of(song).into_iter().find(|x| eqv(x.get("id"), Some(id))));
    match c {
        Some(c) => fnum(c, "start") + fnum(n, "at"),
        None => fnum(n, "at"),
    }
}

pub(super) fn comment_change(cx: &Cx, msg: &Value, song_next: f64) -> Value {
    let song = cx.song;
    let me = cx.me;
    let now = cx.now;
    let all = arr(song, "comments");
    let ni = msg
        .get("comment")
        .and_then(|id| all.iter().position(|x| eqv(x.get("id"), Some(id))));
    if msg.get("comment").is_some() && ni.is_none() {
        return err("That note is gone.");
    }
    let n = ni.and_then(|i| all.get(i));
    let text = |v: Option<&Value>| {
        v.and_then(Value::as_str)
            .filter(|s| chars(s) <= JAM_COMMENT_TEXT)
            .map(note_clean)
            .filter(|s| !s.is_empty())
    };
    let bad = || err(format!("A note is text up to {JAM_COMMENT_TEXT} characters."));
    let put = |x: Value, more: i64| {
        if more > 0 && comment_chars(all) as i64 + more > JAM_COMMENT_CHARS as i64 {
            return err("This song's notes are full: delete some first.");
        }
        let list: Vec<Value> = match ni {
            Some(i) => replace_at(all, Some(i), x),
            None => [all, std::slice::from_ref(&x)].concat(),
        };
        let mut extra: Extra = vec![("comments", Some(Value::Array(list)))];
        if n.is_none() {
            extra.push(("next", Some(numv(song_next + 1.0))));
        }
        cx.changed(tracks_of(song).to_vec(), extra)
    };
    let (track, clip) = (cx.track(), cx.clip());
    let cost = |t: &str| (NOTE_COST + chars(t)) as i64;
    let Some(n) = n else {
        if all.len() >= JAM_COMMENTS {
            return err(format!(
                "A song holds {JAM_COMMENTS} notes. Delete or resolve some first."
            ));
        }
        let t = text(msg.get("text"));
        let at = jam_int(msg.get("at"), 0.0, HOUR);
        let len = jam_int(Some(nn(msg.get("len")).unwrap_or(&json!(0))), 0.0, HOUR);
        let color = msg.get("color").map(|c| jam_int(Some(c), 0.0, JAM_COLORS as f64 - 1.0));
        let Some(t) = t else { return bad() };
        if color == Some(None) {
            return err("Unknown color.");
        }
        let (Some(at), Some(len)) = (at, len) else {
            return err("That note has no place on the timeline.");
        };
        if msg.get("track").is_some() && track.is_none() {
            return err("That track is gone.");
        }
        if msg.get("clip").is_some() && clip.is_none() {
            return err("That take is gone.");
        }
        let o = clip.map_or(0.0, |c| fnum(c, "start")); // on a region: from its start, so a move takes it along
        let mut x = json!({ "id": numv(song_next), "by": me.name });
        by_key_into(&mut x, me);
        set(&mut x, "ts", Value::from(now));
        set_f(&mut x, "at", at - o);
        if len != 0.0 {
            set_f(&mut x, "len", len);
        }
        if let Some(t) = track {
            set_opt(&mut x, "track", t.get("id").cloned());
        }
        if let Some(c) = clip {
            set_opt(&mut x, "clip", c.get("id").cloned());
        }
        set(&mut x, "text", Value::String(t.clone()));
        if let Some(Some(c)) = color {
            set_f(&mut x, "color", c);
        }
        return if clip.is_some() && at - o < 0.0 {
            err("That note has no place on the timeline.")
        } else {
            put(x, cost(&t))
        };
    };
    if let Some(rv) = msg.get("reply") {
        let Some(t) = text(Some(rv)) else { return bad() };
        if arr(n, "replies").len() >= JAM_REPLIES {
            return err(format!("A note holds {JAM_REPLIES} replies."));
        }
        let mut reply = json!({ "by": me.name });
        by_key_into(&mut reply, me);
        set(&mut reply, "ts", Value::from(now));
        set(&mut reply, "text", Value::String(t.clone()));
        let mut x = n.clone();
        let mut rs = arr(n, "replies").to_vec();
        rs.push(reply);
        set(&mut x, "replies", Value::Array(rs));
        return put(x, cost(&t));
    }
    if let Some(Value::Bool(done)) = msg.get("done") {
        let mut x = n.clone();
        del(&mut x, "done");
        if *done {
            set(&mut x, "done", json!({ "by": me.name, "ts": now }));
        }
        return put(x, 0);
    }
    if !cx.mine(n) {
        return err("Only whoever wrote it (or an admin) can change a note.");
    }
    if msg.get("del") == Some(&Value::Bool(true)) {
        let rest = all
            .iter()
            .enumerate()
            .filter(|(i, _)| Some(*i) != ni)
            .map(|(_, x)| x.clone())
            .collect();
        return cx.changed(tracks_of(song).to_vec(), vec![("comments", Some(Value::Array(rest)))]);
    }
    if msg.get("text").is_none() && msg.get("color").is_none() {
        return err("Unknown note change.");
    }
    let t: Option<String> = if msg.get("text").is_none() {
        n.get("text").and_then(Value::as_str).map(str::to_string)
    } else {
        text(msg.get("text"))
    };
    let color: Option<f64> = match msg.get("color") {
        None => n.get("color").and_then(Value::as_f64),
        Some(Value::Null) => None,
        Some(c) => jam_int(Some(c), 0.0, JAM_COLORS as f64 - 1.0),
    };
    let Some(t) = t.filter(|s| !s.is_empty()) else {
        return bad();
    };
    if matches!(msg.get("color"), Some(c) if !c.is_null()) && color.is_none() {
        return err("Unknown color.");
    }
    let mut x = n.clone();
    del(&mut x, "color");
    set(&mut x, "text", Value::String(t.clone()));
    if let Some(c) = color {
        set_f(&mut x, "color", c);
    }
    set(&mut x, "edited", Value::Bool(true));
    put(x, chars(&t) as i64 - chars(str_of(n.get("text"))) as i64)
}
