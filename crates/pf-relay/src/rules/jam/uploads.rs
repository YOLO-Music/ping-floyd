//! Uploading audio: the `upload` change, the file landing, and moving it to Drive.

use crate::rules::{Who, my_key, plain, str_of};

use serde_json::{Value, json};

use super::{
    CLOSED, Cx, HOUR, JAM_CLIPS, JAM_DRIVE_MAX, JAM_EXTS, JAM_FILE_MAX, JAM_LANES, JAM_PRE_MAX, JAM_SEGMENTS,
    JAM_TAIL_MAX, JAM_TRACKS, JamCaps, Lock, Place, by_key_into, byk, clips_arr, clips_of, del, dry_key, dry_stored,
    eqv, err, files_of, fnum, freed_of, into_folder, is_int, is_midi, jam_files, jam_int, jam_room, lanes_of, mb,
    new_track, nn, numv, place_msg, place_val, replace_at, room_check, segments_of, set, set_f, set_opt, tracks_of,
    truthy, with_notes,
};

/// An announced upload size that fits a file (the room's, or its Drive's), else the words.
fn size_of(msg: &Value, caps: &JamCaps) -> Result<f64, Value> {
    let max = if caps.drive { JAM_DRIVE_MAX } else { JAM_FILE_MAX };
    is_int(msg.get("size"))
        .filter(|s| (1.0..=max).contains(s))
        .ok_or_else(|| {
            err(if caps.drive {
                "A file can be up to 1 GB.".to_string()
            } else {
                format!("A file can be up to {}.", mb(JAM_FILE_MAX))
            })
        })
}

fn owns(f: &Value, me: &Who) -> bool {
    byk(f).map_or_else(
        || f.get("by").and_then(Value::as_str) == Some(me.name.as_str()),
        |k| my_key(Some(k), me),
    )
}

/// The files that name dry take `key`.
fn with_dry(files: Vec<Value>, key: &str) -> Vec<Value> {
    files
        .into_iter()
        .filter(|f| f.get("dry").and_then(dry_key) == Some(key))
        .collect()
}

