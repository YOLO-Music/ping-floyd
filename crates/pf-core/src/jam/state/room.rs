//! The room around the songs: welcome, roster, the voice we're in, and a reconnect.

use std::collections::BTreeMap;

use pf_proto::{JamListItem, Member, MemberId, Voice};

use serde_json::json;

use crate::jam::rules::Lock;

use super::{Effects, JamEvent, JamState};

impl JamState {
    // ---- the room ----

    /// A welcome (a first join or a reconnect): who we are, the list, and the open song again.
    pub fn welcome(&mut self, me: MemberId, name: &str, room: &str, jams: Vec<JamListItem>, now: u64) -> Effects {
        let mut fx = Effects::default();
        if self.room != room {
            room.clone_into(&mut self.room);
            self.moving = None; // its rows are the old room's
            self.load_kept();
            self.evict_cache();
        }
        // an upload asked for before the drop: its answer is lost, so it's asked again
        self.up = None;
        self.me = Some(me);
        name.clone_into(&mut self.name);
        self.list = jams;
        self.online = true;
        // an op sent before the drop may or may not have landed: the song that comes says which; never sent twice. The
        // unsent ones, every song's, go now.
        let (lost, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pending).into_iter().partition(|p| p.sent);
        self.pending = keep.into();
        if !lost.is_empty() {
            self.status = Some("Reconnected: check your last edit.".into());
        }
        // nor is it known what ids it made, if any: the edits waiting on them can't go
        for p in lost {
            self.drop_made(&p.song, p.makes);
        }
        self.forget_guesses();
        if let Some(o) = &mut self.open {
            o.fresh = false;
            o.dirty = true;
            fx.send.push(json!({ "t": "jam", "do": "open", "song": o.id }));
        }
        // a take under way: the room may have forgotten its record lock, so it's asked for again; one that ended
        // meanwhile is let go
        let ours = serde_json::to_value(&self.me).unwrap_or_default();
        if self.unlock_owed {
            self.locks.retain(|l| l.id != ours);
            self.direct(json!({ "t": "jam", "do": "unlock" }), now, &mut fx);
        } else if let Some((song, tracks)) = self.asked.clone() {
            // under whatever member id we have now
            let m = json!({ "t": "jam", "do": "lock", "song": song, "tracks": tracks, "takes": self.takes.max(1) });
            self.direct(m, now, &mut fx);
        }
        fx.send.push(self.together.start_round(now));
        self.refresh(now, &mut fx);
        fx
    }

    /// The socket closed: the open song stays, read-only.
    pub fn offline(&mut self) {
        self.online = false;
        self.paint();
    }

    /// Left the room: nothing carries over.
    pub fn reset(&mut self) {
        let (db, dir, have) = (
            std::mem::take(&mut self.db),
            self.dir.take(),
            std::mem::take(&mut self.have),
        );
        *self = Self {
            layout: self.layout.clone(),
            db,
            dir,
            have,
            move_seq: self.move_seq, // a view may still show the song it had
            ..Self::default()
        };
        self.paint();
    }

    pub fn list(&mut self, jams: Vec<JamListItem>) {
        self.list = jams;
        self.paint();
    }

    /// The roster: whose record locks hold what, and whether we're an admin.
    pub fn roster(&mut self, members: &[Member], now: u64) -> Effects {
        let locks: Vec<Lock> = members
            .iter()
            .filter_map(|m| {
                Some(Lock {
                    id: serde_json::to_value(&m.id).ok()?,
                    name: m.name.clone(),
                    song: serde_json::to_value(m.rec.as_ref()?).ok()?,
                    tracks: m
                        .rec_tracks
                        .as_ref()
                        .and_then(|t| serde_json::to_value(t).ok()?.as_array().cloned()),
                    takes: 0.0,
                })
            })
            .collect();
        let admin = members.iter().any(|m| Some(&m.id) == self.me.as_ref() && m.admin);
        if locks != self.locks || admin != self.admin {
            self.touch();
        }
        let me = self.me.as_ref().and_then(|m| serde_json::to_value(m).ok());
        if self.online && !locks.iter().any(|l| Some(&l.id) == me.as_ref()) {
            self.unlock_owed = false;
        }
        self.locks = locks;
        if self.asked.is_some()
            && let Some(song) = self.held()
        {
            self.take = Some(song);
        }
        self.admin = admin;
        let mut fx = Effects::default();
        self.names = members.iter().map(|m| (u64::from(m.id.0), m.name.clone())).collect();
        let dragging = self.drags.len();
        self.drags.retain(|id, _| self.names.contains_key(id));
        if dragging != self.drags.len() {
            self.touch();
        }
        let mut voices: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for m in members {
            if let Voice::In(c) = &m.voice
                && let Some(id) = c.strip_prefix("jam:")
            {
                voices.entry(id.to_owned()).or_default().push(m.name.clone());
            }
        }
        if voices != self.voices {
            self.voices = voices;
            self.touch();
        }
        let voice = members
            .iter()
            .find(|m| Some(&m.id) == self.me.as_ref())
            .and_then(|m| match &m.voice {
                Voice::In(c) => Some(c.clone()),
                Voice::Out => None,
            });
        // the room put us elsewhere (another device took the voice, a refused move): as if we asked
        self.set_voice(voice, now, &mut fx);
        self.refresh(now, &mut fx);
        fx
    }

    /// We asked for `voice` (another channel, or out). What plays in the old channel ends now, as today's `voiceChanged`:
    /// the room's answer hands over the new channel's click and play before the roster that shows us there (#1171), so
    /// waiting for the roster would drop them.
    pub fn voice_asked(&mut self, voice: Option<String>, now: u64) -> Effects {
        let mut fx = Effects::default();
        self.set_voice(voice, now, &mut fx);
        self.refresh(now, &mut fx);
        fx
    }

    /// Into `voice`: another channel is another click and play.
    fn set_voice(&mut self, voice: Option<String>, now: u64, fx: &mut Effects) {
        if voice == self.voice {
            return;
        }
        self.voice = voice;
        fx.events
            .extend(self.together.left_voice().into_iter().map(JamEvent::Together));
        if self.voice.is_some() && self.together.stale(now) {
            fx.send.push(self.together.start_round(now));
        }
    }
}
