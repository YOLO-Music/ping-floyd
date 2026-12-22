//! Joining and resuming: who gets in, their welcome and the room's look.

use std::collections::HashMap;

use serde_json::{Value, json};

use subtle::ConstantTimeEq;

use super::{Member, Room, WRONG_COST, hash, hex, history_obj, loopback, wire};
use crate::rules::{
    chat::{self, *},
    jam, str_of,
};

impl Room {
    fn close_out(&self, conn: u64, v: &Value) {
        if let Some(c) = self.conns.get(&conn) {
            if let Some(s) = wire(v) {
                c.tx.text(s);
            }
            c.tx.close();
        }
    }

    pub(super) fn join(&mut self, conn: u64, msg: &Value) {
        if str_of(msg.get("t")) != "join" {
            return;
        }
        let Some(ip) = self.conns.get(&conn).map(|c| c.ip.clone()) else {
            return;
        };
        let now = (self.clock)();
        let fail = self.fails.get(&ip).copied().unwrap_or((0, 0));
        let error = |s: &str| json!({"t": "error", "msg": s});
        let owner = jam::owner_key_of(msg.get("ownerKey"));
        let who = owner
            .as_deref()
            .map(|k| format!("g:{}", &hex(&format!("who:{}:{k}", self.host_header(conn)))[..16]));
        // a ban is of the address and the person (#495)
        // shortcut: someone with a new key, or who dials another address of this host, is a new person
        if self.bans.contains(&ip) || who.as_ref().is_some_and(|w| self.bans.contains(w)) {
            return self.close_out(conn, &error("You are banned from this room."));
        }
        if !self.open && now < fail.1 {
            return self.close_out(conn, &error("Too many wrong passwords. Wait a minute, then try again."));
        }
        let texts = self.texts();
        let lite = lite_of(msg.get("lite"), &texts);
        let asked = if lite.is_some() { None } else { msg.get("resume") };
        let again = self.resume_ok(asked);
        if !loopback(&ip)
            && again.is_none()
            && let Some(e) = self.ration("joinTimes", &ip, LIM_JOIN)
        {
            return self.close_out(conn, &error(e));
        }
        // every join writes (worker.ts: its resume row, the alarm), a resume too; loopback is exempt, as from the ration
        if !loopback(&ip)
            && let Some(e) = self.spend(&ip, 1)
        {
            return self.close_out(conn, &error(e));
        }
        let given = msg.get("password").and_then(Value::as_str).unwrap_or("");
        if !self.open && !bool::from(hash(given).ct_eq(&hash(&self.password))) {
            if !loopback(&ip) {
                let _ = self.spend(&ip, WRONG_COST - 1);
            }
            let n = fail.0 + 1;
            self.fails.insert(
                ip,
                if n >= LOCKOUT_TRIES {
                    (0, now + LOCKOUT_MS)
                } else {
                    (n, fail.1)
                },
            );
            return self.close_out(conn, &error("Wrong password"));
        }
        self.fails.remove(&ip);
        self.last_join = now;
        let by_key = owner.as_deref().map(hex);
        let by_keys: Vec<String> = jam::owner_keys_of(msg.get("ownerKeysOld"))
            .iter()
            .map(|k| hex(k))
            .collect();
        let name = {
            let n = name_from(msg.get("name"));
            if n.is_empty() { "anon".to_string() } else { n }
        };
        // back under its own id with the name it still has here: no check. Else (its entry is gone, or another name) someone
        // may have the name by now
        let kept = again
            .and_then(|id| self.members.get(&id))
            .is_some_and(|m| m.name.to_lowercase() == name.to_lowercase());
        if !kept {
            let keys: Vec<String> = by_key.iter().chain(by_keys.iter()).cloned().collect();
            let seats: Vec<Seat<'_>> = self
                .members
                .values()
                // a reconnect passes by lite ones: the same person's other computer, showing another room
                .filter(|m| (lite.is_none() || m.lite) && Some(m.id) != again && (again.is_none() || !m.lite))
                .map(|m| Seat {
                    id: m.id,
                    name: &m.name,
                    ip: &m.ip,
                    by_key: m.by_key.as_deref(),
                    by_keys: &m.by_keys,
                })
                .collect();
            match join_name(&name, &seats, &keys, &ip) {
                Some(NameClash::Error(e)) => return self.close_out(conn, &error(&e)),
                Some(NameClash::Ghost(g)) if again.is_none() => self.drop_member(g),
                _ => {}
            }
        }
        let back = again.map(|id| self.resumed(id));
        let id = back.as_ref().map_or_else(
            || {
                let i = self.next_id;
                self.next_id += 1;
                i
            },
            |b| b.0,
        );
        self.next_id = self.next_id.max(id + 1);
        let resume = lite.is_none().then(|| uuid::Uuid::new_v4().to_string());
        if let Some(r) = &resume {
            self.resumes.retain(|(i, _)| *i != id);
            self.resumes.push((id, hash(r)));
            if self.resumes.len() > RESUMES {
                self.resumes.remove(0);
            }
        }
        let jam_key = lite.is_none().then(|| uuid::Uuid::new_v4().to_string());
        let Some(c) = self.conns.get_mut(&conn) else { return };
        c.joined = true;
        c.member = Some(id);
        let tx = c.tx.clone();
        let b = back.unwrap_or((id, None, None, None, false, None, None));
        let m = Member {
            id,
            conn,
            tx,
            name,
            voice: b.1,
            click: b.2,
            play: b.3,
            clip: b.4,
            mic: b.5,
            jam_lock: b.6,
            jam_key,
            by_key,
            by_keys,
            lite: lite.is_some(),
            song: None,
            st: chat::Obj::new(),
            admin: loopback(&ip),
            who,
            profiled: false,
            ip,
            pic: None,
            profile: None,
        };
        self.members.insert(id, m);
        self.welcome(id, resume, again.is_some(), lite.as_ref());
    }

