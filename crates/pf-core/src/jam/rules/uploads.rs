//! The `upload` change.

use super::{
    DRIVE_MAX, EXTS, FILE_MAX, HOUR, LANES, Me, Opts, PRE_MAX, TAIL_MAX, clips_of, err, files_of, is_midi, jam_files,
    jam_room, mb, owns, place_of,
};
use crate::jam::js::{def, get, has, int_in, is_int, list, n, nan, obj, plain, put, same, set, str_of, truthy};
use serde_json::{Value, json};

/// An announced upload size that fits a file (the room's, or its Drive's), else the words.
fn size_of(msg: &Value, drive: bool) -> Result<f64, Value> {
    let max = if drive { DRIVE_MAX } else { FILE_MAX };
    let size = get(msg, "size");
    size.and_then(Value::as_f64)
        .filter(|s| is_int(size) && (1.0..=max).contains(s))
        .ok_or_else(|| {
            err(if drive {
                "A file can be up to 1 GB.".to_owned()
            } else {
                format!("A file can be up to {}.", mb(FILE_MAX))
            })
        })
}

/// The files that name dry take `key`.
fn with_dry<'a>(files: &'a [Value], key: &'a str) -> impl Iterator<Item = &'a Value> {
    (files.iter()).filter(move |f| get(f, "dry").and_then(|d| str_of(d, "key")) == Some(key))
}

fn uploaded(files: &[Value], key: &str) -> bool {
    with_dry(files, key).any(|f| truthy(get(f, "dry").and_then(|d| get(d, "blob"))))
}

