//! The jam room's side of the room: `room-core.ts`'s `jam` handler, `jamDone`, and host.ts's tickets and `jamSave`.
use pf_proto::JAM_VOICE_GAP_MS;
use serde_json::{Value, json};
use tokio::sync::oneshot;

use super::{Member, Room};
use crate::rules::{
    Who,
    chat::{LIM_JAM_EDIT, LIM_JAM_UPLOAD, LIM_OPEN, SEND, history_for, int_of, now_ms, truthy},
    jam::{self, JamCaps, JamLock, JamOpts},
    str_of,
};

/// What the HTTP side asks of the room.
pub enum HttpEvent {
    /// An upload's ticket: one use. A used one answers with its blob (a retry whose answer was lost, #1078).
    Ticket {
        ticket: String,
        reply: oneshot::Sender<Result<TicketAnswer, (u16, String)>>,
    },
    /// An upload that didn't land (or was cut off): its retry asks a new ticket.
    Failed { ticket: String },
    /// May this key download jam audio (a connected member's)?
    Key { key: String, reply: oneshot::Sender<bool> },
    /// An upload's bytes are on disk as `blob`.
    Landed {
        ticket: String,
        up: Value,
        blob: String,
        generation: u64,
        reply: oneshot::Sender<Result<(), (u16, String)>>,
    },
}

/// What a ticket's POST gets.
pub enum TicketAnswer {
    /// A fresh ticket: the upload it announced, and the room generation it was asked in.
    Fresh(Value, u64),
    /// A used ticket whose upload landed: its blob again.
    Landed(String),
}

/// The most used tickets kept for retries (the oldest go first).
const LANDED_MAX: usize = 1000;

impl Room {
    /// A jam event as a small line in the song's chat (`room-core.ts` `jamLine`): its own frame, never a `chat`.
    fn jam_line(&mut self, from: u32, name: &str, song: &str, kind: &str) {
        let words = match kind {
            "voice" => "started jamming",
            "take" => "added a take",
            _ => "made this song",
        };
        let entry = json!({"channel": format!("jam:{song}"), "from": from, "name": name,
            "text": format!("{name} {words}"), "ts": now_ms(), "system": kind});
        if let Value::Object(entry) = entry {
            let e = self.save_chat(entry);
            self.all(&json!({"t": "system", "msg": e}));
        }
    }

    /// Someone came into a song's jam voice: said once per 10 minutes a song, read from its chat.
    pub(super) fn jam_voiced(&mut self, id: u32, song: &str) {
        let now = now_ms();
        let said = self.hist(&format!("jam:{song}")).iter().any(|m| {
            str_of(m.get("system")) == "voice"
                && m.get("ts")
                    .and_then(Value::as_u64)
                    .is_some_and(|t| now.saturating_sub(t) < JAM_VOICE_GAP_MS)
        });
        if let Some(name) = self.who_of(id).map(|w| w.name)
            && !said
        {
            self.jam_line(id, &name, song, "voice");
        }
    }

    /// A used ticket's blob; `""` while its upload is under way. Oldest out past `LANDED_MAX`.
    pub(super) fn mark_landed(&mut self, ticket: &str, blob: &str) {
        if self.landed.insert(ticket.to_string(), blob.to_string()).is_none() {
            self.landed_order.push_back(ticket.to_string());
        }
        while self.landed_order.len() > LANDED_MAX {
            if let Some(old) = self.landed_order.pop_front() {
                self.landed.remove(&old);
            }
        }
    }

    fn riffs(&self) -> Vec<Value> {
        jam::riffs_in(
            &self
                .history
                .iter()
                .flat_map(|(_, m)| m.iter().cloned())
                .collect::<Vec<_>>(),
        )
    }

    fn jam_members(&self) -> Vec<jam::JamMember> {
        self.members.values().map(Member::jam_member).collect()
    }