    fn host_header(&self, conn: u64) -> String {
        self.conns.get(&conn).map(|c| c.host.clone()).unwrap_or_default()
    }

    /// A seamless reconnect's member as it was; its old socket leaves quietly.
    #[allow(clippy::type_complexity)]
    pub(super) fn resumed(
        &mut self,
        id: u32,
    ) -> (
        u32,
        Option<String>,
        Option<Value>,
        Option<Value>,
        bool,
        Option<(bool, bool)>,
        Option<jam::JamLock>,
    ) {
        let old = self.members.remove(&id);
        if let Some(o) = &old {
            o.tx.close();
        }
        match old {
            Some(o) => {
                let voice = o.voice.clone();
                let clip = voice.is_some() && o.clip;
                let mic = if voice.is_some() { o.mic } else { None };
                (id, voice, o.click, o.play, clip, mic, o.jam_lock)
            }
            None => (id, None, None, None, false, None, None),
        }
    }

    /// A joiner's own older socket gives way (quietly).
    fn drop_member(&mut self, id: u32) {
        if let Some(m) = self.members.remove(&id) {
            self.forget(id);
            m.tx.close();
        }
    }

    fn welcome(&mut self, id: u32, resume: Option<String>, resumed: bool, lite: Option<&HashMap<String, f64>>) {
        let Some(me) = self.members.get(&id) else { return };
        let who = me.who();
        let channels = self.texts();
        let open = self.open.then_some(true);
        if let Some(lite) = lite {
            let after: Vec<(String, Vec<Value>)> = channels
                .iter()
                .map(|c| {
                    let since = lite.get(c).copied().unwrap_or(0.0);
                    let mut v: Vec<Value> = self
                        .hist(c)
                        .iter()
                        .filter(|m| {
                            m.get("deleted").is_none() && m.get("ts").and_then(Value::as_f64).is_some_and(|t| t > since)
                        })
                        .cloned()
                        .collect();
                    if v.len() > LITE_SEND {
                        v.drain(..v.len() - LITE_SEND);
                    }
                    (c.clone(), v)
                })
                .collect();
            let latest: chat::Obj = channels
                .iter()
                .filter_map(|c| {
                    self.hist(c)
                        .iter()
                        .rev()
                        .find(|m| m.get("deleted").is_none())
                        .and_then(|m| m.get("ts"))
                        .map(|t| (c.clone(), t.clone()))
                })
                .collect();
            let (history, mine) = history_for(after, &who);
            let mut w = json!({"t": "welcome", "v": 2, "id": id, "lite": true, "channels": channels, "voiceChannels": self.voice_channels,
                "history": history_obj(history), "mine": mine, "latest": latest});
            self.add_look(&mut w);
            if let Some(o) = open {
                w["open"] = o.into();
            }
            self.send(id, &w);
            self.send_reads(id);
            self.push_roster(None);
            return;
        }
        let last: Vec<(String, Vec<Value>)> = channels
            .iter()
            .map(|c| {
                let h: Vec<Value> = self
                    .hist(c)
                    .iter()
                    .filter(|m| m.get("deleted").is_none())
                    .cloned()
                    .collect();
                (c.clone(), h[h.len().saturating_sub(SEND)..].to_vec())
            })
            .collect();
        let (history, mine) = history_for(last, &who);
        let pics: chat::Obj = self
            .members
            .values()
            .filter_map(|m| m.pic.as_ref().map(|p| (m.id.to_string(), p.clone().into())))
            .collect();
        let profiles: chat::Obj = self
            .members
            .values()
            .filter_map(|m| m.profile.as_ref().map(|p| (m.id.to_string(), p.clone())))
            .collect();
        let mut w = json!({"t": "welcome", "v": 2, "id": id, "channels": channels, "topics": topics_of(&channels, Some(&Value::Object(self.topics.clone()))),
            "voiceChannels": self.voice_channels, "history": history_obj(history), "mine": mine, "pics": pics, "profiles": profiles,
            "board": self.board, "emoji": self.emoji, "stickers": self.sticker_names(), "jams": jam::jam_list(&self.jams)});
        if let Some(r) = resume {
            w["resume"] = r.into();
        }
        if resumed {
            w["resumed"] = true.into();
        }
        if let Some(k) = &self.members.get(&id).and_then(|m| m.jam_key.clone()) {
            w["jamKey"] = k.clone().into();
        }
        self.add_look(&mut w);
        if !self.ee.is_empty() {
            w["ee"] = json!(self.ee);
        }
        if let Some(o) = open {
            w["open"] = o.into();
        }
        if self.babytalk != 0 {
            w["babytalk"] = true.into();
            w["babySeed"] = self.babytalk.into();
        }
        self.send(id, &w);
        self.push_roster(None);
        self.send_reads(id);
        let (events, mine) = events_for(Some(&Value::Array(self.events.clone())), &who);
        self.send(id, &json!({"t": "events", "events": events, "mine": mine}));
    }

