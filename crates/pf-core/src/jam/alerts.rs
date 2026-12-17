//! What happened in the jam room that is worth an alert while you're away (#630, `renderer/jam.ts` `jamActivity`,
//! `jamVoiceJoined`, `notesArrived`, `gotJamSong`): someone starts jamming in a song's voice, a new song, a new take or
//! track, a note that mentions you or a reply to yours. Pure: the Store feeds it frames and rosters; the `Notifier`
//! decides whether it shows (switches, Do Not Disturb, mutes).
use std::collections::BTreeMap;

use pf_proto::{JamListItem, Member, MemberId, Voice};
use serde::Serialize;
use serde_json::Value;

use crate::alerts::mentions;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum JamAlertKind {
    /// Someone came into a song's jam voice.
    Voice,
    Song,
    Take,
    Note,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct JamAlert {
    pub kind: JamAlertKind,
    pub song: String,
    /// "Ann started jamming on Riff 3".
    pub title: String,
    /// A note that mentions you or answers yours (any other note is only news: it shows when the song's bell is All).
    pub ping: bool,
}

/// The song list as it was (the room's `jams` comes after its `jamSong`), to tell what a song's change added.
#[derive(Default)]
pub struct JamWatch {
    rows: BTreeMap<String, (String, f64, u32)>,
}

fn s<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}

fn n(v: &Value, k: &str) -> Option<f64> {
    v.get(k).and_then(Value::as_f64)
}

impl JamWatch {
    pub fn clear(&mut self) {
        self.rows.clear();
    }

    pub fn list(&mut self, jams: &[JamListItem]) {
        self.rows = jams
            .iter()
            .map(|j| (j.id.0.clone(), (j.name.clone(), j.changed.0 as f64, j.track_count)))
            .collect();
    }

    /// A `jamSong` frame `v`: `me` is our id and name, `members` the roster (to name who it came from).
    pub fn song(&self, v: &Value, me: (&Option<MemberId>, &str), members: &[Member]) -> Vec<JamAlert> {
        let Some(song) = v.get("song") else { return vec![] };
        let from = v
            .get("from")
            .and_then(|f| serde_json::from_value::<MemberId>(f.clone()).ok());
        let Some(from) = from.filter(|f| Some(f) != me.0.as_ref()) else {
            return vec![];
        };
        if song.get("deleted") == Some(&Value::Bool(true)) {
            return vec![];
        }
        let (Some(id), Some(name)) = (s(song, "id"), s(song, "name")) else {
            return vec![];
        };
        let who = members
            .iter()
            .find(|m| m.id == from)
            .map_or("Someone", |m| m.name.as_str());
        let alert = |kind, title: String| JamAlert {
            kind,
            song: id.to_owned(),
            title,
            ping: true,
        };
        if v.get("created") == Some(&Value::Bool(true)) {
            let by = s(song, "by").unwrap_or(who);
            return vec![alert(JamAlertKind::Song, format!("{by} made a new song: {name}"))];
        }
        let changed = n(song, "changed").unwrap_or(f64::NAN);
        // an open's reply, or a move to the Drive (it keeps the time), is no news
        let Some((_, was_changed, was_tracks)) = self.rows.get(id).filter(|(_, c, _)| changed > *c) else {
            return vec![];
        };
        let _ = was_changed;
        let mut out = Vec::new();
        let tracks = song
            .get("tracks")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        let take = tracks
            .iter()
            .flat_map(|t| t.get("clips").and_then(Value::as_array).into_iter().flatten())
            .find(|c| n(c, "ts") == Some(changed));
        let what = if take.is_some() {
            "a take"
        } else if u32::try_from(tracks.len()).unwrap_or(u32::MAX) > *was_tracks {
            "a track"
        } else {
            ""
        };
        if !what.is_empty() {
            let by = take.and_then(|t| s(t, "by")).unwrap_or(who);
            out.push(alert(JamAlertKind::Take, format!("{by} added {what} to {name}")));
        }
        let pings = |text: &str| mentions(text, &["everyone", me.1]);
        let mine = song.get("mine").and_then(Value::as_array);
        for note in song.get("comments").and_then(Value::as_array).into_iter().flatten() {
            let reply = note.get("replies").and_then(Value::as_array).and_then(|r| r.last());
            // every new note or reply is news; one that pings you says so, and the song's bell decides the rest
            let found = if n(note, "ts") == Some(changed) {
                let ping = pings(s(note, "text").unwrap_or(""));
                let by = s(note, "by").unwrap_or(who);
                let what = if ping {
                    "mentioned you in a note on"
                } else {
                    "added a note to"
                };
                Some((ping, format!("{by} {what} {name}")))
            } else {
                reply.filter(|r| n(r, "ts") == Some(changed)).map(|r| {
                    let mine_note = note.get("id").is_some_and(|id| mine.is_some_and(|m| m.contains(id)));
                    let ping = mine_note || pings(s(r, "text").unwrap_or(""));
                    let by = s(r, "by").unwrap_or(who);
                    let what = if ping {
                        "replied to a note on"
                    } else {
                        "replied in a note on"
                    };
                    (ping, format!("{by} {what} {name}"))
                })
            };
            out.extend(found.map(|(ping, t)| JamAlert {
                ping,
                ..alert(JamAlertKind::Note, t)
            }));
        }
        out
    }

