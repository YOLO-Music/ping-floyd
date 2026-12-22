//! What one change works with: the song, who asks, the caps and the closures over them.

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
use crate::rules::{Who, my_key, plain, str_of};

use serde_json::{Value, json};

use super::{
    Cx, Extra, JAM_CLIPS, JAM_SEGMENTS, JAM_SONG_NOTES, JAM_TRACKS, by_key_into, byk, clips_arr, clips_of, comment_at,
    del, eqv, err, files_of, fnum, freed_of, is_midi, lanes_of, notes_in, segments_of, set, set_f, set_opt, tracks_of,
    truthy,
};

/// After an edit: a note on a region follows it to its track (a move, or its old track deleted); one on a region whose window shifted stays where it sounds; one on a region that went stays where
/// it was, on its track; one on a track that went covers the whole song.
fn settle(old: &Value, tracks: &[Value], comments: Option<Value>) -> Option<Value> {
    let list = match comments {
        Some(Value::Array(l)) if !l.is_empty() => l,
        other => return other,
    };
    let now: Vec<&Value> = tracks.iter().flat_map(|t| clips_arr(t).iter()).collect();
    let was = clips_of(old);
    fn find<'a>(v: &[&'a Value], id: Option<&Value>) -> Option<&'a Value> {
        id.and_then(|i| v.iter().copied().find(|c| eqv(c.get("id"), Some(i))))
    }
    let out = list
        .iter()
        .map(|note| {
            let mut n = note.clone();
            let on = |t: &&Value| clips_arr(t).iter().any(|c| eqv(c.get("id"), note.get("clip")));
            if note.get("track").is_some() && note.get("clip").is_some() {
                if let Some(id) = tracks.iter().find(on).and_then(|t| t.get("id")) {
                    set(&mut n, "track", id.clone());
                }
            }
            let n = &n;
            let a = find(&was, n.get("clip"));
            let b = find(&now, n.get("clip"));
            if let (Some(a), Some(b)) = (a, b) {
                if !eqv(a.get("in"), b.get("in"))
                    || !eqv(a.get("lane"), b.get("lane"))
                    || !eqv(a.get("blob"), b.get("blob"))
                {
                    let mut x = n.clone();
                    set_f(&mut x, "at", fnum(a, "start") + fnum(n, "at") - fnum(b, "start"));
                    return x;
                }
            }
            let track_ok = n
                .get("track")
                .is_none_or(|_| tracks.iter().any(|t| eqv(t.get("id"), n.get("track"))));
            if (n.get("clip").is_none() || b.is_some()) && track_ok {
                return n.clone();
            }
            let mut x = n.clone();
            del(&mut x, "clip");
            del(&mut x, "track");
            set_f(&mut x, "at", comment_at(old, n));
            if let (Some(t), true) = (n.get("track"), n.get("track").is_some() && track_ok) {
                set(&mut x, "track", t.clone());
            }
            x
        })
        .collect();
    Some(Value::Array(out))
}

pub(super) fn with_notes(old: &Value, mut s: Value) -> Value {
    if truthy(old.get("comments")) {
        let c = settle(old, tracks_of(&s), old.get("comments").cloned());
        set_opt(&mut s, "comments", c);
    }
    s
}

// ---------- tracks

pub(super) fn new_track(id: Value, name: Option<&Value>, me: &Who, sound: Option<Value>) -> Value {
    let n = plain(name, 40);
    let mut t = json!({
        "id": id,
        "name": if n.is_empty() { format!("{}'s track", me.name) } else { n },
        "by": me.name,
        "gain": 1, "pan": 0, "stereo": true, "mute": false,
        "clips": []
    });
    by_key_into(&mut t, me);
    if let Some(s) = sound {
        set(&mut t, "sound", s);
    }
    t
}

pub(super) fn replace_at(items: &[Value], i: Option<usize>, x: Value) -> Vec<Value> {
    items
        .iter()
        .enumerate()
        .map(|(j, y)| if Some(j) == i { x.clone() } else { y.clone() })
        .collect()
}