fn safe_key(k: &str) -> bool {
    (1..=64).contains(&k.len()) && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// `dry`: upload a take's dry copy (#476): its maker only, once; `jam_add` sets it on every clip and lane with the key.
pub(super) fn dry_change(cx: &Cx, songs: &[Value], msg: &Value, me: &Who, caps: &JamCaps) -> Value {
    let here = || clips_of(cx.song).into_iter().flat_map(files_of).collect();
    let key = msg.get("key").and_then(Value::as_str).filter(|k| safe_key(k));
    let Some(key) = key.filter(|k| !with_dry(here(), k).is_empty()) else {
        return err("That take is gone.");
    };
    if with_dry(jam_files(songs), key).iter().any(|f| !owns(f, me)) {
        return err("Only its maker can upload a dry take.");
    }
    if dry_stored(songs, key).is_some() {
        return err("That dry take is uploaded already.");
    }
    let ext = str_of(msg.get("ext"));
    if !["flac", "wav"].contains(&ext) {
        return err("A dry take is FLAC or WAV.");
    }
    let size = match size_of(msg, caps) {
        Ok(s) => s,
        Err(e) => return e,
    };
    if let Some(full) = jam_room(songs, size, me, caps) {
        return err(full);
    }
    let mut u = json!({ "dryKey": key, "name": "Dry take", "ext": ext, "size": numv(size) });
    set_opt(&mut u, "song", cx.song.get("id").cloned());
    if caps.drive {
        set(&mut u, "drive", Value::Bool(true));
    }
    // passed `jam_change`'s rule, so an editor: jam_add asks again when the bytes land
    if str_of(cx.song.get("editors")) == "creator" {
        set(&mut u, "editor", Value::Bool(true));
    }
    json!({ "upload": u })
}

pub(super) fn upload_change(cx: &Cx, songs: &[Value], msg: &Value, me: &Who, caps: &JamCaps) -> Value {
    let song = cx.song;
    let track = cx.track();
    let clip = cx.clip();
    // a take (into msg.track, or a new track) or an imported file (a new track named msg.name)
    let size = is_int(msg.get("size"));
    let size_bad = size_of(msg, caps).is_err();
    let size_error = || size_of(msg, caps).err().unwrap_or_default();
    let sid = song.get("id").cloned().unwrap_or(Value::Null);
    let name = plain(msg.get("name"), 40);
    // `editor`: said on the ticket, as jam_add and jam_move check again when the bytes land
    let finish = |o: &mut Value| {
        if caps.drive {
            set(o, "drive", Value::Bool(true));
        }
        if str_of(song.get("editors")) == "creator" && cx.mine(song) {
            set(o, "editor", Value::Bool(true));
        }
    };
    let ext = str_of(msg.get("ext"));
    if let Some(bv) = msg.get("bounce") {
        // a MIDI region's audio as pf-host rendered it: replaces its bounce (jamAdd)
        let r = track.and_then(|t| clips_arr(t).iter().find(|x| eqv(x.get("id"), Some(bv))));
        let Some(r) = r.filter(|r| is_midi(r)) else {
            return err("That region is gone.");
        };
        if !["flac", "wav"].contains(&ext) {
            return err("A bounce is FLAC or WAV.");
        }
        if size_bad {
            return size_error();
        }
        let pre = jam_int(msg.get("pre"), 0.0, JAM_PRE_MAX);
        let tail = jam_int(Some(nn(msg.get("tail")).unwrap_or(&json!(0))), 0.0, JAM_TAIL_MAX);
        let end = jam_int(msg.get("end"), 1.0, HOUR + JAM_PRE_MAX + JAM_TAIL_MAX);
        let v = jam_int(msg.get("v"), 0.0, 2_147_483_648.0);
        let (Some(pre), Some(tail), Some(end), Some(v)) = (pre, tail, end, v) else {
            return err("That bounce has no place on the timeline.");
        };
        // shortcut: the old bounce still counts against the caps, and the bytes count under the region maker's name
        if let Some(full) = jam_room(songs, size.unwrap_or(0.0), me, caps) {
            return err(full);
        }
        let mut u = json!({
            "song": sid, "track": track.and_then(|t| t.get("id")).cloned().unwrap_or(Value::Null), "bounce": r.get("id").cloned().unwrap_or(Value::Null),
            "name": name, "ext": ext, "size": numv(size.unwrap_or(0.0)), "pre": numv(pre), "tail": numv(tail), "end": numv(end), "v": numv(v)
        });
        finish(&mut u);
        return json!({ "upload": u });
    }
    if let Some(cv) = msg.get("clip") {
        // or a move: a take in room storage to the linked Drive, same bytes (jamMove); anyone may
        let _ = cv;
        if !caps.drive {
            return err("Link a Google Drive first (Room settings) to move takes there.");
        }
        let want = nn(msg.get("blob")).or_else(|| clip.and_then(|c| c.get("blob")));
        let f = clip.and_then(|c| files_of(c).into_iter().find(|x| eqv(x.get("blob"), want)));
        let Some(f) = f else { return err("That take is gone.") };
        if truthy(f.get("drive")) {
            return err("That take is on the Drive already.");
        }
        let Some(fsize) = is_int(f.get("size")).filter(|s| *s >= 1.0) else {
            return err("That take's size is unknown.");
        };
        if let Some(full) = room_check(songs.iter(), fsize, f.get("by").and_then(Value::as_str), caps) {
            return err(full);
        }
        let mut u = json!({ "song": sid, "name": name, "size": numv(fsize), "drive": true, "move": true });
        set_opt(&mut u, "track", track.and_then(|t| t.get("id")).cloned());
        set_opt(&mut u, "clip", clip.and_then(|c| c.get("id")).cloned());
        set_opt(&mut u, "blob", f.get("blob").cloned());
        set_opt(
            &mut u,
            "ext",
            nn(f.get("ext")).or_else(|| clip.and_then(|c| c.get("ext"))).cloned(),
        );
        finish(&mut u);
        return json!({ "upload": u });
    }
    if msg.get("track").is_some() && track.is_none() {
        return err("That track is gone.");
    }
    if track.is_some_and(|t| truthy(t.get("sound"))) {
        return err("Audio goes on an audio track: this one plays an instrument.");
    }
    if track.is_none() {
        if let Some(e) = cx.tracks_full(1) {
            return e;
        }
    }
    // into: a take recorded over that clip of the track goes into it as new lanes (intoFolder), not a clip of its own
    let into = msg
        .get("into")
        .and_then(|iv| track.and_then(|t| clips_arr(t).iter().find(|x| eqv(x.get("id"), Some(iv)))));
    if msg.get("into").is_some() && into.is_none() {
        return err("That take is gone.");
    }
    if let Some(i) = into {
        let have = i.get("lanes").and_then(Value::as_array).map_or(1, Vec::len);
        let adding = msg.get("lanes").and_then(Value::as_array).map_or(1, Vec::len);
        if have + adding > JAM_LANES {
            return err(format!("A take folder holds {JAM_LANES} takes. Delete some first."));
        }
    }
    if into.is_none() {
        if let Some(e) = cx.clips_full(1) {
            return e;
        }
    }
    if let Some(e) = cx.pieces_full(1) {
        return e;
    }
    if !JAM_EXTS.contains(&ext) {
        return err("WAV, AIFF, FLAC, Ogg or MP3 only.");
    }
    if size_bad {
        return size_error();
    }
    let place = place_msg(msg);
    let lanes: Option<Vec<Option<Place>>> = msg.get("lanes").map(|l| match l.as_array() {
        Some(a) if a.len() <= JAM_LANES => a.iter().map(place_msg).collect(),
        _ => vec![None],
    });
    let Some(place) = place.filter(|_| lanes.as_ref().is_none_or(|l| l.iter().all(Option::is_some))) else {
        return err("That take has no place on the timeline.");
    };
    // dry: the take's dry copy stays on this computer (the clip's dry), the key main gave the take
    let dry: Option<Option<String>> = msg.get("dry").map(|d| {
        d.get("key")
            .and_then(Value::as_str)
            .filter(|k| safe_key(k))
            .map(str::to_string)
    });
    // a key on someone else's file: refused (their app would forget its dry copy with this clip)
    // uploaded, anyone may name it: a rebounce of it keeps the old sound one click away
    let theirs = dry
        .as_ref()
        .and_then(Option::as_ref)
        .is_some_and(|k| dry_stored(songs, k).is_none() && with_dry(jam_files(songs), k).iter().any(|f| !owns(f, me)));
    if matches!(dry, Some(None)) || theirs {
        return err("That take's dry copy has a bad name.");
    }
    if let Some(full) = jam_room(songs, size.unwrap_or(0.0), me, caps) {
        return err(full);
    }
    let mut u = json!({ "song": sid, "name": name, "ext": ext, "size": numv(size.unwrap_or(0.0)) });
    set_opt(&mut u, "track", track.and_then(|t| t.get("id")).cloned());
    for (k, x) in [("start", place.start), ("in", place.at), ("length", place.length)] {
        set_f(&mut u, k, x);
    }
    if let Some(ls) = lanes.filter(|l| !l.is_empty()) {
        let nl = ls.len() as f64;
        let lane = jam_int(msg.get("lane"), 0.0, nl - 1.0).unwrap_or(nl - 1.0); // the pass that plays: the last full one
        set(
            &mut u,
            "lanes",
            Value::Array(ls.into_iter().flatten().map(place_val).collect()),
        );
        set_f(&mut u, "lane", lane);
    }
    if let Some(i) = into {
        set_opt(&mut u, "into", i.get("id").cloned());
    }
    if let Some(Some(k)) = dry {
        set(&mut u, "dry", json!({ "key": k }));
    }
    finish(&mut u);
    json!({ "upload": u })
}

// ---------- jamAdd, jamMove

/// The bytes of an upload (from `jam_change`) arrived and were stored as `blob`: `{ song }` with the new clip, or `{ error }`.
pub fn jam_add(songs: &[Value], up: &Value, blob: &Value, me: &Who, now: u64, caps: &JamCaps) -> Value {
    let Some(song) = songs.iter().find(|s| eqv(s.get("id"), up.get("song"))) else {
        return err("That song is gone.");
    };
    if str_of(song.get("editors")) == "creator" && !truthy(up.get("editor")) {
        return err(CLOSED);
    }
    let mut c2 = caps.clone();
    c2.drive = truthy(up.get("drive"));
    if let Some(full) = jam_room(
        songs,
        nn(up.get("size")).and_then(Value::as_f64).unwrap_or(f64::NAN),
        me,
        &c2,
    ) {
        return err(full);
    }
    if let Some(key) = up.get("dryKey").and_then(Value::as_str) {
        return dry_add(songs, up, key, blob, me);
    }
    // a named dry copy that is uploaded: the stored one, whole
    let dry = up.get("dry").filter(|d| truthy(Some(d))).map(|d| {
        dry_key(d)
            .and_then(|k| dry_stored(songs, k))
            .unwrap_or_else(|| d.clone())
    });
    let ti = tracks_of(song).iter().position(|t| eqv(t.get("id"), up.get("track")));
    let track = ti.and_then(|i| tracks_of(song).get(i));
    let mut next = fnum(song, "next");
    let swapped = |s: Value| -> Vec<Value> {
        songs
            .iter()
            .map(|x| if std::ptr::eq(x, song) { s.clone() } else { x.clone() })
            .collect()
    };
    if let Some(bv) = up.get("bounce") {
        // a MIDI region's new bounce: up to date only if its notes didn't change meanwhile (v)
        let ri = track.and_then(|t| clips_arr(t).iter().position(|c| eqv(c.get("id"), Some(bv))));
        let r = ri
            .and_then(|i| track.and_then(|t| clips_arr(t).get(i)))
            .filter(|r| is_midi(r));
        let (Some(r), Some(ri)) = (r, ri) else {
            return err("That region is gone.");
        };
        let mut n = r.clone();
        del(&mut n, "drive");
        del(&mut n, "stale");
        set(&mut n, "blob", blob.clone());
        set_opt(&mut n, "ext", up.get("ext").cloned());
        set_opt(&mut n, "size", up.get("size").cloned());
        set_opt(&mut n, "in", up.get("pre").cloned());
        set_opt(&mut n, "tail", up.get("tail").cloned());
        set_opt(&mut n, "end", up.get("end").cloned());
        if truthy(up.get("drive")) {
            set(&mut n, "drive", Value::Bool(true));
        }
        if !eqv(r.get("v"), up.get("v")) {
            set(&mut n, "stale", Value::Bool(true));
        }
        let Some(t) = track else {
            return err("That region is gone.");
        };
        let mut t2 = t.clone();
        set(&mut t2, "clips", Value::Array(replace_at(clips_arr(t), Some(ri), n)));
        let mut s = song.clone();
        set(&mut s, "changed", Value::from(now));
        set(&mut s, "tracks", Value::Array(replace_at(tracks_of(song), ti, t2)));
        let s = with_notes(song, s);
        let after = swapped(s.clone());
        let (freed, trash) = freed_of(&files_of(r), after.iter());
        return json!({ "song": s, "freed": freed, "trash": trash }); // the old bounce, unless a split part still plays it
    }
    let (start, at, length, ext, size) = (
        up.get("start"),
        up.get("in"),
        up.get("length"),
        up.get("ext"),
        up.get("size"),
    );
    let up_lanes: Option<Vec<Place>> = up
        .get("lanes")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(place_msg).collect());
    let folder_i = up
        .get("into")
        .and_then(|iv| track.and_then(|t| clips_arr(t).iter().position(|c| eqv(c.get("id"), Some(iv)))));
    let folder = folder_i.and_then(|i| track.and_then(|t| clips_arr(t).get(i)));
    let retake = folder.and_then(|f| {
        let pieces = JAM_SEGMENTS as f64 - segments_of(song)
            + f.get("comp")
                .and_then(Value::as_array)
                .map_or(1.0, |c| if c.is_empty() { 1.0 } else { c.len() as f64 }); // what the folder may play
        let passes = up_lanes.clone().unwrap_or_else(|| {
            vec![Place {
                start: nn(start).and_then(Value::as_f64).unwrap_or(f64::NAN),
                at: nn(at).and_then(Value::as_f64).unwrap_or(f64::NAN),
                length: nn(length).and_then(Value::as_f64).unwrap_or(f64::NAN),
            }]
        });
        let mut file = json!({ "blob": blob });
        set_opt(&mut file, "ext", ext.cloned());
        set_opt(&mut file, "size", size.cloned());
        set(&mut file, "by", Value::String(me.name.clone()));
        by_key_into(&mut file, me);
        if truthy(up.get("drive")) {
            set(&mut file, "drive", Value::Bool(true));
        }
        set_opt(&mut file, "dry", dry.clone());
        into_folder(f, &passes, &file, pieces)
    });
    // a clip of its own instead (the folder went, is full, or the take missed it): the take cap, as its ticket was never counted against it
    if retake.is_none() && up.get("into").is_some() && clips_of(song).len() >= JAM_CLIPS {
        return err(format!("A song holds {JAM_CLIPS} takes. Delete some first."));
    }
    if let (Some(rt), Some(t)) = (retake, track) {
        let mut t2 = t.clone();
        set(&mut t2, "clips", Value::Array(replace_at(clips_arr(t), folder_i, rt)));
        let mut s = song.clone();
        set(&mut s, "changed", Value::from(now));
        set(&mut s, "tracks", Value::Array(replace_at(tracks_of(song), ti, t2)));
        return json!({ "take": true, "song": with_notes(song, s) });
    }
    if track.is_none() && tracks_of(song).len() >= JAM_TRACKS {
        return err(format!("A song holds {JAM_TRACKS} tracks. Delete one first."));
    }
    let tr = match track {
        Some(t) => t.clone(),
        None => {
            let t = new_track(numv(next), up.get("name"), me, None);
            next += 1.0;
            t
        }
    };
    let mut clip = json!({ "id": numv(next), "blob": blob, "by": me.name });
    next += 1.0;
    by_key_into(&mut clip, me);
    set_opt(&mut clip, "ext", ext.cloned());
    set_opt(&mut clip, "size", size.cloned());
    set(&mut clip, "ts", Value::from(now));
    set_opt(&mut clip, "start", start.cloned());
    set_opt(&mut clip, "in", at.cloned());
    set_opt(&mut clip, "length", length.cloned());
    if let Some(ls) = up.get("lanes").filter(|l| truthy(Some(l))) {
        set(&mut clip, "lanes", ls.clone());
        set_opt(&mut clip, "lane", up.get("lane").cloned());
        if let Some(l) = is_int(up.get("lane"))
            .filter(|i| *i >= 0.0)
            .and_then(|i| ls.as_array().and_then(|a| a.get(i as usize)))
        {
            if let Some(m) = l.as_object() {
                for (k, v) in m {
                    set(&mut clip, k, v.clone());
                }
            }
        }
    }
    if truthy(up.get("drive")) {
        set(&mut clip, "drive", Value::Bool(true));
    }
    set_opt(&mut clip, "dry", dry);
    let mut t = tr;
    let mut clips = clips_arr(&t).to_vec();
    clips.push(clip);
    set(&mut t, "clips", Value::Array(clips));
    let tracks = if ti.is_some() {
        replace_at(tracks_of(song), ti, t)
    } else {
        [tracks_of(song), &[t]].concat()
    };
    let mut s = song.clone();
    set_f(&mut s, "next", next);
    set(&mut s, "changed", Value::from(now));
    set(&mut s, "tracks", Value::Array(tracks));
    json!({ "take": true, "song": s }) // room.rs jam_done says so in the song's chat
}

