//! Chat: posting, changing, pins, search and read marks.

use std::collections::HashMap;

use serde_json::{Value, json};

use super::{Room, loopback};
use crate::rules::{
    chat::{self, *},
    str_of, text,
};

pub(super) fn history_obj(h: Vec<(String, Vec<Value>)>) -> Value {
    Value::Object(h.into_iter().map(|(c, m)| (c, Value::Array(m))).collect())
}

impl Room {
    // ---------- chat
    pub(super) fn save_chat(&mut self, mut entry: chat::Obj) -> Value {
        entry.insert("id".into(), self.next_msg.into());
        self.next_msg += 1;
        self.dirty = true;
        let channel = str_of(entry.get("channel")).to_string();
        let entry = Value::Object(entry);
        let h = self.hist_mut(&channel);
        h.push(entry.clone());
        let n = h.len();
        let mut kept = Vec::with_capacity(n.min(KEEP + 1));
        let mut trimmed = vec![];
        for (i, m) in std::mem::take(h).into_iter().enumerate() {
            if i + KEEP >= n || m.get("pinned").is_some_and(truthy) {
                kept.push(m);
            } else {
                trimmed.push(m);
            }
        }
        // the newest PIC_KEEP pictures' previews kept
        let mut pics = 0;
        for m in kept.iter_mut().rev() {
            if m.get("image").is_some_and(truthy) {
                pics += 1;
                if pics > PIC_KEEP
                    && let Some(o) = m.as_object_mut()
                {
                    o.remove("image");
                    o.remove("w");
                    o.remove("h");
                }
            }
        }
        *self.hist_mut(&channel) = kept;
        self.free_riffs(&trimmed);
        entry
    }

    /// A new chat message, stored then sent to everyone; the sender alone gets its nonce.
    pub(crate) fn post(&mut self, entry: chat::Obj, from: Option<u32>, nonce: Option<&str>, fx: &[Value]) {
        let e = self.save_chat(entry);
        let mut out = json!({"t": "chat", "msg": shown(&e)});
        if !fx.is_empty() {
            out["fx"] = fx.to_vec().into();
        }
        let mut mine = out.clone();
        if let Some(n) = nonce {
            mine["nonce"] = n.into();
        }
        let ids: Vec<u32> = self.members.keys().copied().collect();
        for m in ids {
            self.send(m, if Some(m) == from { &mine } else { &out });
        }
    }

    pub(super) fn chat(&mut self, id: u32, msg: &Value) {
        let Some(me) = self.who_of(id) else { return };
        if !is_chat(msg, &self.chats_of(msg)) {
            return;
        }
        let nonce = nonce_of(msg);
        if let Some(e) = self.limit("chat", id, LIM_MESSAGE, None) {
            return self.notice(id, e, nonce.as_deref());
        }
        let baby = self.baby();
        let entry = chat_entry(msg, &me, baby.as_ref());
        let fx = text::magic_fx(msg.get("text"), &self.magic);
        self.post(entry, Some(id), nonce.as_deref(), &fx);
    }

    pub(super) fn forward(&mut self, id: u32, msg: &Value) {
        let Some(me) = self.who_of(id) else { return };
        let c = str_of(msg.get("channel")).to_string();
        if !self.chats(&c).contains(&c) {
            return self.notice(id, "That channel is gone.", None);
        }
        if let Some(e) = self.limit("chat", id, LIM_MESSAGE, None) {
            return self.notice(id, e, None);
        }
        let src = msg.get("src").and_then(|s| self.source(s));
        match forward_entry(src.as_ref(), &me, To::Channel(&c)) {
            Ok(e) => self.post(e, None, None, &[]),
            Err(e) => self.notice(id, &e, None),
        }
    }

    pub(super) fn change(&mut self, id: u32, msg: &Value) {
        let Some(me) = self.who_of(id) else { return };
        if !is_message_change(msg, &self.chats_of(msg)) {
            return;
        }
        if let Some(e) = self.limit("change", id, LIM_CHANGE, None) {
            return self.notice(id, e, None);
        }
        let custom: Vec<String> = if str_of(msg.get("emoji")).starts_with(':') {
            self.emoji
                .iter()
                .filter_map(|e| e.get("name").and_then(Value::as_str).map(str::to_string))
                .collect()
        } else {
            vec![]
        };
        let channel = str_of(msg.get("channel")).to_string();
        let mid = int_of(msg.get("id"));
        let stored = self.hist(&channel).iter().find(|m| int_of(m.get("id")) == mid).cloned();
        let pins = self
            .hist(&channel)
            .iter()
            .filter(|m| m.get("pinned").is_some_and(truthy))
            .count();
        let baby = if str_of(msg.get("t")) == "edit" {
            self.baby()
        } else {
            None
        };
        match message_change(stored.as_ref(), msg, &me, &|| pins, &custom, baby.as_ref()) {
            Changed::Error(e) => self.notice(id, &e, None),
            Changed::Entry { entry, freed, .. } => {
                if let Some(i) = self.hist(&channel).iter().position(|m| int_of(m.get("id")) == mid) {
                    self.hist_mut(&channel)[i] = entry.clone();
                }
                self.all(&json!({"t": "update", "msg": shown(&entry)}));
                self.free_blobs(&freed);
            }
        }
    }