    /// A new roster against the last: anyone (not us) who came into a known song's jam voice. The first roster is
    /// skipped (they were already there).
    pub fn roster(&self, before: &[Member], now: &[Member], me: &Option<MemberId>) -> Vec<JamAlert> {
        if before.is_empty() {
            return vec![];
        }
        now.iter()
            .filter(|m| Some(&m.id) != me.as_ref())
            .filter_map(|m| {
                let Voice::In(c) = &m.voice else { return None };
                let id = c.strip_prefix("jam:")?;
                let (name, ..) = self.rows.get(id)?;
                (!before.iter().any(|b| b.id == m.id && b.voice == m.voice)).then(|| JamAlert {
                    kind: JamAlertKind::Voice,
                    song: id.to_owned(),
                    title: format!("{} started jamming on {name}", m.name),
                    ping: true,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use pf_proto::{Ms, SongId};
    use serde_json::json;

    use super::*;

    fn member(id: u32, name: &str, voice: Voice) -> Member {
        serde_json::from_value(json!({"id": id, "name": name, "voice": match voice { Voice::In(c) => json!(c), Voice::Out => json!(false) }, "admin": false})).unwrap()
    }

    fn watch() -> JamWatch {
        let mut w = JamWatch::default();
        w.list(&[JamListItem {
            id: SongId("s1".into()),
            name: "Riff".into(),
            bpm: 120,
            beats: 4,
            by: "ann".into(),
            ts: Ms(1),
            changed: Ms(100),
            track_count: 1,
        }]);
        w
    }

    fn frame(song: &Value, from: u32, created: bool) -> Value {
        json!({"t": "jamSong", "song": song, "from": from, "created": created})
    }

    #[test]
    fn songs_takes_tracks_and_notes() {
        let w = watch();
        let me = (&Some(MemberId(5)), "bob");
        let roster = [member(2, "ann", Voice::Out), member(5, "bob", Voice::Out)];
        let titles = |v: &Value| {
            w.song(v, me, &roster)
                .into_iter()
                .map(|a| (a.kind, a.title))
                .collect::<Vec<_>>()
        };
        let song = |extra: Value| {
            let mut s = json!({"id": "s1", "name": "Riff", "changed": 200, "tracks": [{"clips": []}]});
            s.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            s
        };
        assert_eq!(
            titles(&frame(&song(json!({"by": "ann", "name": "Fresh"})), 2, true))[0].1,
            "ann made a new song: Fresh"
        );
        assert!(titles(&frame(&song(json!({})), 5, true)).is_empty(), "ours");
        assert!(
            titles(&frame(&song(json!({"changed": 100})), 2, false)).is_empty(),
            "an open's reply"
        );
        let take = json!({"tracks": [{"clips": [{"ts": 200, "by": "ann"}]}]});
        assert_eq!(
            titles(&frame(&song(take), 2, false)),
            [(JamAlertKind::Take, "ann added a take to Riff".to_owned())]
        );
        let track = json!({"tracks": [{"clips": []}, {"clips": []}]});
        assert_eq!(
            titles(&frame(&song(track), 2, false))[0].1,
            "Someone added a track to Riff".replace("Someone", "ann")
        );
        let ping = json!({"comments": [{"id": 1, "by": "ann", "ts": 200, "text": "hey @bob"}]});
        assert_eq!(
            titles(&frame(&song(ping), 2, false))[0].1,
            "ann mentioned you in a note on Riff"
        );
        let quiet = json!({"comments": [{"id": 1, "by": "ann", "ts": 200, "text": "hey all"}]});
        let quiet = w.song(&frame(&song(quiet), 2, false), me, &roster);
        assert_eq!(quiet.len(), 1, "news, though no ping");
        assert!(!quiet[0].ping);
        let reply = json!({"mine": [1], "comments": [{"id": 1, "by": "bob", "ts": 50, "text": "x", "replies": [{"by": "ann", "ts": 200, "text": "ok"}]}]});
        assert_eq!(
            titles(&frame(&song(reply), 2, false))[0].1,
            "ann replied to a note on Riff"
        );
    }

    #[test]
    fn a_friend_coming_into_a_songs_jam_voice() {
        let w = watch();
        let me = Some(MemberId(5));
        let before = [member(2, "ann", Voice::Out), member(5, "bob", Voice::Out)];
        let now = [
            member(2, "ann", Voice::In("jam:s1".into())),
            member(5, "bob", Voice::In("jam:s1".into())),
        ];
        let a = w.roster(&before, &now, &me);
        assert_eq!(a.len(), 1, "not us");
        assert_eq!(a[0].title, "ann started jamming on Riff");
        assert!(w.roster(&now, &now, &me).is_empty(), "already there");
        assert!(w.roster(&[], &now, &me).is_empty(), "the first roster");
    }
}