/// A dry take's bytes are stored as `blob`: `{ songs }` with it on every clip and lane that names the key (a duplicated
/// song's too; their `changed` times stay), or `{ error }`.
fn dry_add(songs: &[Value], up: &Value, key: &str, blob: &Value, me: &Who) -> Value {
    if with_dry(jam_files(songs), key).is_empty() {
        return err("That take is gone.");
    }
    if dry_stored(songs, key).is_some() {
        return err("That dry take is uploaded already.");
    }
    let put = |x: &Value| -> Value {
        let mut y = x.clone();
        if let Some(mut d) = x.get("dry").filter(|d| dry_key(d) == Some(key)).cloned() {
            set(&mut d, "blob", blob.clone());
            set_opt(&mut d, "ext", up.get("ext").cloned());
            set_opt(&mut d, "size", up.get("size").cloned());
            set(&mut d, "by", Value::String(me.name.clone()));
            if truthy(up.get("drive")) {
                set(&mut d, "drive", Value::Bool(true));
            }
            set(&mut y, "dry", d);
        }
        y
    };
    let out: Vec<Value> = songs
        .iter()
        .filter(|s| !with_dry(clips_of(s).into_iter().flat_map(files_of).collect(), key).is_empty())
        .map(|s| map_files(s, &put))
        .collect();
    json!({ "songs": out })
}