    pub(super) fn jam_message(&mut self, id: u32, msg: &Value) {
        let Some(d) = msg.get("do").and_then(Value::as_str).map(str::to_string) else {
            return;
        };
        let Some(me) = self.who_of(id) else { return };
        if d == "open" {
            let song = self
                .jams
                .iter()
                .find(|s| s.get("id") == msg.get("song") && msg.get("song").is_some())
                .cloned();
            let c = song.as_ref().map(|s| format!("jam:{}", str_of(s.get("id"))));
            if let Some(c) = &c {
                if self.limit("open", id, LIM_OPEN, Some(&id.to_string())).is_some() {
                    self.send(id, &json!({"t": "jamChat", "channel": c, "rationed": true})); // the app keeps what it has
                } else {
                    let last: Vec<Value> = self
                        .hist(c)
                        .iter()
                        .filter(|m| m.get("deleted").is_none())
                        .cloned()
                        .collect();
                    let (system, last): (Vec<Value>, Vec<Value>) = last[last.len().saturating_sub(SEND)..]
                        .iter()
                        .cloned()
                        .partition(|m| m.get("system").is_some());
                    let (mut history, mine) = history_for(vec![(c.clone(), last)], &me);
                    let msgs = history.pop().map(|(_, m)| m).unwrap_or_default();
                    let mut out = json!({"t": "jamChat", "channel": c, "msgs": msgs, "mine": mine});
                    if !system.is_empty() {
                        out["system"] = system.into();
                    }
                    self.send(id, &out);
                }
            }
            if let Some(m) = self.members.get_mut(&id) {
                m.song = song.as_ref().map(|s| str_of(s.get("id")).to_owned());
            }
            let body = match &song {
                Some(s) => jam::jam_song_for(s, &me, &jam::jam_shown(s)),
                None => json!({"id": str_of(msg.get("song")).chars().take(40).collect::<String>(), "deleted": true}),
            };
            return self.send(id, &json!({"t": "jamSong", "song": body}));
        }
        let upload = matches!(d.as_str(), "upload" | "dry" | "riff" | "file");
        let req = int_of(msg.get("req")).and_then(|r| u32::try_from(r).ok()).unwrap_or(0);
        let fail = |s: &Self, e: &str| {
            s.send(
                id,
                &if upload {
                    json!({"t": "jamTicket", "req": req, "error": e})
                } else {
                    json!({"t": "notice", "text": e})
                },
            );
        };
        // per address: uploads always, edits (each a save) unless exempt
        let ip = self.me(id).map(|m| m.ip.clone()).unwrap_or_default();
        let slow = if upload {
            self.ration("jamUpload", &ip, LIM_JAM_UPLOAD)
        } else {
            self.limit("jamEdit", id, LIM_JAM_EDIT, None)
        };
        if let Some(e) = slow {
            return fail(self, e);
        }
        let now = now_ms();
        let locks = jam::jam_locks_of(&self.jam_members(), now);
        let change = if d == "riff" {
            let caps = JamCaps {
                riffs: self.riffs(),
                ..JamCaps::default()
            };
            jam::riff_change(&self.jams, msg, &me, &self.chats_of(msg), &caps)
        } else {
            let caps = JamCaps {
                riffs: if upload { self.riffs() } else { vec![] },
                ..JamCaps::default()
            };
            jam::jam_change(&self.jams, msg, &me, &JamOpts { now, locks, caps })
        };
        if let Some(e) = change.get("error").and_then(Value::as_str) {
            return fail(self, e);
        }
        if change.get("lock").is_some_and(truthy) || change.get("unlock").is_some_and(truthy) {
            let lock = change.get("lock").and_then(Value::as_object).map(|l| JamLock {
                song: l.get("song").cloned().unwrap_or(Value::Null),
                tracks: l.get("tracks").and_then(Value::as_array).cloned(),
                takes: l
                    .get("takes")
                    .and_then(|t| int_of(Some(t)))
                    .and_then(|t| u32::try_from(t).ok()),
                since: l.get("since").and_then(Value::as_u64).unwrap_or(now),
            });
            if let Some(m) = self.members.get_mut(&id) {
                m.jam_lock = lock; // the record lock: rec in the roster
            }
            return self.push_roster(None);
        }
        if !upload {
            return self.jam_done(&change, id, &me.name, d == "new" || d == "dupsong");
        }
        // an upload's ticket: its bytes come over HTTP
        self.tickets
            .retain(|_, t| t.get("until").and_then(Value::as_u64).is_some_and(|u| now <= u));
        // an upload whose request vanished before it began never says it failed
        let late = |t: &Value| t.get("until").and_then(Value::as_u64).is_none_or(|u| now > u);
        let gone: Vec<String> = self
            .underway
            .iter()
            .filter(|(_, t)| late(t))
            .map(|(k, _)| k.clone())
            .collect();
        for t in gone {
            self.forget_landed(&t);
        }
        let open = self
            .tickets
            .values()
            .chain(self.underway.values())
            .filter(|t| int_of(t.get("id")) == Some(i64::from(id)))
            .count();
        if open >= jam::JAM_TICKETS {
            return fail(
                self,
                &format!("You have {} uploads going: wait for one to finish.", jam::JAM_TICKETS),
            );
        }
        // what others are sending counts too: each fits the room alone, all of them together may not
        let size = |t: &Value| t.get("size").and_then(Value::as_f64).unwrap_or(0.0);
        let coming: f64 = self.tickets.values().chain(self.underway.values()).map(size).sum();
        let new = change.get("upload").map_or(0.0, size);
        if coming > 0.0 && jam::jam_used(&self.jams, None, &self.riffs(), false) + coming + new > jam::JAM_ROOM_MAX {
            return fail(self, "The uploads going fill the room: wait for them to finish.");
        }
        let ticket = uuid::Uuid::new_v4().to_string();
        let mut t = change
            .get("upload")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        t.insert("by".into(), me.name.clone().into());
        if let Some(k) = &me.by_key {
            t.insert("byKey".into(), k.clone().into());
        }
        t.insert("id".into(), id.into());
        t.insert("until".into(), (now + jam::JAM_TICKET_MS).into());
        self.tickets.insert(ticket.clone(), Value::Object(t));
        self.send(id, &json!({"t": "jamTicket", "req": req, "ticket": ticket}));
    }

