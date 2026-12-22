//! The `comment` change.

use super::{
    COLORS, COMMENT_CHARS, COMMENT_TEXT, COMMENTS, Changed, HOUR, Me, NOTE_COST, REPLIES, by_key_of, clips_of, err,
    mine,
};
use crate::jam::js::{chars, def, del, get, has, int_in, lines_clean, list, n, nan, obj, put, same, set, str_of};
use serde_json::{Value, json};

/// Where a note starts on the timeline.
pub(super) fn comment_at(song: &Value, c: &Value) -> f64 {
    let on = has(c, "clip")
        .then(|| clips_of(song).find(|x| same(get(x, "id"), get(c, "clip"))))
        .flatten();
    on.map_or(nan(c, "at"), |x| nan(x, "start") + nan(c, "at"))
}

fn comment_chars(all: &[Value]) -> usize {
    all.iter()
        .map(|x| {
            NOTE_COST
                + str_of(x, "text").map_or(0, chars)
                + list(x, "replies")
                    .iter()
                    .map(|r| NOTE_COST + str_of(r, "text").map_or(0, chars))
                    .sum::<usize>()
        })
        .sum()
}

#[allow(clippy::too_many_arguments)] // the closures jamChange shares with it
pub(super) fn comment(
    song: &Value,
    tracks: &[Value],
    msg: &Value,
    me: &Me,
    now: &Value,
    next: f64,
    track: Option<&Value>,
    clip: Option<&Value>,
    changed: &Changed,
) -> Value {
    let all = list(song, "comments");
    let ni = if has(msg, "comment") {
        match all.iter().position(|x| same(get(x, "id"), get(msg, "comment"))) {
            Some(i) => Some(i),
            None => return err("That note is gone."),
        }
    } else {
        None
    };
    let text = |v: Option<&Value>| -> Option<String> {
        let s = v?.as_str().filter(|s| chars(s) <= COMMENT_TEXT)?;
        let t = crate::jam::js::trim(&lines_clean(s)).to_owned();
        (!t.is_empty()).then_some(t)
    };
    let bad = || err(format!("A note is text up to {COMMENT_TEXT} characters."));
    let put_ = |x: Value, more: i64| -> Value {
        if more > 0 && comment_chars(all) as i64 + more > COMMENT_CHARS as i64 {
            return err("This song's notes are full: delete some first.");
        }
        let comments = match ni {
            Some(i) => all
                .iter()
                .enumerate()
                .map(|(j, y)| if j == i { x.clone() } else { y.clone() })
                .collect(),
            None => all.iter().cloned().chain(std::iter::once(x)).collect(),
        };
        let mut extra = vec![("comments", Some(Value::Array(comments)))];
        if ni.is_none() {
            extra.push(("next", Some(n(next + 1.0))));
        }
        changed(tracks.to_vec(), extra)
    };
    let cost = |t: &str| (NOTE_COST + chars(t)) as i64;
    let Some(i) = ni else {
        if all.len() >= COMMENTS {
            return err(format!("A song holds {COMMENTS} notes. Delete or resolve some first."));
        }
        let t = text(get(msg, "text"));
        let at = int_in(get(msg, "at"), 0.0, HOUR);
        let zero = json!(0);
        let len = int_in(def(msg, "len").or(Some(&zero)), 0.0, HOUR);
        let color = if has(msg, "color") {
            int_in(get(msg, "color"), 0.0, COLORS - 1.0)
        } else {
            None
        };
        let Some(t) = t else { return bad() };
        if has(msg, "color") && color.is_none() {
            return err("Unknown color.");
        }
        let (Some(at), Some(len)) = (at, len) else {
            return err("That note has no place on the timeline.");
        };
        if has(msg, "track") && track.is_none() {
            return err("That track is gone.");
        }
        if has(msg, "clip") && clip.is_none() {
            return err("That take is gone.");
        }
        let off = clip.map_or(0.0, |c| nan(c, "start"));
        let x = obj([
            ("id", Some(n(next))),
            ("by", Some(json!(me.name))),
            ("byKey", by_key_of(me)),
            ("ts", Some(now.clone())),
            ("at", Some(n(at - off))),
            ("len", (len != 0.0).then(|| n(len))),
            ("track", track.and_then(|t| get(t, "id").cloned())),
            ("clip", clip.and_then(|c| get(c, "id").cloned())),
            ("text", Some(json!(t))),
            ("color", color.map(n)),
        ]);
        if clip.is_some() && at - off < 0.0 {
            return err("That note has no place on the timeline.");
        }
        let c = cost(&t);
        return put_(x, c);
    };
    let nn = &all[i];
    if has(msg, "reply") {
        let Some(t) = text(get(msg, "reply")) else { return bad() };
        if list(nn, "replies").len() >= REPLIES {
            return err(format!("A note holds {REPLIES} replies."));
        }
        let mut x = nn.clone();
        let mut replies = list(nn, "replies").to_vec();
        replies.push(obj([
            ("by", Some(json!(me.name))),
            ("byKey", by_key_of(me)),
            ("ts", Some(now.clone())),
            ("text", Some(json!(t))),
        ]));
        set(&mut x, "replies", Value::Array(replies));
        let c = cost(&t);
        return put_(x, c);
    }
    if let Some(Value::Bool(done)) = get(msg, "done") {
        let mut x = nn.clone();
        del(&mut x, "done");
        if *done {
            set(&mut x, "done", json!({ "by": me.name, "ts": now }));
        }
        return put_(x, 0);
    }
    if !mine(nn, me) {
        return err("Only whoever wrote it (or an admin) can change a note.");
    }
    if get(msg, "del") == Some(&Value::Bool(true)) {
        let rest = all
            .iter()
            .enumerate()
            .filter(|(j, _)| *j != i)
            .map(|(_, x)| x.clone())
            .collect();
        return changed(tracks.to_vec(), vec![("comments", Some(Value::Array(rest)))]);
    }
    if !has(msg, "text") && !has(msg, "color") && !has(msg, "at") {
        return err("Unknown note change.");
    }
    // a move (at: where it now starts on the timeline; on a region it counts from its start)
    let off = get(nn, "clip")
        .and_then(|id| clips_of(song).find(|c| same(get(c, "id"), Some(id))))
        .map_or(0.0, |c| nan(c, "start"));
    let to = if has(msg, "at") {
        match int_in(get(msg, "at"), 0.0, HOUR) {
            Some(a) if a - off >= 0.0 => n(a - off),
            _ => return err("That note has no place on the timeline."),
        }
    } else {
        get(nn, "at").cloned().unwrap_or(Value::Null)
    };
    if !has(msg, "text") && !has(msg, "color") {
        let mut x = nn.clone();
        set(&mut x, "at", to);
        return put_(x, 0);
    }
    let t = if has(msg, "text") {
        text(get(msg, "text"))
    } else {
        str_of(nn, "text").map(str::to_owned)
    };
    let color = match get(msg, "color") {
        None => get(nn, "color").cloned(),
        Some(Value::Null) => None,
        v => int_in(v, 0.0, COLORS - 1.0).map(n),
    };
    let Some(t) = t.filter(|t| !t.is_empty()) else {
        return bad();
    };
    if get(msg, "color").is_some_and(|c| !c.is_null()) && color.is_none() {
        return err("Unknown color.");
    }
    let mut x = nn.clone();
    del(&mut x, "color");
    set(&mut x, "at", to);
    set(&mut x, "text", t.clone());
    put(&mut x, "color", color);
    set(&mut x, "edited", true);
    let more = chars(&t) as i64 - str_of(nn, "text").map_or(0, chars) as i64;
    put_(x, more)
}