    pub(super) fn pins(&mut self, id: u32, msg: &Value) {
        let c = str_of(msg.get("channel"));
        if !self.chats(c).iter().any(|x| x == c) {
            return;
        }
        if let Some(e) = self.limit("change", id, LIM_CHANGE, None) {
            return self.notice(id, e, None);
        }
        let msgs: Vec<Value> = self
            .hist(c)
            .iter()
            .filter(|m| m.get("pinned").is_some_and(truthy))
            .map(|m| {
                let mut m = shown(m);
                if let Some(o) = m.as_object_mut() {
                    for k in ["image", "w", "h"] {
                        o.remove(k);
                    }
                }
                m
            })
            .collect();
        self.send(id, &json!({"t": "pins", "channel": c, "msgs": msgs}));
    }

    pub(super) fn search(&mut self, id: u32, msg: &Value) {
        let Some(spec) = text::search_spec(msg) else { return };
        let ip = self.me(id).map(|m| m.ip.clone()).unwrap_or_default();
        let exempt = self.me(id).is_some_and(|m| m.admin && loopback(&m.ip));
        let q = str_of(spec.get("q")).to_string();
        if !exempt && let Some(e) = self.ration("search:chat", &ip, LIM_SEARCH) {
            return self.send(id, &json!({"t": "search", "q": q, "error": e}));
        }
        let mut hits: Vec<&Value> = self
            .history
            .iter()
            .flat_map(|(_, m)| m.iter())
            .filter(|e| text::search_match(&spec, e))
            .collect();
        hits.sort_by(|a, b| {
            b.get("ts")
                .and_then(Value::as_f64)
                .partial_cmp(&a.get("ts").and_then(Value::as_f64))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let results: Vec<Value> = hits.into_iter().take(text::SEARCH_MAX).map(text::search_hit).collect();
        self.send(id, &json!({"t": "search", "q": q, "results": results}));
    }

    /// The song chats' messages since the app last read them (#631): `songNews` in `shared/room-core.ts`.
    pub(super) fn song_news(&mut self, id: u32, msg: &Value) {
        let (Some(me), Some(who)) = (self.who_of(id), self.me(id).map(|m| m.who.clone())) else {
            return;
        };
        if self.limit("news", id, LIM_OPEN, Some(&id.to_string())).is_some() {
            return;
        }
        let sent: HashMap<String, i64> = reads_of(msg.get("reads"), &|c| is_jam_voice(c), now_ms())
            .into_iter()
            .collect();
        let since = msg.get("since").and_then(Value::as_i64).filter(|t| *t > 0).unwrap_or(0);
        let stored = who.and_then(|w| self.reads.get(&w));
        let news: Vec<(String, Vec<Value>)> = (self.song_ids().iter())
            .filter_map(|song| {
                let c = format!("jam:{song}");
                let mark = sent.get(&c).copied().max(stored.and_then(|s| s.get(&c).copied()));
                let from = mark.unwrap_or(since);
                if from == 0 {
                    return None;
                }
                let mut found: Vec<Value> = (self.hist(&c).iter())
                    .filter(|m| m.get("deleted").is_none() && m.get("ts").and_then(Value::as_i64) > Some(from))
                    .cloned()
                    .collect();
                found.drain(..found.len().saturating_sub(LITE_SEND));
                (!found.is_empty()).then_some((c, found))
            })
            .collect();
        if news.is_empty() {
            return;
        }
        let (history, mine) = history_for(news, &me);
        self.send(
            id,
            &json!({"t": "songNews", "history": history_obj(history), "mine": mine}),
        );
    }

    pub(super) fn read(&mut self, id: u32, msg: &Value) {
        let Some(me) = self.me(id) else { return };
        let Some(who) = me.who.clone() else { return };
        if self.limit("change", id, LIM_CHANGE, None).is_some() {
            return;
        }
        let channels = self.texts();
        let live: Vec<String> = self.history.iter().map(|(c, _)| c.clone()).collect();
        let songs = self.song_ids();
        let ok = |c: &str| {
            channels.iter().any(|x| x == c)
                || (is_jam_voice(c) && songs.iter().any(|s| s == &c[4..]) && live.iter().any(|x| x == c))
        };
        let got = newer_reads(self.reads.get(&who), reads_of(msg.get("reads"), &ok, now_ms()));
        if got.is_empty() {
            return;
        }
        let entry = self.reads.entry(who.clone()).or_default();
        for (c, ts) in &got {
            entry.insert(c.clone(), *ts);
        }
        let got: chat::Obj = got.into_iter().map(|(c, t)| (c, t.into())).collect();
        for m in self
            .members
            .values()
            .filter(|m| m.id != id && m.who.as_deref() == Some(&who))
        {
            self.send(m.id, &json!({"t": "read", "reads": got}));
        }
    }
}