fn safe_key(k: &str) -> bool {
    (1..=64).contains(&k.len()) && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// `dry`: upload a take's dry copy (#476): its maker only, once.
pub(super) fn dry(songs: &[Value], song: &Value, msg: &Value, me: &Me, o: &Opts) -> Value {
    let here: Vec<Value> = clips_of(song).flat_map(files_of).collect();
    let key = str_of(msg, "key").filter(|k| safe_key(k));
    let Some(key) = key.filter(|k| with_dry(&here, k).next().is_some()) else {
        return err("That take is gone.");
    };
    let all = jam_files(songs);
    if with_dry(&all, key).any(|f| !owns(f, me)) {
        return err("Only its maker can upload a dry take.");
    }
    if uploaded(&all, key) {
        return err("That dry take is uploaded already.");
    }
    if !matches!(str_of(msg, "ext"), Some("flac" | "wav")) {
        return err("A dry take is FLAC or WAV.");
    }
    let drive = o.caps.drive;
    let size = match size_of(msg, drive) {
        Ok(s) => s,
        Err(e) => return e,
    };
    if let Some(full) = jam_room(songs, size, Some(&me.name), &o.caps, drive) {
        return err(full);
    }
    json!({ "upload": obj([
        ("song", get(song, "id").cloned()),
        ("dryKey", Some(json!(key))),
        ("name", Some(json!("Dry take"))),
        ("ext", get(msg, "ext").cloned()),
        ("size", get(msg, "size").cloned()),
        ("drive", drive.then_some(Value::Bool(true))),
    ]) })
}

#[allow(clippy::too_many_arguments)] // the closures jamChange shares with it
pub(super) fn upload(
    songs: &[Value],
    song: &Value,
    msg: &Value,
    me: &Me,
    o: &Opts,
    track: Option<&Value>,
    clip: Option<&Value>,
    tracks_full: &dyn Fn(f64) -> Option<Value>,
    clips_full: &dyn Fn(f64) -> Option<Value>,
    pieces_full: &dyn Fn(f64) -> Option<Value>,
) -> Value {
    let caps = &o.caps;
    let drive = caps.drive;
    let size = get(msg, "size");
    let size_bad = size_of(msg, drive).is_err();
    let size_error = || size_of(msg, drive).err().unwrap_or_default();
    let size_n = size.and_then(Value::as_f64).unwrap_or(f64::NAN);
    let drive_flag = drive.then_some(Value::Bool(true));
    if has(msg, "bounce") {
        let r = track.and_then(|t| list(t, "clips").iter().find(|x| same(get(x, "id"), get(msg, "bounce"))));
        let Some(r) = r.filter(|r| is_midi(Some(r))) else {
            return err("That region is gone.");
        };
        let ext = str_of(msg, "ext");
        if !matches!(ext, Some("flac" | "wav")) {
            return err("A bounce is FLAC or WAV.");
        }
        if size_bad {
            return size_error();
        }
        let zero = json!(0);
        let pre = int_in(get(msg, "pre"), 0.0, PRE_MAX);
        let tail = int_in(def(msg, "tail").or(Some(&zero)), 0.0, TAIL_MAX);
        let end = int_in(get(msg, "end"), 1.0, HOUR + PRE_MAX + TAIL_MAX);
        let v = int_in(get(msg, "v"), 0.0, 2_147_483_648.0);
        let (Some(pre), Some(tail), Some(end), Some(v)) = (pre, tail, end, v) else {
            return err("That bounce has no place on the timeline.");
        };
        if let Some(full) = jam_room(songs, size_n, Some(&me.name), caps, drive) {
            return err(full);
        }
        return json!({ "upload": obj([
            ("song", get(song, "id").cloned()),
            ("track", track.and_then(|t| get(t, "id").cloned())),
            ("bounce", get(r, "id").cloned()),
            ("name", Some(json!(plain(get(msg, "name"), 40)))),
            ("ext", get(msg, "ext").cloned()),
            ("size", size.cloned()),
            ("pre", Some(n(pre))),
            ("tail", Some(n(tail))),
            ("end", Some(n(end))),
            ("v", Some(n(v))),
            ("drive", drive_flag),
        ]) });
    }
    if has(msg, "clip") {
        if !drive {
            return err("Link a Google Drive first (Room settings) to move takes there.");
        }
        let want = def(msg, "blob").or_else(|| clip.and_then(|c| get(c, "blob"))).cloned();
        let f = clip.and_then(|c| files_of(c).into_iter().find(|x| same(get(x, "blob"), want.as_ref())));
        let (Some(f), Some(clip)) = (f, clip) else {
            return err("That take is gone.");
        };
        if truthy(get(&f, "drive")) {
            return err("That take is on the Drive already.");
        }
        if !is_int(get(&f, "size")) || nan(&f, "size") < 1.0 {
            return err("That take's size is unknown.");
        }
        if let Some(full) = jam_room(songs, nan(&f, "size"), str_of(&f, "by"), caps, drive) {
            return err(full);
        }
        return json!({ "upload": obj([
            ("song", get(song, "id").cloned()),
            ("track", track.and_then(|t| get(t, "id").cloned())),
            ("clip", get(clip, "id").cloned()),
            ("blob", get(&f, "blob").cloned()),
            ("name", Some(json!(plain(get(msg, "name"), 40)))),
            ("ext", def(&f, "ext").or_else(|| get(clip, "ext")).cloned()),
            ("size", get(&f, "size").cloned()),
            ("drive", Some(json!(true))),
            ("move", Some(json!(true))),
        ]) });
    }
    if has(msg, "track") && track.is_none() {
        return err("That track is gone.");
    }
    if track.is_some_and(|t| truthy(get(t, "sound"))) {
        return err("Audio goes on an audio track: this one plays an instrument.");
    }
    if track.is_none()
        && let Some(f) = tracks_full(1.0)
    {
        return f;
    }
    let into = if has(msg, "into") {
        match track.and_then(|t| list(t, "clips").iter().find(|x| same(get(x, "id"), get(msg, "into")))) {
            Some(c) => Some(c),
            None => return err("That take is gone."),
        }
    } else {
        None
    };
    let msg_lanes = get(msg, "lanes").and_then(Value::as_array);
    if let Some(into) = into {
        let have = get(into, "lanes").and_then(Value::as_array).map_or(1, Vec::len) as f64;
        if have + msg_lanes.map_or(1, Vec::len) as f64 > LANES {
            return err(format!("A take folder holds {LANES} takes. Delete some first."));
        }
    }
    if into.is_none()
        && let Some(f) = clips_full(1.0)
    {
        return f;
    }
    if let Some(f) = pieces_full(1.0) {
        return f;
    }
    let ext = str_of(msg, "ext");
    if !ext.is_some_and(|e| EXTS.contains(&e)) {
        return err("WAV, AIFF, FLAC, Ogg or MP3 only.");
    }
    if size_bad {
        return size_error();
    }
    let place = place_of(get(msg, "start"), def(msg, "in"), get(msg, "length"));
    let lanes: Option<Vec<Option<(f64, f64, f64)>>> = if has(msg, "lanes") {
        Some(match msg_lanes.filter(|a| a.len() as f64 <= LANES) {
            Some(a) => a
                .iter()
                .map(|l| {
                    if l.is_object() {
                        place_of(get(l, "start"), def(l, "in"), get(l, "length"))
                    } else {
                        None
                    }
                })
                .collect(),
            None => vec![None],
        })
    } else {
        None
    };
    let Some((start, at, length)) = place.filter(|_| lanes.as_ref().is_none_or(|l| l.iter().all(Option::is_some)))
    else {
        return err("That take has no place on the timeline.");
    };
    let lanes: Option<Vec<(f64, f64, f64)>> = lanes.map(|l| l.into_iter().flatten().collect());
    let dry = if has(msg, "dry") {
        let key = get(msg, "dry").and_then(|d| str_of(d, "key")).filter(|k| safe_key(k));
        match key {
            Some(k) => Some(json!({ "key": k })),
            None => return err("That take's dry copy has a bad name."),
        }
    } else {
        None
    };
    // uploaded, anyone may name it: a rebounce of it keeps the old sound one click away
    if let Some(k) = dry.as_ref().and_then(|d| str_of(d, "key"))
        && let all = jam_files(songs)
        && !uploaded(&all, k)
        && with_dry(&all, k).any(|f| !owns(f, me))
    {
        return err("That take's dry copy has a bad name.");
    }
    if let Some(full) = jam_room(songs, size_n, Some(&me.name), caps, drive) {
        return err(full);
    }
    let mut up = obj([
        ("song", get(song, "id").cloned()),
        ("track", track.and_then(|t| get(t, "id").cloned())),
        ("name", Some(json!(plain(get(msg, "name"), 40)))),
        ("ext", get(msg, "ext").cloned()),
        ("size", size.cloned()),
        ("start", Some(n(start))),
        ("in", Some(n(at))),
        ("length", Some(n(length))),
    ]);
    if let Some(l) = lanes.filter(|l| !l.is_empty()) {
        let lane = int_in(get(msg, "lane"), 0.0, l.len() as f64 - 1.0).unwrap_or(l.len() as f64 - 1.0);
        let passes = l
            .iter()
            .map(|(s, i, len)| json!({ "start": n(*s), "in": n(*i), "length": n(*len) }))
            .collect();
        set(&mut up, "lanes", Value::Array(passes));
        set(&mut up, "lane", n(lane));
    }
    if let Some(into) = into {
        put(&mut up, "into", get(into, "id").cloned());
    }
    put(&mut up, "dry", dry);
    put(&mut up, "drive", drive_flag);
    json!({ "upload": up })
}