impl<'a> Cx<'a> {
    pub(super) fn track(&self) -> Option<&'a Value> {
        self.ti.and_then(|i| tracks_of(self.song).get(i))
    }

    pub(super) fn clip(&self) -> Option<&'a Value> {
        self.track().and_then(|t| self.ci.and_then(|i| clips_arr(t).get(i)))
    }

    pub(super) fn counting(n: usize) -> &'static str {
        if n > 0 {
            ", counting the takes being recorded"
        } else {
            ""
        }
    }

    pub(super) fn tracks_full(&self, more: usize) -> Option<Value> {
        (tracks_of(self.song).len() + self.res_tracks + more > JAM_TRACKS).then(|| {
            err(format!(
                "A song holds {JAM_TRACKS} tracks{}. Delete one first.",
                Self::counting(self.res_tracks)
            ))
        })
    }

    pub(super) fn clips_full(&self, more: usize) -> Option<Value> {
        (clips_of(self.song).len() + self.res_clips + more > JAM_CLIPS).then(|| {
            err(format!(
                "A song holds {JAM_CLIPS} takes{}. Delete some first.",
                Self::counting(self.res_clips)
            ))
        })
    }

    pub(super) fn notes_full(&self, more: f64) -> Option<Value> {
        (notes_in(self.song) + more > JAM_SONG_NOTES)
            .then(|| err(format!("A song holds {JAM_SONG_NOTES} notes. Delete some first.")))
    }

    pub(super) fn pieces_full(&self, more: usize) -> Option<Value> {
        (segments_of(self.song) + (self.res_clips + more) as f64 > JAM_SEGMENTS as f64).then(|| {
            err(format!(
                "A song plays {JAM_SEGMENTS} pieces at most{}: join or delete some first.",
                Self::counting(self.res_clips)
            ))
        })
    }

    /// A region may go on this track: the same kind (audio or instrument), and nobody recording there.
    pub(super) fn place_on(&self, dest: &Value, c: &Value) -> Option<Value> {
        let midi = is_midi(c);
        if truthy(dest.get("sound")) != midi {
            return Some(err(if midi {
                "A MIDI region goes on an instrument track."
            } else {
                "Audio goes on an audio track: this one plays an instrument."
            }));
        }
        self.busy
            .iter()
            .find(|l| {
                l.tracks
                    .as_ref()
                    .is_some_and(|ts| ts.iter().any(|x| eqv(Some(x), dest.get("id"))))
            })
            .map(|h| {
                err(format!(
                    "{} is recording on “{}”: wait for the take.",
                    h.name,
                    str_of(dest.get("name"))
                ))
            })
    }

    /// Made by me (its byKey; an item from before byKey: its name), or I'm an admin; a take folder: every take over it too.
    pub(super) fn mine(&self, x: &Value) -> bool {
        self.me.admin
            || ((if let Some(k) = byk(x) {
                my_key(Some(k), self.me)
            } else {
                x.get("by").and_then(Value::as_str) == Some(self.me.name.as_str())
            }) && lanes_of(x).iter().all(|l| !truthy(l.get("by")) || self.mine(l)))
    }

    pub(super) fn changed(&self, tracks: Vec<Value>, extra: Extra) -> Value {
        let src = match extra.iter().find(|(k, _)| *k == "comments") {
            Some((_, v)) => v.clone(),
            None => self.song.get("comments").cloned(),
        };
        let comments = settle(self.song, &tracks, src);
        let mut s = self.song.clone();
        for (k, v) in extra {
            set_opt(&mut s, k, v);
        }
        set(&mut s, "tracks", Value::Array(tracks));
        if let Some(c) = comments {
            set(&mut s, "comments", c);
        }
        set(&mut s, "changed", Value::from(self.now));
        json!({ "song": s })
    }

    pub(super) fn with_track(&self, t: Value, extra: Extra) -> Value {
        self.changed(replace_at(tracks_of(self.song), self.ti, t), extra)
    }

    pub(super) fn with_clips(&self, clips: Vec<Value>, extra: Extra) -> Value {
        let mut t = self.track().cloned().unwrap_or(Value::Null);
        set(&mut t, "clips", Value::Array(clips));
        let r = self.with_track(t, extra);
        let rc = self.res_clips as f64;
        let after = r.get("song").map_or(0.0, segments_of) + rc;
        if after > (JAM_SEGMENTS as f64).max(segments_of(self.song) + rc) {
            return err(format!(
                "A song plays {JAM_SEGMENTS} pieces at most{}: join or delete some first.",
                Self::counting(self.res_clips)
            ));
        }
        r
    }

    /// Song notes on the region `to` instead (a split's right part, a join's whole), at the same place.
    pub(super) fn reanchor(&self, ok: impl Fn(&Value) -> bool, to: &Value) -> Option<(&'static str, Option<Value>)> {
        let all = self.song.get("comments").filter(|c| truthy(Some(c)))?;
        let list = all
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|n| {
                        if !ok(n) {
                            return n.clone();
                        }
                        let mut x = n.clone();
                        set_opt(&mut x, "clip", to.get("id").cloned());
                        set_f(&mut x, "at", comment_at(self.song, n) - fnum(to, "start"));
                        x
                    })
                    .collect()
            })
            .unwrap_or_default();
        Some(("comments", Some(Value::Array(list))))
    }

    /// A delete: what it frees, against the songs as they are after it.
    pub(super) fn freeing(&self, mut r: Value, gone: &[Value]) -> Value {
        let files: Vec<Value> = gone.iter().flat_map(files_of).collect();
        let (freed, trash) = if truthy(r.get("removed")) {
            freed_of(&files, self.songs.iter().filter(|x| !std::ptr::eq(*x, self.song)))
        } else {
            let rs = r.get("song").cloned();
            freed_of(
                &files,
                self.songs.iter().map(|x| {
                    if std::ptr::eq(x, self.song) {
                        rs.as_ref().unwrap_or(x)
                    } else {
                        x
                    }
                }),
            )
        };
        set(&mut r, "freed", Value::Array(freed));
        set(&mut r, "trash", Value::Array(trash));
        r
    }
}

pub(super) fn with_extra(mut e: Extra, more: Option<(&'static str, Option<Value>)>) -> Extra {
    e.extend(more);
    e
}
