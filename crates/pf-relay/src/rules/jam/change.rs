//! `jamChange`: one change to one song. Kept one function, as rules.ts has it.

use crate::rules::{Who, plain, str_of};

use serde_json::{Value, json};

use super::{
    CLOSED, Comp, Cx, Extra, HELD, HOUR, JAM_COLORS, JAM_COMP, JAM_GAIN_MAX, JAM_MARKERS, JAM_SONGS, JAM_TRACKS,
    JamOpts, LOOP_BARS, Lock, NOTES_BAD, Place, SONG_TEXT, arr, blank_cc, bpm_of, by_key_into, chars, clips_arr,
    clips_of, comment_at, comment_change, comp_of, comp_of_val, comp_val, copy_key, crlf, cut_comp, del, dry_change,
    duptrack, end_of, eq_of, eq_on, eqv, err, fit_fades, fnum, instrument_of, is_int, is_midi, jam_int, jam_num,
    js_max, js_min, js_round, js_ws, lanes_of, new_track, nn, notes_of, notes_val, notes_vec, notes_where, numv,
    pick_lane, place_of, put_place, rebase, replace_at, restale, set, set_f, ticks_of, tracks_of, truthy,
    upload_change, with_extra,
};

/// `{ t: 'jam', do, song?, ... }` by member `me` on the room's songs: `{song}` (new or changed), `{removed}`, either with
/// `freed`/`trash`, `{upload}`, `{lock}`, `{unlock}` or `{error}`.
pub fn jam_change(songs: &[Value], msg: &Value, me: &Who, o: &JamOpts) -> Value {
    let now = o.now;
    let caps = &o.caps;
    let d = str_of(msg.get("do"));
    if d == "unlock" {
        return json!({ "unlock": true });
    }
    if d == "new" {
        if songs.len() >= JAM_SONGS {
            return err(format!("A room holds {JAM_SONGS} songs. Delete one first."));
        }
        let name = plain(msg.get("name"), 40);
        let mut s = json!({
            "id": uuid::Uuid::new_v4().to_string(),
            "name": if name.is_empty() { "New song".to_string() } else { name },
            "bpm": numv(bpm_of(msg.get("bpm")).unwrap_or(120.0)),
            "beats": numv(jam_int(msg.get("beats"), 1.0, 12.0).unwrap_or(4.0)),
            "by": me.name,
        });
        by_key_into(&mut s, me);
        set(&mut s, "ts", Value::from(now));
        set(&mut s, "changed", Value::from(now));
        set(&mut s, "next", json!(1));
        set(&mut s, "tracks", json!([]));
        return json!({ "song": s });
    }
    let Some(song) = songs.iter().find(|s| eqv(s.get("id"), msg.get("song"))) else {
        return err("That song is gone.");
    };
    let ti = tracks_of(song).iter().position(|t| eqv(t.get("id"), msg.get("track")));
    let ci = ti
        .and_then(|i| tracks_of(song).get(i))
        .and_then(|t| clips_arr(t).iter().position(|c| eqv(c.get("id"), msg.get("clip"))));
    let busy: Vec<&Lock> = o
        .locks
        .iter()
        .filter(|l| l.id != me.id && eqv(Some(&l.song), song.get("id")))
        .collect(); // others recording in this song
    if let Some(whole) = busy.iter().find(|l| l.tracks.is_none()) {
        return err(format!("{} is recording: wait for the take.", whole.name));
    }
    let track = ti.and_then(|i| tracks_of(song).get(i));
    if let Some(t) = track {
        if HELD.contains(&d) {
            if let Some(h) = busy.iter().find(|l| {
                l.tracks
                    .as_ref()
                    .is_some_and(|ts| ts.iter().any(|x| eqv(Some(x), t.get("id"))))
            }) {
                return err(format!(
                    "{} is recording on “{}”: wait for the take.",
                    h.name,
                    str_of(t.get("name"))
                ));
            }
        }
    }
    let res_tracks = busy
        .iter()
        .map(|l| (l.takes as usize).saturating_sub(l.tracks.as_ref().map_or(0, Vec::len)))
        .sum();
    let res_clips = busy.iter().map(|l| l.takes as usize).sum();
    let cx = Cx {
        songs,
        song,
        ti,
        ci,
        me,
        now,
        busy,
        res_tracks,
        res_clips,
    };
    // notes (talk, as the chat) and a copy (the copier's own) stay open; delsong has its own, stricter rule
    if str_of(song.get("editors")) == "creator" && !cx.mine(song) && !matches!(d, "comment" | "dupsong" | "delsong") {
        return err(CLOSED);
    }
    let clip = cx.clip();
    let sid = song.get("id").cloned().unwrap_or(Value::Null);
    let song_next = fnum(song, "next");
    let hr = |m: &str| err(m.to_string());
    let busy_first = || cx.busy.first().map_or(String::new(), |l| l.name.clone());

    match d {
        "lock" => {
            let msg_tracks = msg.get("tracks");
            if let Some(mt) = msg_tracks.and_then(Value::as_array) {
                if tracks_of(song)
                    .iter()
                    .any(|t| truthy(t.get("sound")) && mt.iter().any(|x| eqv(Some(x), t.get("id"))))
                {
                    return hr("An instrument track takes MIDI, not a recording: arm an audio track.");
                }
            }
            if msg_tracks.is_none() {
                return if cx.busy.is_empty() {
                    json!({ "lock": { "song": sid, "since": now } })
                } else {
                    err(format!("{} is recording: wait for the take.", busy_first()))
                };
            }
            let takes = jam_int(Some(nn(msg.get("takes")).unwrap_or(&json!(1))), 1.0, JAM_TRACKS as f64);
            let ids: Option<Vec<Value>> = msg_tracks
                .and_then(Value::as_array)
                .filter(|a| a.len() <= JAM_TRACKS)
                .map(|a| {
                    let mut u: Vec<Value> = vec![];
                    for x in a {
                        if !u.iter().any(|y| eqv(Some(y), Some(x))) {
                            u.push(x.clone());
                        }
                    }
                    u
                });
            let (Some(ids), Some(takes)) = (ids, takes) else {
                return hr("Bad tracks to record.");
            };
            if !ids
                .iter()
                .all(|id| tracks_of(song).iter().any(|t| eqv(t.get("id"), Some(id))))
            {
                return hr("That track is gone.");
            }
            if let Some(t) = cx.busy.iter().find(|l| {
                l.tracks
                    .as_ref()
                    .is_some_and(|ts| ts.iter().any(|x| ids.iter().any(|y| eqv(Some(x), Some(y)))))
            }) {
                return err(format!("{} is recording on that track: wait for the take.", t.name));
            }
            let takes_n = takes as usize;
            cx.tracks_full(takes_n.saturating_sub(ids.len()))
                .or_else(|| cx.clips_full(takes_n))
                .or_else(|| cx.pieces_full(takes_n))
                .unwrap_or_else(
                    || json!({ "lock": { "song": sid, "tracks": ids, "takes": numv(takes), "since": now } }),
                )
        }
        "dry" => dry_change(&cx, songs, msg, me, caps),
        "edit" => {
            let name: Option<Value> = if msg.get("name").is_none() {
                song.get("name").cloned()
            } else {
                Some(Value::String(plain(msg.get("name"), 40)))
            };
            let bpm = if msg.get("bpm").is_none() {
                song.get("bpm").and_then(Value::as_f64)
            } else {
                bpm_of(msg.get("bpm"))
            };
            let beats = if msg.get("beats").is_none() {
                song.get("beats").and_then(Value::as_f64)
            } else {
                jam_int(msg.get("beats"), 1.0, 12.0)
            };
            if !truthy(name.as_ref()) {
                return hr("A song needs a name.");
            }
            let Some(bpm) = bpm.filter(|b| *b != 0.0 && !b.is_nan()) else {
                return hr("The tempo goes from 30 to 300 BPM.");
            };
            let Some(beats) = beats.filter(|b| *b != 0.0 && !b.is_nan()) else {
                return hr("A bar has 1 to 12 beats.");
            };
            let text: Result<Option<Value>, ()> = match msg.get("text") {
                None => Ok(song.get("text").cloned()),
                Some(Value::String(t)) if chars(t) <= SONG_TEXT => {
                    let s = blank_cc(&crlf(t)).trim_end_matches(js_ws).to_string();
                    Ok((!s.is_empty()).then_some(Value::String(s)))
                }
                Some(_) => Err(()),
            };
            let Ok(text) = text else {
                return err(format!("Song notes are text up to {SONG_TEXT} characters."));
            };
            // the settings (#629): absent keeps, '' / null / 'everyone' clears
            let key = match msg.get("key") {
                None => song.get("key").cloned(),
                Some(Value::String(_)) => Some(plain(msg.get("key"), 12))
                    .filter(|k| !k.is_empty())
                    .map(Value::String),
                Some(_) => return hr("A key is a short text."),
            };
            let count_in = match msg.get("countIn") {
                None => song.get("countIn").cloned(),
                Some(Value::Null) => None,
                v => match jam_int(v, 0.0, 2.0) {
                    Some(n) => Some(numv(n)),
                    None => return hr("The count-in is 0, 1 or 2 bars."),
                },
            };
            let loop_ = match msg.get("loop") {
                None => song.get("loop").cloned(),
                Some(Value::Null) => None,
                Some(v) => {
                    let from = jam_int(v.get("from"), 0.0, LOOP_BARS - 1.0);
                    let to = jam_int(v.get("to"), from.unwrap_or(0.0) + 1.0, LOOP_BARS);
                    let (Some(from), Some(to)) = (from, to) else {
                        return hr("A loop goes from one bar to a later one.");
                    };
                    Some(json!({ "from": numv(from), "to": numv(to) }))
                }
            };
            let editors = match msg.get("editors") {
                None => song.get("editors").cloned(),
                Some(v) => {
                    let Some(who @ ("everyone" | "creator")) = v.as_str() else {
                        return hr("Everyone, or the maker and admins.");
                    };
                    if !cx.mine(song) {
                        return hr("Only the song's maker or a room admin can change who records and edits.");
                    }
                    (who == "creator").then(|| v.clone())
                }
            };
            if let Some(b) = cx.busy.first() {
                if bpm != fnum(song, "bpm") || beats != fnum(song, "beats") {
                    return err(format!(
                        "{} is recording: the tempo and meter wait for the take.",
                        b.name
                    ));
                }
            }
            if let Some(b) = cx.busy.first() {
                let was = [
                    ("key", &key),
                    ("countIn", &count_in),
                    ("loop", &loop_),
                    ("editors", &editors),
                ];
                if was.iter().any(|(k, v)| song.get(k) != v.as_ref()) {
                    return err(format!(
                        "{} is recording: the song's settings wait for the take.",
                        b.name
                    ));
                }
            }
            let sbpm = fnum(song, "bpm");
            let at = |s: f64| HOUR.min(js_round(s * sbpm / bpm));
            let tracks: Vec<Value> = if bpm == sbpm {
                tracks_of(song).to_vec()
            } else {
                tracks_of(song)
                    .iter()
                    .map(|t| {
                        if !clips_arr(t).iter().any(is_midi) {
                            return t.clone();
                        }
                        let mut t2 = t.clone();
                        let clips = clips_arr(t)
                            .iter()
                            .map(|c| {
                                if !is_midi(c) {
                                    return c.clone();
                                }
                                let start = at(fnum(c, "start"));
                                let mut r = restale(c);
                                set_f(&mut r, "start", start);
                                set_f(
                                    &mut r,
                                    "length",
                                    (at(fnum(c, "start") + fnum(c, "length")) - start).max(1.0),
                                );
                                fit_fades(r)
                            })
                            .collect();
                        set(&mut t2, "clips", Value::Array(clips));
                        t2
                    })
                    .collect()
            };
            cx.changed(
                tracks,
                vec![
                    ("name", name),
                    ("bpm", Some(numv(bpm))),
                    ("beats", Some(numv(beats))),
                    ("text", text),
                    ("key", key),
                    ("countIn", count_in),
                    ("loop", loop_),
                    ("editors", editors),
                ],
            )
        }
        "dupsong" => {
            if songs.len() >= JAM_SONGS {
                return err(format!("A room holds {JAM_SONGS} songs. Delete one first."));
            }
            let mut copy = song.clone();
            del(&mut copy, "byKey");
            del(&mut copy, "editors"); // the copy is theirs: open to all until they say
            set(&mut copy, "id", Value::String(uuid::Uuid::new_v4().to_string()));
            set(
                &mut copy,
                "name",
                Value::String(format!("{} copy", plain(song.get("name"), 35))),
            );
            set(&mut copy, "by", Value::String(me.name.clone()));
            by_key_into(&mut copy, me);
            set(&mut copy, "ts", Value::from(now));
            set(&mut copy, "changed", Value::from(now));
            json!({ "song": copy })
        }
        "duptrack" => duptrack::change(&cx),
        "addtrack" => {
            let sound = msg.get("sound").and_then(|s| instrument_of(Some(s)));
            if msg.get("sound").is_some() && sound.is_none() {
                return hr("Unknown sound.");
            }
            if let Some(e) = cx.tracks_full(1) {
                return e;
            }
            let mut tracks = tracks_of(song).to_vec();
            tracks.push(new_track(
                song.get("next").cloned().unwrap_or(Value::Null),
                msg.get("name"),
                me,
                sound,
            ));
            cx.changed(tracks, vec![("next", Some(numv(song_next + 1.0)))])
        }
        "track" => {
            let Some(track) = track else {
                return hr("That track is gone.");
            };
            let mut t = track.clone();
            let n = plain(msg.get("name"), 40);
            if !n.is_empty() {
                set(&mut t, "name", Value::String(n));
            }
            if let Some(g) = jam_num(msg.get("gain"), 0.0, 2.0) {
                set_f(&mut t, "gain", g);
            }
            if let Some(p) = jam_num(msg.get("pan"), -1.0, 1.0) {
                set_f(&mut t, "pan", p);
            }
            for k in ["stereo", "mute"] {
                if let Some(Value::Bool(b)) = msg.get(k) {
                    set(&mut t, k, Value::Bool(*b));
                }
            }
            if let Some(e) = msg.get("eq") {
                let Some(eq) = eq_of(Some(e)) else {
                    return hr("A track's EQ is its bands in dB, the mid's frequency and the high-pass.");
                };
                if eq_on(Some(&eq)) {
                    set(&mut t, "eq", eq);
                } else {
                    del(&mut t, "eq");
                }
            }
            if let Some(c) = jam_int(msg.get("color"), 0.0, JAM_COLORS as f64 - 1.0) {
                set_f(&mut t, "color", c);
            }
            if let Some(s) = msg.get("sound") {
                let sound = instrument_of(Some(s));
                if !truthy(track.get("sound")) {
                    return hr("That track plays audio, not an instrument.");
                }
                let Some(sound) = sound else {
                    return hr("Unknown sound.");
                };
                if Some(&sound) != track.get("sound") {
                    set(&mut t, "sound", sound);
                    set(
                        &mut t,
                        "clips",
                        Value::Array(clips_arr(track).iter().map(restale).collect()),
                    );
                }
            }
            cx.with_track(t, vec![])
        }
        "deltrack" => {
            let Some(track) = track else {
                return hr("That track is gone.");
            };
            if !clips_arr(track).iter().all(|c| cx.mine(c)) {
                return hr("Only an admin can delete a track with someone else's takes.");
            }
            let tracks = tracks_of(song)
                .iter()
                .enumerate()
                .filter(|(i, _)| Some(*i) != ti)
                .map(|(_, t)| t.clone())
                .collect();
            cx.freeing(cx.changed(tracks, vec![]), clips_arr(track))
        }
        "midi" => {
            let sound = match track {
                Some(t) => t.get("sound").filter(|s| truthy(Some(s))).cloned(),
                None => instrument_of(msg.get("sound")),
            };
            if msg.get("track").is_some() && track.is_none() {
                return hr("That track is gone.");
            }
            let Some(sound) = sound else {
                return hr(if track.is_some() {
                    "MIDI goes on an instrument track."
                } else {
                    "Unknown sound."
                });
            };
            let place = place_of(msg.get("start"), None, msg.get("length"));
            let empty = json!([]);
            let notes = notes_of(Some(nn(msg.get("notes")).unwrap_or(&empty)));
            let Some(place) = place else {
                return hr("That region has no place on the timeline.");
            };
            let Some(notes) = notes else { return hr(NOTES_BAD) };
            let full = (if track.is_none() { cx.tracks_full(1) } else { None })
                .or_else(|| cx.clips_full(1))
                .or_else(|| cx.pieces_full(1))
                .or_else(|| cx.notes_full(notes.len() as f64 / 4.0));
            if let Some(f) = full {
                return f;
            }
            let t = track.cloned().unwrap_or_else(|| {
                new_track(
                    song.get("next").cloned().unwrap_or(Value::Null),
                    msg.get("name"),
                    me,
                    Some(sound),
                )
            });
            let next = song_next + if track.is_some() { 1.0 } else { 2.0 };
            let mut clip = json!({ "id": numv(next - 1.0), "by": me.name });
            by_key_into(&mut clip, me);
            set(&mut clip, "ts", Value::from(now));
            put_place(
                &mut clip,
                Place {
                    start: place.start,
                    at: place.at,
                    length: place.length,
                },
            );
            set(&mut clip, "notes", notes_val(&notes));
            set(&mut clip, "v", json!(1));
            set(&mut clip, "stale", Value::Bool(true));
            let mut r = t;
            let mut clips = clips_arr(&r).to_vec();
            clips.push(clip);
            set(&mut r, "clips", Value::Array(clips));
            let tracks = if track.is_some() {
                replace_at(tracks_of(song), ti, r)
            } else {
                [tracks_of(song), &[r]].concat()
            };
            cx.changed(tracks, vec![("next", Some(numv(next)))])
        }
        "order" => {
            let ids = msg.get("tracks").and_then(Value::as_array);
            let st = tracks_of(song);
            let ok = ids.is_some_and(|ids| {
                ids.len() == st.len()
                    && ids
                        .iter()
                        .enumerate()
                        .all(|(i, x)| !ids.iter().take(i).any(|y| eqv(Some(x), Some(y))))
                    && st.iter().all(|t| ids.iter().any(|x| eqv(Some(x), t.get("id"))))
            });
            let Some(ids) = ids.filter(|_| ok) else {
                return hr("The tracks changed meanwhile: try again.");
            };
            cx.changed(
                ids.iter()
                    .filter_map(|id| st.iter().find(|t| eqv(t.get("id"), Some(id))).cloned())
                    .collect(),
                vec![],
            )
        }
        "clip" => {
            let (Some(track), Some(clip)) = (track, clip) else {
                return hr("That take is gone.");
            };
            // ifv: the notes' version an edit was made on (#676): a list of notes replaces them all, so never a stale one
            if msg.get("ifv").is_some() && !eqv(msg.get("ifv"), clip.get("v")) {
                return hr("Someone else changed these notes meanwhile: nothing changed. Try again.");
            }
            let mut c = clip.clone(); // unknown fields (newer apps') stay
            if let Some(lv) = msg.get("lane") {
                let nl = lanes_of(&c).len() as f64;
                let Some(lane) = jam_int(Some(lv), 0.0, nl - 1.0) else {
                    return hr("No such pass.");
                };
                let Some(p) = pick_lane(&c, lane as usize) else {
                    return hr("That pass has nothing there.");
                };
                c = p;
            }
            let end = end_of(&c, None);
            let cget = |k: &str| c.get(k).cloned();
            let (m_start, m_in, m_len) = (
                nn(msg.get("start")).cloned().or_else(|| cget("start")),
                msg.get("in"),
                msg.get("length"),
            );
            if is_midi(&c) && (m_in.is_some() || m_len.is_some()) {
                // a MIDI region renders anew: any length; its old bounce stays in place, its notes stay where they sound unless sent
                let in_v = match m_in {
                    Some(v) if v.is_number() => numv(v.as_f64().unwrap_or(0.0).max(0.0)),
                    Some(Value::Null) | None => cget("in").unwrap_or(Value::Null),
                    Some(v) => v.clone(),
                };
                let len_v = nn(m_len).cloned().or_else(|| cget("length"));
                let Some(p) = place_of(m_start.as_ref(), Some(&in_v), len_v.as_ref()) else {
                    return hr("That region has no place on the timeline.");
                };
                let notes = rebase(&notes_vec(&c), ticks_of(fnum(song, "bpm"), p.start - fnum(&c, "start")));
                put_place(&mut c, p);
                set(&mut c, "notes", notes_val(&notes));
            } else if m_in.is_some() || m_len.is_some() {
                let in_v = nn(m_in).cloned().or_else(|| cget("in"));
                let len_v = nn(m_len).cloned().or_else(|| cget("length"));
                let Some(p) = place_of(m_start.as_ref(), in_v.as_ref(), len_v.as_ref()) else {
                    return hr("That take has no place on the timeline.");
                };
                // a retake folder may also span its takes on the timeline (intoFolder grows it past its window's file)
                let ls = lanes_of(&c);
                let span = ls.first().is_some_and(|l| truthy(l.get("blob")))
                    && p.start >= js_min(ls.iter().map(|l| fnum(l, "start")))
                    && p.start + p.length <= js_max(ls.iter().map(|l| fnum(l, "start") + fnum(l, "length")));
                if p.at + p.length > end && !span {
                    return hr("A take can't play past the end of its recording.");
                }
                let comp =
                    truthy(c.get("comp")).then(|| cut_comp(&comp_of_val(&c), p.start - fnum(&c, "start"), p.length));
                put_place(&mut c, p);
                set_f(&mut c, "end", end);
                if let Some(cp) = comp {
                    set(&mut c, "comp", comp_val(&cp));
                }
            } else if let Some(sv) = msg.get("start") {
                let delta = jam_int(Some(sv), 0.0, HOUR).map_or(f64::NAN, |s| s - fnum(&c, "start"));
                if delta.is_nan() || lanes_of(&c).iter().any(|l| fnum(l, "start") + delta < 0.0) {
                    return hr("A take can't start before the song.");
                }
                let ns = fnum(&c, "start") + delta;
                if c.get("lanes").is_some_and(|l| truthy(Some(l))) {
                    let ls: Vec<Value> = lanes_of(&c)
                        .iter()
                        .map(|l| {
                            let mut l2 = l.clone();
                            set_f(&mut l2, "start", fnum(l, "start") + delta);
                            l2
                        })
                        .collect();
                    set(&mut c, "lanes", Value::Array(ls));
                }
                set_f(&mut c, "start", ns);
            }
            if let Some(cv) = msg.get("comp") {
                let Some(comp) = comp_of(cv, c.get("lanes"), fnum(&c, "length")) else {
                    return err(format!(
                        "A comp needs passes to pick from: up to {JAM_COMP} pieces, the first at the take's start."
                    ));
                };
                match comp {
                    Some(v) => set(&mut c, "comp", v),
                    None => del(&mut c, "comp"),
                }
            }
            if let Some(g) = jam_num(msg.get("gain"), 0.0, JAM_GAIN_MAX) {
                set_f(&mut c, "gain", g);
            }
            for k in ["fadeIn", "fadeOut"] {
                let Some(v) = msg.get(k) else { continue };
                match jam_int(Some(v), 0.0, HOUR) {
                    Some(x) => set_f(&mut c, k, x),
                    None => return hr("A fade is a whole number of samples."),
                }
            }
            let fin = nn(c.get("fadeIn")).and_then(Value::as_f64).unwrap_or(0.0);
            let fout = nn(c.get("fadeOut")).and_then(Value::as_f64).unwrap_or(0.0);
            if (msg.get("fadeIn").is_some() || msg.get("fadeOut").is_some()) && fin + fout > fnum(&c, "length") {
                return hr("The fades are longer than the take.");
            }
            if let Some(nv) = msg.get("notes") {
                if !is_midi(&c) {
                    return hr("Notes go on an instrument track.");
                }
                let Some(notes) = notes_of(Some(nv)) else {
                    return hr(NOTES_BAD);
                };
                set(&mut c, "notes", notes_val(&notes));
                if let Some(f) = cx.notes_full((notes.len() as f64 - arr(clip, "notes").len() as f64) / 4.0) {
                    return f;
                }
            }
            // what the bounce must follow (a move, gain or fades don't change it)
            if is_midi(&c)
                && (msg.get("notes").is_some()
                    || !eqv(c.get("in"), clip.get("in"))
                    || !eqv(c.get("length"), clip.get("length")))
            {
                c = restale(&c);
            }
            if msg.get("to").is_some() {
                // to another track (Logic moves regions up and down): the same kind, none being recorded on
                let Some(dest) = tracks_of(song).iter().find(|t| eqv(t.get("id"), msg.get("to"))) else {
                    return hr("That track is gone.");
                };
                if !eqv(dest.get("id"), track.get("id")) {
                    if let Some(bad) = cx.place_on(dest, &c) {
                        return bad;
                    }
                    let moved = tracks_of(song)
                        .iter()
                        .map(|x| {
                            let mut x = x.clone();
                            if eqv(x.get("id"), track.get("id")) {
                                let rest: Vec<Value> = clips_arr(&x)
                                    .iter()
                                    .filter(|k| !eqv(k.get("id"), clip.get("id")))
                                    .cloned()
                                    .collect();
                                set(&mut x, "clips", Value::Array(rest));
                            } else if eqv(x.get("id"), dest.get("id")) {
                                let mut all = clips_arr(&x).to_vec();
                                all.push(fit_fades(restale(&c)));
                                set(&mut x, "clips", Value::Array(all));
                            }
                            x
                        })
                        .collect();
                    return cx.changed(moved, vec![]);
                }
            }
            let clips = clips_arr(track)
                .iter()
                .enumerate()
                .map(|(i, x)| if Some(i) == ci { fit_fades(c.clone()) } else { x.clone() })
                .collect();
            cx.with_clips(clips, vec![])
        }
        "copy" => {
            // anyone: a new region on the same file (a paste: no upload, so no room used), at msg.start, on msg.to or
            // the same track; its comments stay behind. Deleting it frees the file only once no region plays it.
            let (Some(track), Some(clip)) = (track, clip) else {
                return hr("That take is gone.");
            };
            let dest = if msg.get("to").is_some() {
                tracks_of(song).iter().find(|t| eqv(t.get("id"), msg.get("to")))
            } else {
                Some(track)
            };
            let Some(dest) = dest else {
                return hr("That track is gone.");
            };
            let Some(start) = jam_int(msg.get("start"), 0.0, HOUR) else {
                return hr("A take can't start before the song.");
            };
            if !eqv(dest.get("id"), track.get("id")) {
                if let Some(bad) = cx.place_on(dest, clip) {
                    return bad;
                }
            }
            if let Some(e) = cx.clips_full(1) {
                return e;
            }
            if let Some(e) = cx.pieces_full(1) {
                return e;
            }
            let dd = start - fnum(clip, "start");
            if lanes_of(clip).iter().any(|l| fnum(l, "start") + dd < 0.0) {
                return hr("A take can't start before the song.");
            }
            let mut copy = clip.clone();
            set(&mut copy, "id", numv(song_next));
            set_f(&mut copy, "start", start);
            if truthy(clip.get("lanes")) {
                let lanes: Vec<Value> = lanes_of(clip)
                    .iter()
                    .map(|l| {
                        let mut l = l.clone();
                        let at = fnum(&l, "start") + dd;
                        set_f(&mut l, "start", at);
                        l
                    })
                    .collect();
                set(&mut copy, "lanes", Value::Array(lanes));
            }
            let all = tracks_of(song)
                .iter()
                .map(|x| {
                    let mut x = x.clone();
                    if eqv(x.get("id"), dest.get("id")) {
                        let mut clips = clips_arr(&x).to_vec();
                        clips.push(copy.clone());
                        set(&mut x, "clips", Value::Array(clips));
                    }
                    x
                })
                .collect();
            cx.changed(all, vec![("next", Some(numv(song_next + 1.0)))])
        }
        "split" => {
            let (Some(track), Some(clip)) = (track, clip) else {
                return hr("That take is gone.");
            };
            let cs = fnum(clip, "start");
            let dd = jam_int(msg.get("at"), cs + 1.0, cs + fnum(clip, "length") - 1.0).map_or(f64::NAN, |x| x - cs);
            if dd.is_nan() {
                return hr("Split inside the take.");
            }
            if let Some(e) = cx.clips_full(1) {
                return e;
            }
            let end = end_of(clip, None);
            let mut a = clip.clone();
            set_f(&mut a, "length", dd);
            set_f(&mut a, "end", end);
            del(&mut a, "fadeOut"); // the first half keeps the fade-in, the second the fade-out
            let mut b = clip.clone();
            set(&mut b, "id", numv(song_next));
            set_f(&mut b, "start", cs + dd);
            set_f(&mut b, "in", fnum(clip, "in") + dd);
            set_f(&mut b, "length", fnum(clip, "length") - dd);
            set_f(&mut b, "end", end);
            del(&mut b, "fadeIn");
            if truthy(clip.get("comp")) {
                let cc = comp_of_val(clip);
                set(&mut a, "comp", comp_val(&cut_comp(&cc, 0.0, dd)));
                let bl = fnum(&b, "length");
                set(&mut b, "comp", comp_val(&cut_comp(&cc, dd, bl)));
            }
            if is_midi(clip) {
                // notes split at the seam; the halves share the bounce, so the right one's window holds the decay
                let k = ticks_of(fnum(song, "bpm"), dd);
                let nv = notes_vec(clip);
                set(&mut a, "notes", notes_val(&notes_where(&nv, |t| t < k)));
                set(&mut b, "notes", notes_val(&rebase(&notes_where(&nv, |t| t >= k), k)));
                set_f(
                    &mut a,
                    "v",
                    nn(clip.get("v")).and_then(Value::as_f64).unwrap_or(0.0) + 1.0,
                );
                del(&mut a, "tail");
            }
            let bstart = fnum(&b, "start");
            let cid = clip.get("id");
            let re = cx.reanchor(|n| eqv(n.get("clip"), cid) && comment_at(song, n) >= bstart, &b);
            let clips = clips_arr(track)
                .iter()
                .enumerate()
                .flat_map(|(i, x)| {
                    if Some(i) == ci {
                        vec![fit_fades(a.clone()), fit_fades(b.clone())]
                    } else {
                        vec![x.clone()]
                    }
                })
                .collect();
            cx.with_clips(clips, with_extra(vec![("next", Some(numv(song_next + 1.0)))], re))
        }
        "join" => {
            let clips = track.map_or(&[][..], clips_arr);
            let io = clips.iter().position(|x| eqv(x.get("id"), msg.get("with")));
            let (Some(ci), Some(io)) = (ci, io) else {
                return hr("That take is gone.");
            };
            if ci == io {
                return hr("That take is gone.");
            }
            let (Some(clip), Some(other)) = (clips.get(ci), clips.get(io)) else {
                return hr("That take is gone.");
            };
            let (ia, ib) = if fnum(clip, "start") < fnum(other, "start") {
                (ci, io)
            } else {
                (io, ci)
            };
            let (Some(a), Some(b)) = (clips.get(ia), clips.get(ib)) else {
                return hr("That take is gone.");
            };
            let midi = is_midi(a) && is_midi(b); // MIDI regions side by side join whatever their bounces: it renders anew
            if fnum(a, "start") + fnum(a, "length") != fnum(b, "start")
                || (!midi && (!eqv(a.get("blob"), b.get("blob")) || fnum(a, "in") + fnum(a, "length") != fnum(b, "in")))
            {
                return hr("Only takes split from one recording, side by side, can be joined.");
            }
            // one take folder: a retake recorded into one half only would lose its file
            if a.get("lanes").unwrap_or(&Value::Null) != b.get("lanes").unwrap_or(&Value::Null) {
                return hr("These parts have different takes in their folders: they can't be joined.");
            }
            if nn(a.get("gain")).and_then(Value::as_f64).unwrap_or(1.0)
                != nn(b.get("gain")).and_then(Value::as_f64).unwrap_or(1.0)
            {
                return hr("Give both parts the same gain first.");
            }
            let mut j = a.clone();
            set_f(&mut j, "length", fnum(a, "length") + fnum(b, "length"));
            if !midi {
                set_f(&mut j, "end", end_of(a, None).max(end_of(b, None)));
            }
            del(&mut j, "fadeOut");
            del(&mut j, "comp");
            if let Some(f) = b.get("fadeOut") {
                set(&mut j, "fadeOut", f.clone());
            }
            if truthy(a.get("comp")) || truthy(b.get("comp")) {
                // one comp: each part's own, or the pass it plays
                let lane_of = |x: &Value| nn(x.get("lane")).and_then(Value::as_f64).unwrap_or(f64::NAN);
                let ac = if truthy(a.get("comp")) {
                    comp_of_val(a)
                } else {
                    vec![(lane_of(a), 0.0)]
                };
                let bc = if truthy(b.get("comp")) {
                    comp_of_val(b)
                } else {
                    vec![(lane_of(b), 0.0)]
                };
                let mut all = ac;
                all.extend(bc.into_iter().map(|(l, f)| (l, f + fnum(a, "length"))));
                let merged: Comp = all
                    .iter()
                    .enumerate()
                    .filter(|(i, s)| *i == 0 || all.get(i - 1).is_none_or(|p| p.0 != s.0))
                    .map(|(_, s)| *s)
                    .collect();
                if merged.len() > JAM_COMP {
                    return err(format!("A comp has {JAM_COMP} pieces at most."));
                }
                set(&mut j, "comp", comp_val(&merged));
            }
            let bid = b.get("id");
            if midi {
                // each part's notes within its own window (hidden ones in the seam would overlap the other part), a's bounce
                let k = ticks_of(fnum(song, "bpm"), fnum(a, "length"));
                let mut all = notes_where(&notes_vec(a), |t| t < k);
                all.extend(rebase(&notes_where(&notes_vec(b), |t| t >= 0.0), -k));
                let Some(jn) = notes_of(Some(&notes_val(&all))) else {
                    return hr(NOTES_BAD);
                };
                set(&mut j, "notes", notes_val(&jn));
                let same = eqv(a.get("blob"), b.get("blob")) && fnum(a, "in") + fnum(a, "length") == fnum(b, "in"); // a split's halves: b's decay is j's
                match b.get("tail").filter(|t| same && truthy(Some(t))) {
                    Some(t) => set(&mut j, "tail", t.clone()),
                    None => del(&mut j, "tail"),
                }
                let va = nn(a.get("v")).and_then(Value::as_f64).unwrap_or(0.0);
                let vb = nn(b.get("v")).and_then(Value::as_f64).unwrap_or(0.0);
                set_f(&mut j, "v", va.max(vb) + 1.0);
                if truthy(a.get("stale")) || truthy(b.get("stale")) || !same {
                    set(&mut j, "stale", Value::Bool(true));
                }
                let jj = fit_fades(j);
                let re = cx.reanchor(|n| eqv(n.get("clip"), bid), &jj);
                let nc = clips
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| *i != ib)
                    .map(|(i, x)| if i == ia { jj.clone() } else { x.clone() })
                    .collect();
                return cx.freeing(cx.with_clips(nc, with_extra(vec![], re)), std::slice::from_ref(b)); // b's own bounce
            }
            let jj = fit_fades(j);
            let re = cx.reanchor(|n| eqv(n.get("clip"), bid), &jj);
            let nc = clips
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != ib)
                .map(|(i, x)| if i == ia { jj.clone() } else { x.clone() })
                .collect();
            cx.with_clips(nc, with_extra(vec![], re))
        }
        "delclip" => {
            let (Some(track), Some(clip)) = (track, clip) else {
                return hr("That take is gone.");
            };
            if !cx.mine(clip) {
                return hr("Only whoever recorded it (or an admin) can delete a take.");
            }
            let mut t = track.clone();
            set(
                &mut t,
                "clips",
                Value::Array(
                    clips_arr(track)
                        .iter()
                        .enumerate()
                        .filter(|(i, _)| Some(*i) != ci)
                        .map(|(_, x)| x.clone())
                        .collect(),
                ),
            );
            cx.freeing(cx.with_track(t, vec![]), std::slice::from_ref(clip))
        }
        "dellane" => {
            // a take out of a take folder: by who recorded it (or an admin); its file goes once nothing plays it
            let Some(clip) = clip else {
                return hr("That take is gone.");
            };
            let lanes = lanes_of(clip);
            let k = jam_int(msg.get("lane"), 0.0, lanes.len() as f64 - 1.0);
            let l = k.and_then(|k| lanes.get(k as usize));
            let (Some(k), Some(l)) = (k.map(|k| k as usize), l) else {
                return hr("No such pass.");
            };
            if lanes.len() < 2 {
                return hr("No such pass.");
            }
            if !cx.mine(if truthy(l.get("by")) { l } else { clip }) {
                return hr("Only whoever recorded it (or an admin) can delete a take.");
            }
            // it plays: the newest other take plays instead
            let cur = is_int(clip.get("lane"));
            let mut c = if cur == Some(k as f64) {
                (0..lanes.len())
                    .rev()
                    .filter(|i| *i != k)
                    .find_map(|i| pick_lane(clip, i))
            } else {
                Some(clip.clone())
            };
            let Some(mut cl) = c.take() else {
                return hr("Pick another take first.");
            };
            let shift = |i: f64| if i > k as f64 { i - 1.0 } else { i };
            let new_lanes: Vec<Value> = lanes_of(&cl)
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != k)
                .map(|(_, x)| x.clone())
                .collect();
            let lane = shift(fnum(&cl, "lane"));
            set(&mut cl, "lanes", Value::Array(new_lanes.clone()));
            set_f(&mut cl, "lane", lane);
            if truthy(cl.get("comp")) {
                let cc = comp_of_val(&cl);
                if cc.iter().any(|s| s.0 == k as f64) {
                    del(&mut cl, "comp");
                } else {
                    set(
                        &mut cl,
                        "comp",
                        comp_val(&cc.iter().map(|s| (shift(s.0), s.1)).collect::<Vec<_>>()),
                    );
                }
            }
            // one take plays (no comp, or one take left): a folder grown to span a retake back to that take's range
            if let Some(play) =
                is_int(cl.get("lane")).and_then(|i| if i >= 0.0 { new_lanes.get(i as usize) } else { None })
            {
                let s = fnum(&cl, "start").max(fnum(play, "start"));
                let e = (fnum(&cl, "start") + fnum(&cl, "length")).min(fnum(play, "start") + fnum(play, "length"));
                if (!truthy(cl.get("comp")) || new_lanes.len() == 1) && truthy(play.get("blob")) && e > s {
                    let ni = fnum(&cl, "in") + s - fnum(&cl, "start");
                    set_f(&mut cl, "start", s);
                    set_f(&mut cl, "in", ni);
                    set_f(&mut cl, "length", e - s);
                }
            }
            if new_lanes.len() == 1 {
                // one take left: a plain clip again (its file's end kept for trims), that take's maker's
                let only = new_lanes.first().cloned().unwrap_or(Value::Null);
                let end = end_of(&cl, None);
                del(&mut cl, "lanes");
                del(&mut cl, "lane");
                del(&mut cl, "comp");
                if end > fnum(&cl, "in") + fnum(&cl, "length") {
                    set_f(&mut cl, "end", end);
                }
                if truthy(only.get("by")) {
                    copy_key(&mut cl, &only, "by");
                    del(&mut cl, "byKey");
                    if truthy(only.get("byKey")) {
                        copy_key(&mut cl, &only, "byKey");
                    }
                }
            }
            let Some(track) = track else {
                return hr("That take is gone.");
            };
            let mut t = track.clone();
            let fitted = fit_fades(cl);
            set(
                &mut t,
                "clips",
                Value::Array(
                    clips_arr(track)
                        .iter()
                        .enumerate()
                        .map(|(i, x)| if Some(i) == ci { fitted.clone() } else { x.clone() })
                        .collect(),
                ),
            );
            let gone: Vec<Value> = if truthy(l.get("blob")) { vec![l.clone()] } else { vec![] };
            cx.freeing(cx.with_track(t, vec![]), &gone)
        }
        "marker" => {
            // anyone: add one (no marker id: at, name), move or rename one (at and/or name), or delete one (del)
            let marks = arr(song, "markers");
            let mi = msg
                .get("marker")
                .and_then(|id| marks.iter().position(|x| eqv(x.get("id"), Some(id))));
            if (msg.get("marker").is_some() && mi.is_none())
                || (msg.get("del") == Some(&Value::Bool(true)) && mi.is_none())
            {
                return hr("That marker is gone.");
            }
            let m = mi.and_then(|i| marks.get(i));
            let rest: Vec<Value> = marks
                .iter()
                .enumerate()
                .filter(|(i, _)| Some(*i) != mi)
                .map(|(_, x)| x.clone())
                .collect();
            if msg.get("del") == Some(&Value::Bool(true)) {
                return cx.changed(tracks_of(song).to_vec(), vec![("markers", Some(Value::Array(rest)))]);
            }
            if m.is_none() && marks.len() >= JAM_MARKERS {
                return err(format!("A song holds {JAM_MARKERS} markers. Delete one first."));
            }
            let at = match m {
                Some(m) if msg.get("at").is_none() => Some(fnum(m, "at")),
                _ => jam_int(msg.get("at"), 0.0, (fnum(song, "bpm") * 60.0).floor()), // an hour of the song
            };
            let Some(at) = at else {
                return hr("A marker sits on a whole beat of the song.");
            };
            let nm = plain(msg.get("name"), 24);
            let name = if !nm.is_empty() {
                Value::String(nm)
            } else if let Some(m) = m {
                m.get("name").cloned().unwrap_or(Value::Null)
            } else {
                Value::String("Marker".into())
            };
            let id = m.map_or_else(|| numv(song_next), |m| m.get("id").cloned().unwrap_or(Value::Null));
            let mut markers = rest;
            markers.push(json!({ "id": id, "at": numv(at), "name": name }));
            markers.sort_by(|x, y| {
                let da = fnum(x, "at") - fnum(y, "at");
                let d = if da != 0.0 && !da.is_nan() {
                    da
                } else {
                    fnum(x, "id") - fnum(y, "id")
                };
                d.partial_cmp(&0.0).unwrap_or(std::cmp::Ordering::Equal)
            });
            let mut extra: Extra = vec![("markers", Some(Value::Array(markers)))];
            if m.is_none() {
                extra.push(("next", Some(numv(song_next + 1.0))));
            }
            cx.changed(tracks_of(song).to_vec(), extra)
        }
        "comment" => comment_change(&cx, msg, song_next),
        "delsong" => {
            if let Some(b) = cx.busy.first() {
                return err(format!("{} is recording: wait for the take.", b.name));
            }
            if !cx.mine(song) {
                return hr("Only whoever made the song (or an admin) can delete it.");
            }
            let all: Vec<Value> = clips_of(song).into_iter().cloned().collect();
            cx.freeing(json!({ "removed": sid }), &all)
        }
        "upload" => upload_change(&cx, songs, msg, me, caps),
        _ => hr("Unknown jam change."),
    }
}