/// `song` with `f` over every clip and lane.
fn map_files(song: &Value, f: &dyn Fn(&Value) -> Value) -> Value {
    let tracks: Vec<Value> = tracks_of(song)
        .iter()
        .map(|t| {
            let mut t2 = t.clone();
            let clips = clips_arr(t)
                .iter()
                .map(|c| {
                    let mut c2 = f(c);
                    if truthy(c.get("lanes")) {
                        set(&mut c2, "lanes", Value::Array(lanes_of(c).iter().map(f).collect()));
                    }
                    c2
                })
                .collect();
            set(&mut t2, "clips", Value::Array(clips));
            t2
        })
        .collect();
    let mut n = song.clone();
    set(&mut n, "tracks", Value::Array(tracks));
    n
}

/// A move's bytes are on the Drive as `file`: `{ song }` with every clip and lane that plays the stored blob swapped to the
/// file (`drive: true`) and `freed`/`trash`, or `{ error }`. The song's `changed` time stays.
pub fn jam_move(songs: &[Value], up: &Value, file: &Value, locks: &[Lock]) -> Value {
    let up_id = up.get("id").and_then(Value::as_u64);
    let held = locks.iter().find(|l| {
        Some(u64::from(l.id)) != up_id
            && eqv(Some(&l.song), up.get("song"))
            && l.tracks
                .as_ref()
                .is_none_or(|ts| ts.iter().any(|x| eqv(Some(x), up.get("track"))))
    });
    if let Some(h) = held {
        return err(format!("{} is recording: wait for the take.", h.name));
    }
    let song = songs.iter().find(|s| eqv(s.get("id"), up.get("song")));
    if song.is_some_and(|s| str_of(s.get("editors")) == "creator") && !truthy(up.get("editor")) {
        return err(CLOSED);
    }
    let track = song.and_then(|s| tracks_of(s).iter().find(|t| eqv(t.get("id"), up.get("track"))));
    let clip = track.and_then(|t| clips_arr(t).iter().find(|c| eqv(c.get("id"), up.get("clip"))));
    let f = clip.and_then(|c| files_of(c).into_iter().find(|x| eqv(x.get("blob"), up.get("blob"))));
    let (Some(song), Some(f)) = (song, f.filter(|f| !truthy(f.get("drive")))) else {
        return err("That take is gone, or was moved already.");
    };
    let moved = |x: &Value| {
        let mut y = x.clone();
        if eqv(x.get("blob"), up.get("blob")) {
            set(&mut y, "blob", file.clone());
            set(&mut y, "drive", Value::Bool(true));
        }
        y
    };
    let swap = |x: &Value| {
        let mut y = moved(x);
        if let Some(d) = x.get("dry") {
            set(&mut y, "dry", moved(d)); // an uploaded dry take moves as any file
        }
        y
    };
    let n = map_files(song, &swap);
    let (freed, trash) = freed_of(&[f], songs.iter().map(|x| if std::ptr::eq(x, song) { &n } else { x }));
    json!({ "song": n, "freed": freed, "trash": trash })
}