    /// The display name and picture, each left out while unset (an app from before them sees no change).
    fn add_look(&self, w: &mut Value) {
        for (k, v) in [("roomName", &self.title), ("roomPic", &self.icon)] {
            if !v.is_empty() {
                w[k] = v.as_str().into();
            }
        }
    }

    /// {t:'admin', do:'roomname'|'roompic'}: validated, stored, everyone told both.
    pub(super) fn set_look(&mut self, id: u32, me: &str, msg: &Value) {
        let renaming = str_of(msg.get("do")) == "roomname";
        let change = if renaming {
            room_name_change(msg)
        } else {
            room_pic_change(msg)
        };
        let value = match change {
            Ok(v) => v,
            Err(e) => return self.notice(id, &e, None),
        };
        if let Some(e) = self.limit("roomLook", id, LIM_LOOK, None) {
            return self.notice(id, e, None);
        }
        let slot = if renaming { &mut self.title } else { &mut self.icon };
        if *slot == value {
            return;
        }
        slot.clone_from(&value);
        let mut w = json!({"t": "roomLook"});
        for (k, v) in [("name", &self.title), ("pic", &self.icon)] {
            if !v.is_empty() {
                w[k] = v.as_str().into();
            }
        }
        self.all(&w);
        if renaming {
            let text = if value.is_empty() {
                format!("{me} removed the room's name.")
            } else {
                format!("{me} renamed the room to {value}.")
            };
            self.all(&json!({"t": "notice", "text": text}));
        }
    }

    fn send_reads(&self, id: u32) {
        let Some(who) = self.members.get(&id).and_then(|m| m.who.clone()) else {
            return;
        };
        if let Some(r) = self.reads.get(&who).filter(|r| !r.is_empty()) {
            self.send(id, &json!({"t": "read", "reads": r}));
        }
    }
}