    /// A jam change stored, then everyone told: the song (each their own mine) or that it's gone, then the list.
    fn jam_done(&mut self, change: &Value, from: u32, name: &str, created: bool) {
        let song = change.get("song").filter(|s| truthy(s)).cloned();
        let removed = change.get("removed").and_then(Value::as_str).map(str::to_string);
        // stored: the song, or it and its chat gone, and freed audio
        let next: Vec<Value> = match (&removed, &song) {
            (Some(r), _) => self
                .jams
                .iter()
                .filter(|s| s.get("id").and_then(Value::as_str) != Some(r))
                .cloned()
                .collect(),
            (None, Some(s)) if self.jams.iter().any(|x| x.get("id") == s.get("id")) => self
                .jams
                .iter()
                .map(|x| {
                    if x.get("id") == s.get("id") {
                        s.clone()
                    } else {
                        x.clone()
                    }
                })
                .collect(),
            (None, Some(s)) => self.jams.iter().cloned().chain([s.clone()]).collect(),
            (None, None) => self.jams.clone(),
        };
        if let Some(r) = &removed
            && let Some(i) = self.history.iter().position(|(k, _)| *k == format!("jam:{r}"))
        {
            let (_, gone) = self.history.remove(i); // its chat goes with it
            self.free_riffs(&gone);
        }
        self.jams = next;
        let freed: Vec<String> = change
            .get("freed")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|b| b.as_str().map(str::to_string)).collect())
            .unwrap_or_default();
        self.unlinks.extend(freed);
        let seen = song.as_ref().map(jam::jam_shown);
        let ids: Vec<u32> = self.members.keys().copied().collect();
        for m in ids {
            let mut out = json!({"t": "jamSong", "from": from});
            match (&song, &removed, &seen, self.who_of(m)) {
                (Some(s), _, Some(seen), Some(w)) => out["song"] = jam::jam_song_for(s, &w, seen),
                (_, Some(r), _, _) => out["song"] = json!({"id": r, "deleted": true}),
                _ => continue,
            }
            if created {
                out["created"] = true.into();
            }
            self.send(m, &out);
        }
        self.all(&json!({"t": "jams", "jams": jam::jam_list(&self.jams)}));
        if let Some(r) = removed {
            let v = format!("jam:{r}");
            let mut any = false;
            for m in self.members.values_mut().filter(|m| m.voice.as_deref() == Some(&v)) {
                super::out_of_voice(m);
                any = true;
            }
            if any {
                self.push_roster(None);
            }
        }
        if let Some(song) = song.as_ref().map(|s| str_of(s.get("id")))
            && (created || change.get("take").is_some_and(truthy))
        {
            self.jam_line(from, name, song, if created { "song" } else { "take" });
        }
    }

    pub fn http_event(&mut self, e: HttpEvent) {
        match e {
            HttpEvent::Key { key, reply } => {
                let _ = reply.send(self.members.values().any(|m| m.jam_key.as_deref() == Some(&key)));
            }
            HttpEvent::Ticket { ticket, reply } => {
                let r = match self.tickets.remove(&ticket) {
                    None => match self.landed.get(&ticket).map(String::as_str) {
                        Some("") => Err((409, "That upload is still on its way.".to_string())),
                        Some(blob) => Ok(TicketAnswer::Landed(blob.to_string())),
                        None => Err((403, "That upload ticket was used, or is unknown.".to_string())),
                    },
                    Some(up) if up.get("until").and_then(Value::as_u64).is_none_or(|u| now_ms() > u) => {
                        Err((403, "That upload ticket expired.".to_string()))
                    }
                    Some(up) => {
                        self.mark_landed(&ticket, ""); // under way: a retry meanwhile waits (409)
                        let size = up.get("size").and_then(Value::as_f64).unwrap_or(0.0);
                        let time = crate::jamhttp::upload_time(size).as_millis() as u64 + jam::JAM_TICKET_MS;
                        let mut going = up.clone();
                        going["until"] = (now_ms() + time).into();
                        self.underway.insert(ticket.clone(), going);
                        Ok(TicketAnswer::Fresh(up, self.jam_gen))
                    }
                };
                if reply.send(r).is_err() {
                    self.forget_landed(&ticket); // the request is gone: nobody will say it failed
                }
            }
            HttpEvent::Failed { ticket } => self.forget_landed(&ticket),
            HttpEvent::Landed {
                ticket,
                up,
                blob,
                generation,
                reply,
            } => {
                self.underway.remove(&ticket);
                let r = self.landed(&up, &blob, generation);
                match &r {
                    Ok(()) => self.mark_landed(&ticket, &blob),
                    Err(_) => self.forget_landed(&ticket), // nothing landed: a retry asks a new ticket
                }
                let _ = reply.send(r);
            }
        }
    }

    fn forget_landed(&mut self, ticket: &str) {
        self.underway.remove(ticket);
        if self.landed.remove(ticket).is_some() {
            self.landed_order.retain(|t| t != ticket);
        }
    }

    /// An upload's bytes are stored: add the song's clip, or post the riff's message.
    fn landed(&mut self, up: &Value, blob: &str, generation: u64) -> Result<(), (u16, String)> {
        if generation != self.jam_gen {
            return Err((410, "The room was deleted.".into()));
        }
        let id = int_of(up.get("id")).and_then(|i| u32::try_from(i).ok()).unwrap_or(0);
        let me = Who {
            id,
            name: str_of(up.get("by")).to_string(),
            by_key: up.get("byKey").and_then(Value::as_str).map(str::to_string),
            ..Who::default()
        };
        let caps = JamCaps {
            riffs: self.riffs(),
            ..JamCaps::default()
        };
        let now = now_ms();
        let blob_v = Value::String(blob.to_string());
        let change = if up.get("riff").is_some_and(truthy) {
            jam::riff_add(
                &self.jams,
                up,
                &blob_v,
                &me,
                &self.chats(str_of(up.get("channel"))),
                now,
                &caps,
            )
        } else {
            jam::jam_add(&self.jams, up, &blob_v, &me, now, &caps)
        };
        if let Some(e) = change.get("error").and_then(Value::as_str) {
            return Err((409, e.to_string()));
        }
        if let Some(entry) = change.get("entry").and_then(Value::as_object) {
            self.post(entry.clone(), None, None, &[]); // a riff: its chat message
        } else if let Some(songs) = change.get("songs").and_then(Value::as_array) {
            // an uploaded dry take lands on every song that names it
            for song in songs {
                self.jam_done(&json!({ "song": song }), id, &me.name, false);
            }
        } else {
            self.jam_done(&change, id, &me.name, false);
        }
        self.dirty = true;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::room::Config;

    #[test]
    fn an_upload_that_vanished_gives_its_place_back() {
        let cfg = Config {
            password: "pw".into(),
            data_file: std::env::temp_dir().join("pf-vanished-unused").join("chat.json"),
        };
        let mut r = Room::new(&cfg, None);
        let (tx, mut rx) = crate::room::line();
        r.open_conn(1, "127.0.0.1".into(), "h:1".into(), tx);
        r.frame(1, r#"{"t":"join","name":"ann","password":"pw"}"#);
        let id = *r.members.keys().next().unwrap();
        for (n, until) in [now_ms() + 60_000, now_ms() + 60_000, now_ms() + 60_000, now_ms() - 1]
            .iter()
            .enumerate()
        {
            r.mark_landed(&format!("t{n}"), "");
            r.underway
                .insert(format!("t{n}"), json!({"id": id, "size": 1, "until": until}));
        }
        while rx.try_recv().is_some() {}
        r.frame(
            1,
            r#"{"t":"jam","do":"riff","req":1,"channel":"general","size":2000,"length":2.5,"peaks":[0.5]}"#,
        );
        assert_eq!(
            (r.underway.len(), r.tickets.len(), r.landed.len()),
            (3, 1, 3),
            "three going, one new"
        );
    }

    #[test]
    fn used_tickets_are_capped_oldest_first_and_forgotten_cleanly() {
        let mut r = Room::new(
            &Config {
                password: "pw".into(),
                data_file: std::env::temp_dir().join("pf-landed-unused").join("chat.json"),
            },
            None,
        );
        for i in 0..=LANDED_MAX {
            r.mark_landed(&format!("t{i}"), "b");
        }
        assert_eq!((r.landed.len(), r.landed_order.len()), (LANDED_MAX, LANDED_MAX));
        assert!(!r.landed.contains_key("t0"), "the oldest went");
        r.mark_landed("t5", "again"); // marking twice keeps one entry
        r.forget_landed("t5");
        r.forget_landed("t5");
        assert_eq!((r.landed.len(), r.landed_order.len()), (LANDED_MAX - 1, LANDED_MAX - 1));
    }
}
