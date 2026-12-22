//! `jamChange` (rules.ts): one change to one song. Kept one function, so the two read side by side.

use super::{
    CLIPS, CLOSED, COLORS, COMP, GAIN_MAX, HELD, HOUR, LOOP_BARS, Lock, MARKERS, Me, Opts, SEGMENTS, SONG_NOTES,
    SONG_TEXT, SONGS, TRACKS, bpm_of, by_key_of, clips_of, comment, comment_at, comp_of, cut_comp, dry, end_of, eq_of,
    eq_on, err, files_of, fit_fades, freed_of, instrument_of, is_midi, jam_batch, lock_has, mine, new_track, notes_bad,
    notes_in, notes_of, notes_where, pick_lane, piece, place_of, rebase, restale, segments_of, settle, ticks_of,
    tracks_of, upload,
};
use crate::jam::js::{
    chars, deep_eq, def, del, get, has, int_in, lines_clean, list, n, nan, num, num_in, obj, or0, plain, put, round,
    same, set, str_of, trim_end, truthy,
};
use serde_json::{Value, json};

/// One change to the room's songs by `me`, as the room makes it (rules.ts jamChange): `{song}` (new or changed),
/// `{removed}` (either with `freed` and `trash`), `{upload}`, `{lock}`, `{unlock: true}`, or `{error}`.
#[allow(clippy::too_many_lines)] // one function, as rules.ts has it: reading them side by side is the point
pub fn jam_change(songs: &[Value], msg: &Value, me: &Me, o: &Opts) -> Value {
    let now = n(o.now);
    let op = str_of(msg, "do").unwrap_or("");
    if op == "unlock" {
        return json!({ "unlock": true });
    }
    if op == "batch" {
        return jam_batch(songs, msg, me, o);
    }
    if op == "new" {
        if songs.len() >= SONGS {
            return err(format!("A room holds {SONGS} songs. Delete one first."));
        }
        let name = plain(get(msg, "name"), 40);
        return json!({ "song": obj([
            ("id", Some(json!(o.uuid))),
            ("name", Some(json!(if name.is_empty() { "New song".to_owned() } else { name }))),
            ("bpm", Some(n(bpm_of(get(msg, "bpm")).unwrap_or(120.0)))),
            ("beats", Some(n(int_in(get(msg, "beats"), 1.0, 12.0).unwrap_or(4.0)))),
            ("by", Some(json!(me.name))),
            ("byKey", by_key_of(me)),
            ("ts", Some(now.clone())),
            ("changed", Some(now.clone())),
            ("next", Some(json!(1))),
            ("tracks", Some(json!([]))),
        ]) });
    }
    let Some(si) = songs.iter().position(|s| same(get(s, "id"), get(msg, "song"))) else {
        return err("That song is gone.");
    };
    let song = &songs[si];
    // as the room: notes (talk) and a copy stay open; delsong has its own, stricter rule
    if str_of(song, "editors") == Some("creator") && !mine(song, me) && !matches!(op, "comment" | "dupsong" | "delsong")
    {
        return err(CLOSED);
    }
    let next = nan(song, "next");
    let tracks = tracks_of(song);
    let ti = tracks.iter().position(|t| same(get(t, "id"), get(msg, "track")));
    let track = ti.map(|i| &tracks[i]);
    let ci = track.and_then(|t| {
        list(t, "clips")
            .iter()
            .position(|c| same(get(c, "id"), get(msg, "clip")))
    });
    let clip = track.zip(ci).map(|(t, i)| &list(t, "clips")[i]);
    let busy: Vec<&Lock> = o
        .locks
        .iter()
        .filter(|l| !same(Some(&l.id), Some(&me.id)) && same(Some(&l.song), get(song, "id")))
        .collect();
    if let Some(w) = busy.iter().find(|l| l.tracks.is_none()) {
        return err(format!("{} is recording: wait for the take.", w.name));
    }
    if let Some(t) = track
        && let Some(h) = busy.iter().find(|l| lock_has(l, get(t, "id")))
        && HELD.contains(&op)
    {
        return err(format!(
            "{} is recording on “{}”: wait for the take.",
            h.name,
            str_of(t, "name").unwrap_or("")
        ));
    }
    let res_tracks: f64 = busy
        .iter()
        .map(|l| (l.takes - l.tracks.as_ref().map_or(0, Vec::len) as f64).max(0.0))
        .sum();
    let res_clips: f64 = busy.iter().map(|l| l.takes).sum();
    let counting = |k: f64| {
        if k == 0.0 {
            ""
        } else {
            ", counting the takes being recorded"
        }
    };
    let tracks_full = |more: f64| {
        (tracks.len() as f64 + res_tracks + more > TRACKS).then(|| {
            err(format!(
                "A song holds {TRACKS} tracks{}. Delete one first.",
                counting(res_tracks)
            ))
        })
    };
    let n_clips = clips_of(song).count() as f64;
    let clips_full = |more: f64| {
        (n_clips + res_clips + more > CLIPS).then(|| {
            err(format!(
                "A song holds {CLIPS} takes{}. Delete some first.",
                counting(res_clips)
            ))
        })
    };
    let notes_full = |more: f64| {
        (notes_in(song) + more > SONG_NOTES)
            .then(|| err(format!("A song holds {SONG_NOTES} notes. Delete some first.")))
    };
    let pieces_msg = || {
        err(format!(
            "A song plays {SEGMENTS} pieces at most{}: join or delete some first.",
            counting(res_clips)
        ))
    };
    let pieces_full = |more: f64| (segments_of(song) + res_clips + more > SEGMENTS).then(pieces_msg);
    // a region may go on this track: the same kind (audio or instrument), and nobody recording there
    let place_on = |dest: &Value, c: &Value| -> Option<Value> {
        let midi = is_midi(Some(c));
        if truthy(get(dest, "sound")) != midi {
            return Some(err(if midi {
                "A MIDI region goes on an instrument track."
            } else {
                "Audio goes on an audio track: this one plays an instrument."
            }));
        }
        busy.iter().find(|l| lock_has(l, get(dest, "id"))).map(|h| {
            err(format!(
                "{} is recording on “{}”: wait for the take.",
                h.name,
                str_of(dest, "name").unwrap_or("")
            ))
        })
    };
    // the song with these tracks and extra fields (None: removed), its notes settled
    let changed = |tracks: Vec<Value>, extra: Vec<(&str, Option<Value>)>| -> Value {
        let mut s = song.clone();
        let mut comments = get(song, "comments").cloned();
        for (k, v) in extra {
            if k == "comments" {
                comments.clone_from(&v);
            }
            put(&mut s, k, v);
        }
        let settled = settle(song, &tracks, comments.as_ref());
        set(&mut s, "tracks", Value::Array(tracks));
        if let Some(c) = settled {
            set(&mut s, "comments", c);
        }
        set(&mut s, "changed", now.clone());
        json!({ "song": s })
    };
    let with_track = |t: Value, extra: Vec<(&str, Option<Value>)>| -> Value {
        let mut all = tracks.to_vec();
        if let Some(i) = ti {
            all[i] = t;
        }
        changed(all, extra)
    };
    let with_clips = |clips: Vec<Value>, extra: Vec<(&str, Option<Value>)>| -> Value {
        let mut t = track.cloned().unwrap_or(Value::Null);
        set(&mut t, "clips", Value::Array(clips));
        let r = with_track(t, extra);
        if segments_of(&r["song"]) + res_clips > SEGMENTS.max(segments_of(song) + res_clips) {
            pieces_msg()
        } else {
            r
        }
    };
    // song notes on the region `to` instead, at the same place
    let reanchor = |ok: &dyn Fn(&Value) -> bool, to: &Value| -> Vec<(&str, Option<Value>)> {
        let Some(all) = get(song, "comments").filter(|c| truthy(Some(c))) else {
            return Vec::new();
        };
        let all = all.as_array().map_or(Vec::new(), |a| {
            a.iter()
                .map(|c| {
                    if !ok(c) {
                        return c.clone();
                    }
                    let mut x = c.clone();
                    put(&mut x, "clip", get(to, "id").cloned());
                    set(&mut x, "at", n(comment_at(song, c) - nan(to, "start")));
                    x
                })
                .collect()
        });
        vec![("comments", Some(Value::Array(all)))]
    };
    let freeing = |mut r: Value, gone: &[Value]| -> Value {
        let after: Vec<Value> = if has(&r, "removed") {
            songs
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != si)
                .map(|(_, s)| s.clone())
                .collect()
        } else {
            songs
                .iter()
                .enumerate()
                .map(|(i, s)| if i == si { r["song"].clone() } else { s.clone() })
                .collect()
        };
        let files: Vec<Value> = gone.iter().flat_map(files_of).collect();
        let (freed, trash) = freed_of(&files, &after);
        set(&mut r, "freed", Value::Array(freed));
        set(&mut r, "trash", Value::Array(trash));
        r
    };
    let clip_list = |t: &Value| list(t, "clips").to_vec();

    match op {
        "lock" => {
            let ids_v = get(msg, "tracks");
            if let Some(Value::Array(want)) = ids_v
                && tracks
                    .iter()
                    .any(|t| truthy(get(t, "sound")) && want.iter().any(|w| same(Some(w), get(t, "id"))))
            {
                return err("An instrument track takes MIDI, not a recording: arm an audio track.");
            }
            if ids_v.is_none() {
                return match busy.first() {
                    Some(b) => err(format!("{} is recording: wait for the take.", b.name)),
                    None => json!({ "lock": { "song": song["id"], "since": now } }),
                };
            }
            let one = json!(1);
            let takes = int_in(def(msg, "takes").or(Some(&one)), 1.0, TRACKS);
            let ids: Option<Vec<Value>> = ids_v
                .and_then(Value::as_array)
                .filter(|a| a.len() as f64 <= TRACKS)
                .map(|a| {
                    let mut u: Vec<Value> = Vec::new();
                    for x in a {
                        if x.is_object() || x.is_array() || !u.iter().any(|y| same(Some(y), Some(x))) {
                            u.push(x.clone());
                        }
                    }
                    u
                });
            let (Some(ids), Some(takes)) = (ids, takes) else {
                return err("Bad tracks to record.");
            };
            if !ids.iter().all(|id| tracks.iter().any(|t| same(get(t, "id"), Some(id)))) {
                return err("That track is gone.");
            }
            if let Some(t) = busy.iter().find(|l| ids.iter().any(|id| lock_has(l, Some(id)))) {
                return err(format!("{} is recording on that track: wait for the take.", t.name));
            }
            tracks_full((takes - ids.len() as f64).max(0.0))
                .or_else(|| clips_full(takes))
                .or_else(|| pieces_full(takes))
                .unwrap_or_else(
                    || json!({ "lock": { "song": song["id"], "tracks": ids, "takes": n(takes), "since": now } }),
                )
        }
        "edit" => {
            let name = if has(msg, "name") {
                plain(get(msg, "name"), 40)
            } else {
                str_of(song, "name").unwrap_or("").to_owned()
            };
            let bpm = if has(msg, "bpm") {
                bpm_of(get(msg, "bpm"))
            } else {
                num(song, "bpm")
            };
            let beats = if has(msg, "beats") {
                int_in(get(msg, "beats"), 1.0, 12.0)
            } else {
                num(song, "beats")
            };
            if name.is_empty() {
                return err("A song needs a name.");
            }
            let Some(bpm) = bpm.filter(|b| *b != 0.0) else {
                return err("The tempo goes from 30 to 300 BPM.");
            };
            let Some(beats) = beats.filter(|b| *b != 0.0) else {
                return err("A bar has 1 to 12 beats.");
            };
            let text: Result<Option<Value>, ()> = match get(msg, "text") {
                None => Ok(get(song, "text").cloned()),
                Some(Value::String(t)) if chars(t) <= SONG_TEXT => {
                    let t = lines_clean(t);
                    let t = trim_end(&t);
                    Ok((!t.is_empty()).then(|| json!(t)))
                }
                Some(_) => Err(()),
            };
            let Ok(text) = text else {
                return err(format!("Song notes are text up to {SONG_TEXT} characters."));
            };
            // the settings (#629): absent keeps, '' / null / 'everyone' clears
            let key = match get(msg, "key") {
                None if !has(msg, "key") => get(song, "key").cloned(),
                Some(Value::String(_)) => Some(plain(get(msg, "key"), 12))
                    .filter(|k| !k.is_empty())
                    .map(Value::String),
                _ => return err("A key is a short text."),
            };
            let count_in = match msg.get("countIn") {
                None => get(song, "countIn").cloned(),
                Some(Value::Null) => None,
                v => match int_in(v, 0.0, 2.0) {
                    Some(x) => Some(n(x)),
                    None => return err("The count-in is 0, 1 or 2 bars."),
                },
            };
            let loop_ = match msg.get("loop") {
                None => get(song, "loop").cloned(),
                Some(Value::Null) => None,
                Some(v) => {
                    let from = int_in(v.get("from"), 0.0, LOOP_BARS - 1.0);
                    let to = int_in(v.get("to"), from.unwrap_or(0.0) + 1.0, LOOP_BARS);
                    let (Some(from), Some(to)) = (from, to) else {
                        return err("A loop goes from one bar to a later one.");
                    };
                    Some(json!({ "from": n(from), "to": n(to) }))
                }
            };
            let editors = match msg.get("editors") {
                None => get(song, "editors").cloned(),
                Some(v) => {
                    let Some(who @ ("everyone" | "creator")) = v.as_str() else {
                        return err("Everyone, or the maker and admins.");
                    };
                    if !mine(song, me) {
                        return err("Only the song's maker or a room admin can change who records and edits.");
                    }
                    (who == "creator").then(|| v.clone())
                }
            };
            if let Some(b) = busy.first() {
                let was = [
                    ("key", &key),
                    ("countIn", &count_in),
                    ("loop", &loop_),
                    ("editors", &editors),
                ];
                if was.iter().any(|(k, v)| get(song, k) != v.as_ref()) {
                    return err(format!(
                        "{} is recording: the song's settings wait for the take.",
                        b.name
                    ));
                }
            }
            let old_bpm = nan(song, "bpm");
            if let Some(b) = busy.first()
                && (bpm != old_bpm || beats != nan(song, "beats"))
            {
                return err(format!(
                    "{} is recording: the tempo and meter wait for the take.",
                    b.name
                ));
            }
            let at = |s: f64| HOUR.min(round(s * old_bpm / bpm));
            let tracks: Vec<Value> = if bpm == old_bpm {
                tracks.to_vec()
            } else {
                tracks
                    .iter()
                    .map(|t| {
                        if !list(t, "clips").iter().any(|c| is_midi(Some(c))) {
                            return t.clone();
                        }
                        let mut t = t.clone();
                        let clips: Vec<Value> = list(&t, "clips")
                            .iter()
                            .map(|c| {
                                if !is_midi(Some(c)) {
                                    return c.clone();
                                }
                                let start = at(nan(c, "start"));
                                let mut c = c.clone();
                                let len = (at(nan(&c, "start") + nan(&c, "length")) - start).max(1.0);
                                set(&mut c, "start", n(start));
                                set(&mut c, "length", n(len));
                                fit_fades(restale(c))
                            })
                            .collect();
                        set(&mut t, "clips", Value::Array(clips));
                        t
                    })
                    .collect()
            };
            changed(
                tracks,
                vec![
                    ("name", Some(json!(name))),
                    ("bpm", Some(n(bpm))),
                    ("beats", Some(n(beats))),
                    ("text", text),
                    ("key", key),
                    ("countIn", count_in),
                    ("loop", loop_),
                    ("editors", editors),
                ],
            )
        }
        "dupsong" => {
            if songs.len() >= SONGS {
                return err(format!("A room holds {SONGS} songs. Delete one first."));
            }
            let mut copy = song.clone();
            del(&mut copy, "byKey");
            del(&mut copy, "editors");
            set(&mut copy, "id", json!(o.uuid));
            set(&mut copy, "name", format!("{} copy", plain(get(song, "name"), 35)));
            set(&mut copy, "by", me.name.clone());
            put(&mut copy, "byKey", by_key_of(me));
            set(&mut copy, "ts", now.clone());
            set(&mut copy, "changed", now.clone());
            json!({ "song": copy })
        }
        "addtrack" => {
            let sound = get(msg, "sound").map(|s| instrument_of(Some(s)));
            if let Some(None) = sound {
                return err("Unknown sound.");
            }
            if let Some(e) = tracks_full(1.0) {
                return e;
            }
            let mut all = tracks.to_vec();
            all.push(new_track(next, get(msg, "name"), me, sound.flatten()));
            changed(all, vec![("next", Some(n(next + 1.0)))])
        }
        "track" => {
            let Some(track) = track else {
                return err("That track is gone.");
            };
            let mut t = track.clone();
            let name = plain(get(msg, "name"), 40);
            if !name.is_empty() {
                set(&mut t, "name", name);
            }
            if let Some(g) = num_in(get(msg, "gain"), 0.0, 2.0) {
                set(&mut t, "gain", n(g));
            }
            if let Some(p) = num_in(get(msg, "pan"), -1.0, 1.0) {
                set(&mut t, "pan", n(p));
            }
            for k in ["stereo", "mute"] {
                if let Some(Value::Bool(b)) = get(msg, k) {
                    set(&mut t, k, *b);
                }
            }
            if let Some(e) = get(msg, "eq") {
                let Some(eq) = eq_of(e) else {
                    return err("A track's EQ is its bands in dB, the mid's frequency and the high-pass.");
                };
                if eq_on(&eq) {
                    set(&mut t, "eq", eq);
                } else {
                    del(&mut t, "eq");
                }
            }
            if let Some(c) = int_in(get(msg, "color"), 0.0, COLORS - 1.0) {
                set(&mut t, "color", n(c));
            }
            if let Some(s) = get(msg, "sound") {
                let sound = instrument_of(Some(s));
                if !truthy(get(track, "sound")) {
                    return err("That track plays audio, not an instrument.");
                }
                let Some(sound) = sound else {
                    return err("Unknown sound.");
                };
                if !get(track, "sound").is_some_and(|s| deep_eq(s, &sound)) {
                    set(&mut t, "sound", sound);
                    set(
                        &mut t,
                        "clips",
                        Value::Array(clip_list(track).into_iter().map(restale).collect()),
                    );
                }
            }
            with_track(t, Vec::new())
        }
        "deltrack" => {
            let Some(track) = track else {
                return err("That track is gone.");
            };
            if !list(track, "clips").iter().all(|c| mine(c, me)) {
                return err("Only an admin can delete a track with someone else's takes.");
            }
            let rest = tracks
                .iter()
                .enumerate()
                .filter(|(i, _)| Some(*i) != ti)
                .map(|(_, t)| t.clone())
                .collect();
            freeing(changed(rest, Vec::new()), list(track, "clips"))
        }
        "midi" => {
            let sound = match track {
                Some(t) => def(t, "sound").cloned(),
                None => instrument_of(get(msg, "sound")),
            };
            if has(msg, "track") && track.is_none() {
                return err("That track is gone.");
            }
            let Some(sound) = sound.filter(|s| truthy(Some(s))) else {
                return err(if track.is_some() {
                    "MIDI goes on an instrument track."
                } else {
                    "Unknown sound."
                });
            };
            let Some((start, _, length)) = place_of(get(msg, "start"), None, get(msg, "length")) else {
                return err("That region has no place on the timeline.");
            };
            let empty = json!([]);
            let Some(notes) = notes_of(def(msg, "notes").or(Some(&empty))) else {
                return notes_bad();
            };
            let full = (if track.is_none() { tracks_full(1.0) } else { None })
                .or_else(|| clips_full(1.0))
                .or_else(|| pieces_full(1.0))
                .or_else(|| notes_full(notes.len() as f64 / 4.0));
            if let Some(f) = full {
                return f;
            }
            let mut t = track
                .cloned()
                .unwrap_or_else(|| new_track(next, get(msg, "name"), me, Some(sound)));
            let next2 = next + if track.is_some() { 1.0 } else { 2.0 };
            let region = obj([
                ("id", Some(n(next2 - 1.0))),
                ("by", Some(json!(me.name))),
                ("byKey", by_key_of(me)),
                ("ts", Some(now.clone())),
                ("start", Some(n(start))),
                ("in", Some(json!(0))),
                ("length", Some(n(length))),
                ("notes", Some(Value::Array(notes))),
                ("v", Some(json!(1))),
                ("stale", Some(json!(true))),
            ]);
            let mut clips = clip_list(&t);
            clips.push(region);
            set(&mut t, "clips", Value::Array(clips));
            let mut all = tracks.to_vec();
            match ti {
                Some(i) => all[i] = t,
                None => all.push(t),
            }
            changed(all, vec![("next", Some(n(next2)))])
        }
        "order" => {
            let ok = get(msg, "tracks").and_then(Value::as_array).is_some_and(|ids| {
                let prims: Vec<&Value> = ids.iter().filter(|x| !x.is_object() && !x.is_array()).collect();
                let dup = prims
                    .iter()
                    .enumerate()
                    .any(|(i, a)| prims[..i].iter().any(|b| same(Some(a), Some(b))));
                ids.len() == tracks.len()
                    && !dup
                    && tracks.iter().all(|t| ids.iter().any(|x| same(Some(x), get(t, "id"))))
            });
            if !ok {
                return err("The tracks changed meanwhile: try again.");
            }
            let ids = list(msg, "tracks");
            changed(
                ids.iter()
                    .filter_map(|id| tracks.iter().find(|t| same(get(t, "id"), Some(id))).cloned())
                    .collect(),
                Vec::new(),
            )
        }
        "clip" => {
            let (Some(track), Some(clip)) = (track, clip) else {
                return err("That take is gone.");
            };
            // ifv: the notes' version an edit was made on (#676): a list of notes replaces them all, so never a stale one
            if has(msg, "ifv") && !same(get(msg, "ifv"), get(clip, "v")) {
                return err("Someone else changed these notes meanwhile: nothing changed. Try again.");
            }
            let mut c = clip.clone();
            if has(msg, "lane") {
                let lanes = list(&c, "lanes").len() as f64;
                let Some(lane) = int_in(get(msg, "lane"), 0.0, lanes - 1.0) else {
                    return err("No such pass.");
                };
                let Some(p) = pick_lane(&c, lane as usize) else {
                    return err("That pass has nothing there.");
                };
                c = p;
            }
            let end = end_of(&c, get(&c, "blob"));
            let window = has(msg, "in") || has(msg, "length");
            if is_midi(Some(&c)) && window {
                let at = match get(msg, "in") {
                    Some(Value::Number(x)) => Some(n(x.as_f64().unwrap_or(0.0).max(0.0))),
                    v => v.filter(|v| !v.is_null()).cloned().or_else(|| get(&c, "in").cloned()),
                };
                let start = def(msg, "start").or_else(|| get(&c, "start")).cloned();
                let length = def(msg, "length").or_else(|| get(&c, "length")).cloned();
                let Some((s, i, l)) = place_of(start.as_ref(), at.as_ref(), length.as_ref()) else {
                    return err("That region has no place on the timeline.");
                };
                let k = ticks_of(nan(song, "bpm"), s - nan(&c, "start"));
                let notes = rebase(list(&c, "notes"), k);
                set(&mut c, "start", n(s));
                set(&mut c, "in", n(i));
                set(&mut c, "length", n(l));
                set(&mut c, "notes", Value::Array(notes));
            } else if window {
                let pick = |k: &str| def(msg, k).or_else(|| get(&c, k)).cloned();
                let (start, at, length) = (pick("start"), pick("in"), pick("length"));
                let Some((s, i, l)) = place_of(start.as_ref(), at.as_ref(), length.as_ref()) else {
                    return err("That take has no place on the timeline.");
                };
                let lanes = list(&c, "lanes");
                let span = lanes.first().is_some_and(|l| truthy(get(l, "blob")))
                    && s >= lanes.iter().map(|l| nan(l, "start")).fold(f64::INFINITY, f64::min)
                    && s + l
                        <= lanes
                            .iter()
                            .map(|x| nan(x, "start") + nan(x, "length"))
                            .fold(f64::NEG_INFINITY, f64::max);
                if i + l > end && !span {
                    return err("A take can't play past the end of its recording.");
                }
                let comp = match truthy(get(&c, "comp")).then(|| cut_comp(list(&c, "comp"), s - nan(&c, "start"), l)) {
                    Some(None) => return err("That take is gone."),
                    comp => comp.flatten(),
                };
                set(&mut c, "start", n(s));
                set(&mut c, "in", n(i));
                set(&mut c, "length", n(l));
                set(&mut c, "end", n(end));
                if let Some(comp) = comp {
                    set(&mut c, "comp", comp);
                }
            } else if has(msg, "start") {
                let delta = int_in(get(msg, "start"), 0.0, HOUR).map_or(f64::NAN, |s| s - nan(&c, "start"));
                if delta.is_nan() || list(&c, "lanes").iter().any(|l| nan(l, "start") + delta < 0.0) {
                    return err("A take can't start before the song.");
                }
                let s = nan(&c, "start") + delta;
                set(&mut c, "start", n(s));
                if has(&c, "lanes") && truthy(get(&c, "lanes")) {
                    let lanes: Vec<Value> = list(&c, "lanes")
                        .iter()
                        .map(|l| {
                            let mut l = l.clone();
                            let s = nan(&l, "start") + delta;
                            set(&mut l, "start", n(s));
                            l
                        })
                        .collect();
                    set(&mut c, "lanes", Value::Array(lanes));
                }
            }
            if let Some(v) = get(msg, "comp") {
                let Some(comp) = comp_of(v, list(&c, "lanes").len(), nan(&c, "length")) else {
                    return err(format!(
                        "A comp needs passes to pick from: up to {COMP} pieces, the first at the take's start."
                    ));
                };
                put(&mut c, "comp", comp);
            }
            if let Some(g) = num_in(get(msg, "gain"), 0.0, GAIN_MAX) {
                set(&mut c, "gain", n(g));
            }
            for k in ["fadeIn", "fadeOut"] {
                if !has(msg, k) {
                    continue;
                }
                let Some(f) = int_in(get(msg, k), 0.0, HOUR) else {
                    return err("A fade is a whole number of samples.");
                };
                set(&mut c, k, n(f));
            }
            if (has(msg, "fadeIn") || has(msg, "fadeOut")) && or0(&c, "fadeIn") + or0(&c, "fadeOut") > nan(&c, "length")
            {
                return err("The fades are longer than the take.");
            }
            if has(msg, "notes") {
                if !is_midi(Some(&c)) {
                    return err("Notes go on an instrument track.");
                }
                let Some(notes) = notes_of(get(msg, "notes")) else {
                    return notes_bad();
                };
                let more = (notes.len() as f64 - list(clip, "notes").len() as f64) / 4.0;
                set(&mut c, "notes", Value::Array(notes));
                if let Some(f) = notes_full(more) {
                    return f;
                }
            }
            if is_midi(Some(&c))
                && (has(msg, "notes")
                    || !same(get(&c, "in"), get(clip, "in"))
                    || !same(get(&c, "length"), get(clip, "length")))
            {
                c = restale(c);
            }
            if has(msg, "to") {
                // to another track (Logic moves regions up and down): the same kind, none being recorded on
                let Some(dest) = tracks.iter().find(|t| same(get(t, "id"), get(msg, "to"))) else {
                    return err("That track is gone.");
                };
                if !same(get(dest, "id"), get(track, "id")) {
                    if let Some(bad) = place_on(dest, &c) {
                        return bad;
                    }
                    let moved = tracks
                        .iter()
                        .map(|x| {
                            let mut x = x.clone();
                            if same(get(&x, "id"), get(track, "id")) {
                                let rest: Vec<Value> = clip_list(&x)
                                    .into_iter()
                                    .filter(|k| !same(get(k, "id"), get(clip, "id")))
                                    .collect();
                                set(&mut x, "clips", Value::Array(rest));
                            } else if same(get(&x, "id"), get(dest, "id")) {
                                let mut all = clip_list(&x);
                                all.push(fit_fades(restale(c.clone())));
                                set(&mut x, "clips", Value::Array(all));
                            }
                            x
                        })
                        .collect();
                    return changed(moved, Vec::new());
                }
            }
            let mut clips = clip_list(track);
            if let Some(i) = ci {
                clips[i] = fit_fades(c);
            }
            with_clips(clips, Vec::new())
        }
        "copy" => {
            // anyone: a new region on the same file (a paste: no upload, so no room used), at msg.start, on msg.to or
            // the same track; its comments stay behind. Deleting it frees the file only once no region plays it.
            let (Some(track), Some(clip)) = (track, clip) else {
                return err("That take is gone.");
            };
            let dest = if has(msg, "to") {
                tracks.iter().find(|t| same(get(t, "id"), get(msg, "to")))
            } else {
                Some(track)
            };
            let Some(dest) = dest else {
                return err("That track is gone.");
            };
            let Some(start) = int_in(get(msg, "start"), 0.0, HOUR) else {
                return err("A take can't start before the song.");
            };
            if !same(get(dest, "id"), get(track, "id"))
                && let Some(bad) = place_on(dest, clip)
            {
                return bad;
            }
            if let Some(f) = clips_full(1.0) {
                return f;
            }
            if let Some(f) = pieces_full(1.0) {
                return f;
            }
            let d = start - nan(clip, "start");
            if list(clip, "lanes").iter().any(|l| nan(l, "start") + d < 0.0) {
                return err("A take can't start before the song.");
            }
            let mut copy = clip.clone();
            set(&mut copy, "id", n(next));
            set(&mut copy, "start", n(start));
            if truthy(get(clip, "lanes")) {
                let lanes = list(clip, "lanes")
                    .iter()
                    .map(|l| {
                        let mut l = l.clone();
                        let at = nan(&l, "start") + d;
                        set(&mut l, "start", n(at));
                        l
                    })
                    .collect();
                set(&mut copy, "lanes", Value::Array(lanes));
            }
            let all = tracks
                .iter()
                .map(|x| {
                    let mut x = x.clone();
                    if same(get(&x, "id"), get(dest, "id")) {
                        let mut clips = clip_list(&x);
                        clips.push(copy.clone());
                        set(&mut x, "clips", Value::Array(clips));
                    }
                    x
                })
                .collect();
            changed(all, vec![("next", Some(n(next + 1.0)))])
        }
        "split" => {
            let (Some(track), Some(clip)) = (track, clip) else {
                return err("That take is gone.");
            };
            let (start, len) = (nan(clip, "start"), nan(clip, "length"));
            let d = int_in(get(msg, "at"), start + 1.0, start + len - 1.0).map_or(f64::NAN, |a| a - start);
            if d.is_nan() {
                return err("Split inside the take.");
            }
            if let Some(f) = clips_full(1.0) {
                return f;
            }
            let end = end_of(clip, get(clip, "blob"));
            let mut a = clip.clone();
            set(&mut a, "length", n(d));
            set(&mut a, "end", n(end));
            del(&mut a, "fadeOut");
            let mut b = clip.clone();
            set(&mut b, "id", n(next));
            set(&mut b, "start", n(start + d));
            set(&mut b, "in", n(nan(clip, "in") + d));
            set(&mut b, "length", n(len - d));
            set(&mut b, "end", n(end));
            del(&mut b, "fadeIn");
            if truthy(get(clip, "comp")) {
                let comp = list(clip, "comp");
                let (Some(ca), Some(cb)) = (cut_comp(comp, 0.0, d), cut_comp(comp, d, len - d)) else {
                    return err("That take is gone.");
                };
                set(&mut a, "comp", ca);
                set(&mut b, "comp", cb);
            }
            if is_midi(Some(clip)) {
                let k = ticks_of(nan(song, "bpm"), d);
                let notes = list(clip, "notes");
                set(&mut a, "notes", Value::Array(notes_where(notes, |t| t < k)));
                set(
                    &mut b,
                    "notes",
                    Value::Array(rebase(&notes_where(notes, |t| t >= k), k)),
                );
                set(&mut a, "v", n(or0(clip, "v") + 1.0));
                del(&mut a, "tail");
            }
            let b_start = start + d;
            let mut extra = vec![("next", Some(n(next + 1.0)))];
            let id = get(clip, "id").cloned();
            extra.extend(reanchor(
                &|c: &Value| same(get(c, "clip"), id.as_ref()) && comment_at(song, c) >= b_start,
                &b,
            ));
            let clips = clip_list(track)
                .into_iter()
                .enumerate()
                .flat_map(|(i, x)| {
                    if Some(i) == ci {
                        vec![fit_fades(a.clone()), fit_fades(b.clone())]
                    } else {
                        vec![x]
                    }
                })
                .collect();
            with_clips(clips, extra)
        }
        "join" => {
            let other = track.and_then(|t| {
                list(t, "clips")
                    .iter()
                    .position(|x| same(get(x, "id"), get(msg, "with")))
            });
            let (Some(track), Some(clip), Some(oi)) = (track, clip, other) else {
                return err("That take is gone.");
            };
            if Some(oi) == ci {
                return err("That take is gone.");
            }
            let other = &list(track, "clips")[oi];
            let ((a, ai), (b, bi)) = if nan(clip, "start") < nan(other, "start") {
                ((clip, ci.unwrap_or(0)), (other, oi))
            } else {
                ((other, oi), (clip, ci.unwrap_or(0)))
            };
            let midi = is_midi(Some(a)) && is_midi(Some(b));
            let (al, bl) = (nan(a, "length"), nan(b, "length"));
            if nan(a, "start") + al != nan(b, "start")
                || (!midi && (!same(get(a, "blob"), get(b, "blob")) || nan(a, "in") + al != nan(b, "in")))
            {
                return err("Only takes split from one recording, side by side, can be joined.");
            }
            if !deep_eq(
                def(a, "lanes").unwrap_or(&Value::Null),
                def(b, "lanes").unwrap_or(&Value::Null),
            ) {
                return err("These parts have different takes in their folders: they can't be joined.");
            }
            if num(a, "gain").unwrap_or(1.0) != num(b, "gain").unwrap_or(1.0) {
                return err("Give both parts the same gain first.");
            }
            let mut j = a.clone();
            set(&mut j, "length", n(al + bl));
            if !midi {
                set(
                    &mut j,
                    "end",
                    n(end_of(a, get(a, "blob")).max(end_of(b, get(b, "blob")))),
                );
            }
            del(&mut j, "fadeOut");
            del(&mut j, "comp");
            if has(b, "fadeOut") {
                put(&mut j, "fadeOut", get(b, "fadeOut").cloned());
            }
            if truthy(get(a, "comp")) || truthy(get(b, "comp")) {
                let own = |c: &Value| -> Vec<Value> {
                    match def(c, "comp") {
                        Some(Value::Array(x)) => x.clone(),
                        _ => vec![piece(get(c, "lane"), 0.0)],
                    }
                };
                let mut all = own(a);
                all.extend(own(b).iter().map(|s| piece(get(s, "lane"), nan(s, "from") + al)));
                let comp: Vec<Value> = all
                    .iter()
                    .enumerate()
                    .filter(|(i, s)| *i == 0 || !same(get(s, "lane"), get(&all[i - 1], "lane")))
                    .map(|(_, s)| s.clone())
                    .collect();
                if comp.len() > COMP {
                    return err(format!("A comp has {COMP} pieces at most."));
                }
                set(&mut j, "comp", Value::Array(comp));
            }
            let id = get(b, "id").cloned();
            let extra = reanchor(&|c: &Value| same(get(c, "clip"), id.as_ref()), &j);
            let joined = |j: Value| -> Vec<Value> {
                clip_list(track)
                    .into_iter()
                    .enumerate()
                    .filter(|(i, _)| *i != bi)
                    .map(|(i, x)| if i == ai { fit_fades(j.clone()) } else { x })
                    .collect()
            };
            if midi {
                let k = ticks_of(nan(song, "bpm"), al);
                let mut all = notes_where(list(a, "notes"), |t| t < k);
                all.extend(rebase(&notes_where(list(b, "notes"), |t| t >= 0.0), -k));
                let Some(notes) = notes_of(Some(&Value::Array(all))) else {
                    return notes_bad();
                };
                set(&mut j, "notes", Value::Array(notes));
                let same_file = same(get(a, "blob"), get(b, "blob")) && nan(a, "in") + al == nan(b, "in");
                if same_file && truthy(get(b, "tail")) {
                    put(&mut j, "tail", get(b, "tail").cloned());
                } else {
                    del(&mut j, "tail");
                }
                set(&mut j, "v", n(or0(a, "v").max(or0(b, "v")) + 1.0));
                if truthy(get(a, "stale")) || truthy(get(b, "stale")) || !same_file {
                    set(&mut j, "stale", true);
                }
                let extra = reanchor(&|c: &Value| same(get(c, "clip"), id.as_ref()), &j);
                return freeing(with_clips(joined(j), extra), std::slice::from_ref(b));
            }
            with_clips(joined(j), extra)
        }
        "delclip" => {
            let (Some(track), Some(clip)) = (track, clip) else {
                return err("That take is gone.");
            };
            if !mine(clip, me) {
                return err("Only whoever recorded it (or an admin) can delete a take.");
            }
            let mut t = track.clone();
            let clips = clip_list(track)
                .into_iter()
                .enumerate()
                .filter(|(i, _)| Some(*i) != ci)
                .map(|(_, c)| c)
                .collect();
            set(&mut t, "clips", Value::Array(clips));
            freeing(with_track(t, Vec::new()), std::slice::from_ref(clip))
        }
        "dellane" => {
            let lanes = clip.map_or(&[][..], |c| list(c, "lanes"));
            let k = int_in(get(msg, "lane"), 0.0, lanes.len() as f64 - 1.0);
            let (Some(track), Some(clip)) = (track, clip) else {
                return err("That take is gone.");
            };
            let Some(k) = k.map(|k| k as usize).filter(|_| lanes.len() >= 2) else {
                return err("No such pass.");
            };
            let l = &lanes[k];
            if !mine(if truthy(get(l, "by")) { l } else { clip }, me) {
                return err("Only whoever recorded it (or an admin) can delete a take.");
            }
            let playing = num(clip, "lane") == Some(k as f64);
            let c = if playing {
                (0..lanes.len())
                    .rev()
                    .filter(|i| *i != k)
                    .find_map(|i| pick_lane(clip, i))
            } else {
                Some(clip.clone())
            };
            let Some(mut c) = c else {
                return err("Pick another take first.");
            };
            let shift = |i: f64| if i > k as f64 { i - 1.0 } else { i };
            let rest: Vec<Value> = list(&c, "lanes")
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != k)
                .map(|(_, l)| l.clone())
                .collect();
            set(&mut c, "lanes", Value::Array(rest.clone()));
            let lane = num(&c, "lane").map(|i| n(shift(i)));
            put(&mut c, "lane", lane);
            if list(&c, "comp").iter().any(|s| num(s, "lane") == Some(k as f64)) {
                del(&mut c, "comp");
            } else if truthy(get(&c, "comp")) {
                let comp = list(&c, "comp")
                    .iter()
                    .map(|s| piece(num(s, "lane").map(|i| n(shift(i))).as_ref(), nan(s, "from")))
                    .collect();
                set(&mut c, "comp", Value::Array(comp));
            }
            if let Some(play) = num(&c, "lane").and_then(|i| rest.get(i as usize)) {
                let (cs, cl) = (nan(&c, "start"), nan(&c, "length"));
                let s = cs.max(nan(play, "start"));
                let e = (cs + cl).min(nan(play, "start") + nan(play, "length"));
                if (!truthy(get(&c, "comp")) || rest.len() == 1) && truthy(get(play, "blob")) && e > s {
                    let i = nan(&c, "in") + s - cs;
                    set(&mut c, "start", n(s));
                    set(&mut c, "in", n(i));
                    set(&mut c, "length", n(e - s));
                }
            }
            if rest.len() == 1 {
                let only = &rest[0];
                let end = end_of(&c, get(&c, "blob"));
                del(&mut c, "lanes");
                del(&mut c, "lane");
                del(&mut c, "comp");
                if end > nan(&c, "in") + nan(&c, "length") {
                    set(&mut c, "end", n(end));
                }
                if truthy(get(only, "by")) {
                    put(&mut c, "by", get(only, "by").cloned());
                    del(&mut c, "byKey");
                    if truthy(get(only, "byKey")) {
                        put(&mut c, "byKey", get(only, "byKey").cloned());
                    }
                }
            }
            let mut t = track.clone();
            let clips = clip_list(track)
                .into_iter()
                .enumerate()
                .map(|(i, x)| if Some(i) == ci { fit_fades(c.clone()) } else { x })
                .collect();
            set(&mut t, "clips", Value::Array(clips));
            let gone = if truthy(get(l, "blob")) {
                vec![l.clone()]
            } else {
                Vec::new()
            };
            freeing(with_track(t, Vec::new()), &gone)
        }
        "marker" => {
            let marks = list(song, "markers");
            let m = if has(msg, "marker") {
                match marks.iter().position(|x| same(get(x, "id"), get(msg, "marker"))) {
                    Some(i) => Some(&marks[i]),
                    None => return err("That marker is gone."),
                }
            } else {
                None
            };
            let del_ = get(msg, "del") == Some(&Value::Bool(true));
            if del_ && m.is_none() {
                return err("That marker is gone.");
            }
            if del_ {
                let rest = marks
                    .iter()
                    .filter(|x| !std::ptr::eq(*x, m.unwrap_or(&Value::Null)))
                    .cloned()
                    .collect();
                return changed(tracks.to_vec(), vec![("markers", Some(Value::Array(rest)))]);
            }
            if m.is_none() && marks.len() >= MARKERS {
                return err(format!("A song holds {MARKERS} markers. Delete one first."));
            }
            let at = match m {
                Some(m) if !has(msg, "at") => num(m, "at"),
                _ => int_in(get(msg, "at"), 0.0, (nan(song, "bpm") * 60.0).floor()),
            };
            let Some(at) = at else {
                return err("A marker sits on a whole beat of the song.");
            };
            let name = plain(get(msg, "name"), 24);
            let mark = json!({
                "id": m.map_or_else(|| n(next), |m| m["id"].clone()),
                "at": n(at),
                "name": if name.is_empty() { m.map_or(json!("Marker"), |m| m["name"].clone()) } else { json!(name) },
            });
            let mut markers: Vec<Value> = marks
                .iter()
                .filter(|x| m.is_none_or(|m| !std::ptr::eq(*x, m)))
                .cloned()
                .collect();
            markers.push(mark);
            markers.sort_by(|a, b| {
                nan(a, "at")
                    .total_cmp(&nan(b, "at"))
                    .then(nan(a, "id").total_cmp(&nan(b, "id")))
            });
            let mut extra = vec![("markers", Some(Value::Array(markers)))];
            if m.is_none() {
                extra.push(("next", Some(n(next + 1.0))));
            }
            changed(tracks.to_vec(), extra)
        }
        "comment" => comment(song, tracks, msg, me, &now, next, track, clip, &changed),
        "delsong" => {
            if let Some(b) = busy.first() {
                return err(format!("{} is recording: wait for the take.", b.name));
            }
            if !mine(song, me) {
                return err("Only whoever made the song (or an admin) can delete it.");
            }
            let clips: Vec<Value> = clips_of(song).cloned().collect();
            freeing(json!({ "removed": song["id"] }), &clips)
        }
        "dry" => dry(songs, song, msg, me, o),
        "upload" => upload(
            songs,
            song,
            msg,
            me,
            o,
            track,
            clip,
            &tracks_full,
            &clips_full,
            &pieces_full,
        ),
        _ => err("Unknown jam change."),
    }
}

/// The song with these tracks and extra fields (jamChange's `changed`).
pub(super) type Changed<'a> = dyn Fn(Vec<Value>, Vec<(&str, Option<Value>)>) -> Value + 'a;
