//! What a member sends that isn't chat: signals, voice, status, sounds, the board and events.

use serde_json::{Value, json};

use super::{HOSTED_ACCESS, Member, Room, loopback};
use crate::rules::{Who, chat::*, plain, str_of};

pub(super) fn out_of_voice(m: &mut Member) {
    m.voice = None;
    m.click = None;
    m.play = None;
    m.clip = false;
    m.mic = None;
}

impl Room {
    // ---------- messages from joined members
    pub(super) fn message(&mut self, id: u32, msg: &Value) {
        match str_of(msg.get("t")) {
            "time" => {
                if let Some(c) = msg.get("c").and_then(Value::as_f64)
                    && self.ration("time", &id.to_string(), LIM_TIME).is_none()
                {
                    self.send(id, &json!({"t": "time", "c": c, "s": now_ms() as f64}));
                }
            }
            "signal" => self.signal(id, msg),
            "typing" => self.typing(id, msg),
            "jamDrag" => self.jam_drag(id, msg),
            "ring" => self.ring(id, msg),
            "click" | "play" => self.together(id, msg),
            "mic" => self.mic(id, msg),
            "clip" => self.clip(id, msg),
            "status" => self.status(id, msg),
            "rename" => self.rename(id, msg),
            "sounds" => self.sounds(id, msg),
            "dm" => self.dm(id, msg),
            "sound" => self.sound(id, msg),
            "voice" => self.voice(id, msg),
            "avatar" => self.avatar(id, msg),
            "profile" => self.profile(id, msg),
            "board" => self.board_msg(id, msg),
            "emoji" => self.emoji_msg(id, msg),
            "sticker" => self.sticker_msg(id, msg),
            "event" => self.event(id, msg),
            "chat" => self.chat(id, msg),
            "forward" => self.forward(id, msg),
            "react" | "edit" | "delete" | "pin" | "vote" => self.change(id, msg),
            "pins" => self.pins(id, msg),
            "search" => self.search(id, msg),
            "read" => self.read(id, msg),
            "songNews" => self.song_news(id, msg),
            "admin" => self.admin(id, msg),
            "jam" => self.jam(id, msg),
            "grant" => self.notice(id, HOSTED_ACCESS, None),
            "gifs" => {
                let mut v = json!({"t": "gifs", "q": str_of(msg.get("q")), "error": "GIF search works in rooms on the room server. Pasted GIF links still show."});
                if msg.get("stickers") == Some(&Value::Bool(true)) {
                    v["stickers"] = true.into();
                    v["error"] = "Searching for more stickers works in rooms on the room server.".into();
                }
                self.send(id, &v);
            }
            "preview" => {
                let url: String = str_of(msg.get("url")).chars().take(500).collect();
                self.send(
                    id,
                    &json!({"t": "preview", "url": url, "error": "Link previews work in rooms on the room server."}),
                );
            }
            _ => {}
        }
    }

    pub(super) fn me(&self, id: u32) -> Option<&Member> {
        self.members.get(&id)
    }
    pub(super) fn who_of(&self, id: u32) -> Option<Who> {
        self.me(id).map(Member::who)
    }

    pub(super) fn signal(&mut self, id: u32, msg: &Value) {
        if self.limit("signal", id, LIM_SIGNAL, Some(&id.to_string())).is_some() {
            return;
        }
        // relayed to any member, as host.ts does (the receiving app only takes a call from a member of its voice channel)
        let Some(to) = int_of(msg.get("to")).and_then(|t| u32::try_from(t).ok()) else {
            return;
        };
        if self.me(id).is_none() || self.me(to).is_none() {
            return;
        }
        let Some(data) = msg.get("data") else { return };
        // opaque: the relay never reads `data`, so a signal from a newer app still gets through (not the proto's Signal)
        let relay = json!({"t": "signal", "from": id, "data": data});
        if let Some(m) = self.me(to) {
            m.text(serde_json::to_string(&relay).ok());
        }
    }

    pub(super) fn typing(&mut self, id: u32, msg: &Value) {
        let c = str_of(msg.get("channel"));
        if !self.chats(c).iter().any(|x| x == c) || self.ration("typing", &id.to_string(), LIM_TYPING).is_some() {
            return;
        }
        for m in self.members.keys().filter(|m| **m != id) {
            self.send(*m, &json!({"t": "typing", "id": id, "channel": c}));
        }
    }

    /// rules.ts `dragOf`: relayed within a song both have open, never stored.
    fn jam_drag(&mut self, id: u32, msg: &Value) {
        let Some((song, at)) = drag_of(msg) else { return };
        let has = |m: &Member| m.song.as_deref() == Some(song);
        if !self.me(id).is_some_and(has) || self.ration("jamDrag", &id.to_string(), LIM_DRAG).is_some() {
            return;
        }
        for (m, _) in self.members.iter().filter(|(m, them)| **m != id && has(them)) {
            self.send(*m, &json!({"t": "jamDrag", "id": id, "song": song, "at": at}));
        }
    }

    fn ring(&mut self, id: u32, msg: &Value) {
        let Some(me) = self.me(id) else { return };
        let to = int_of(msg.get("to"))
            .and_then(|t| u32::try_from(t).ok())
            .and_then(|t| self.me(t))
            .map(|m| (m.id, m.voice.clone()));
        let my_voice = me.voice.clone();
        match ring_of(
            msg,
            id,
            my_voice.as_deref(),
            to.as_ref().map(|(i, v)| (*i, v.as_deref())),
        ) {
            Ring::Ignore => {}
            Ring::Error(e) => self.notice(id, e, None),
            Ring::Send { channel } => {
                let Some((to, _)) = to else { return };
                let ip = self.me(id).map(|m| m.ip.clone()).unwrap_or_default();
                if let Some(e) = self
                    .ration("rings", &ip, LIM_RINGS)
                    .or_else(|| self.ration("ring", &format!("{ip}>{to}"), LIM_RING))
                {
                    return self.notice(id, e, None);
                }
                self.send(to, &json!({"t": "ring", "from": id, "channel": channel}));
            }
        }
    }

    fn together(&mut self, id: u32, msg: &Value) {
        let Some(me) = self.me(id) else { return };
        let Some(voice) = me.voice.clone() else { return };
        let ip = me.ip.clone();
        let Some(mut out) = together_of(msg, now_ms()) else {
            return;
        };
        if let Some(e) = self.ration("together", &ip, LIM_TOGETHER) {
            return self.notice(id, e, None);
        }
        let t = str_of(out.get("t")).to_string();
        if let Some(song) = out.get("song").and_then(Value::as_str)
            && is_jam_voice(&voice)
            && song != &voice[4..]
        {
            return; // a jam voice plays only its own song
        }
        out.insert("id".into(), id.into());
        let relay = Value::Object(out.clone());
        let keep = if t == "click" {
            Some("click")
        } else if is_jam_voice(&voice) {
            Some("play")
        } else {
            None
        };
        let has_state = out.get("bpm").is_some() || out.get("song").is_some();
        let ids: Vec<u32> = self
            .members
            .values()
            .filter(|m| m.voice.as_deref() == Some(&voice))
            .map(|m| m.id)
            .collect();
        for m in ids {
            if let (Some(k), Some(mm)) = (keep, self.members.get_mut(&m)) {
                let v = has_state.then(|| relay.clone());
                if k == "click" { mm.click = v } else { mm.play = v }
            }
            self.send(m, &relay);
        }
    }

    pub(super) fn mic(&mut self, id: u32, msg: &Value) {
        let Some(mic) = mic_of(msg) else { return };
        let Some(me) = self.me(id) else { return };
        let same = me.mic.unwrap_or((false, false)) == mic;
        if me.voice.is_none() || same {
            return;
        }
        if let Some(e) = self.limit("state", id, LIM_STATE, None) {
            return self.notice(id, e, None);
        }
        if let Some(m) = self.members.get_mut(&id) {
            m.mic = Some(mic);
        }
        self.push_roster(None);
    }

    pub(super) fn clip(&mut self, id: u32, msg: &Value) {
        let Some(on) = msg.get("on").and_then(Value::as_bool) else {
            return;
        };
        let Some(me) = self.me(id) else { return };
        let Some(voice) = me.voice.clone() else { return };
        if me.clip == on {
            return;
        }
        let name = me.name.clone();
        if let Some(e) = self.limit("state", id, LIM_STATE, None) {
            return self.notice(id, e, None);
        }
        if let Some(m) = self.members.get_mut(&id) {
            m.clip = on;
        }
        self.push_roster(None);
        if on {
            for m in self
                .members
                .values()
                .filter(|m| m.id != id && m.voice.as_deref() == Some(&voice))
            {
                self.notice(m.id, &clip_notice(&name), None);
            }
        }
    }

    fn status(&mut self, id: u32, msg: &Value) {
        let st = status_of(msg);
        let Some(me) = self.me(id) else { return };
        if st == me.st {
            return;
        }
        if let Some(e) = self.limit("state", id, LIM_STATE, None) {
            return self.notice(id, e, None);
        }
        if let Some(m) = self.members.get_mut(&id) {
            m.st = st;
        }
        self.push_roster(None);
    }

    fn rename(&mut self, id: u32, msg: &Value) {
        let name = name_from(msg.get("name"));
        let Some(me) = self.who_of(id) else { return };
        let named: Vec<Named> = self
            .members
            .values()
            .map(|m| Named {
                id: m.id,
                name: m.name.clone(),
            })
            .collect();
        let ip = self.me(id).map(|m| m.ip.clone()).unwrap_or_default();
        let error =
            rename_error(&me, &name, &named).or_else(|| self.ration("rename", &ip, LIM_RENAME).map(str::to_string));
        if let Some(e) = error {
            return self.notice(id, &e, None);
        }
        let old = me.name;
        if let Some(m) = self.members.get_mut(&id) {
            m.name.clone_from(&name);
        }
        self.push_roster(None);
        let ids: Vec<u32> = self.members.keys().copied().collect();
        for m in ids {
            self.notice(m, &format!("{old} is now {name}."), None);
        }
    }

    /// MyInstants search is the one thing that waits on the network: the host answers it from `sounds_answer`.
    fn sounds(&mut self, id: u32, msg: &Value) {
        let q = plain(msg.get("q"), 50).to_lowercase();
        let ip = self.me(id).map(|m| m.ip.clone()).unwrap_or_default();
        let exempt = self.me(id).is_some_and(|m| m.admin && loopback(&m.ip));
        let error = if exempt {
            None
        } else {
            self.ration("search:sounds", &ip, LIM_SOUNDS)
                .or_else(|| self.ration("roomSearch", "sounds", LIM_ROOM_SEARCH))
        };
        match error {
            Some(e) => self.send(id, &json!({"t": "sounds", "q": q, "error": e})),
            None => self.pending_sounds.push((id, q)),
        }
    }

    /// Searches `sounds` queued for the server to run (it fetches, then calls `sounds_answer`).
    pub fn take_sounds(&mut self) -> Vec<(u32, String)> {
        std::mem::take(&mut self.pending_sounds)
    }

    pub fn sounds_answer(&mut self, id: u32, q: &str, found: Result<Vec<Value>, String>) {
        let v = match found {
            Ok(results) => json!({"t": "sounds", "q": q, "results": results}),
            Err(error) => json!({"t": "sounds", "q": q, "error": error}),
        };
        self.send(id, &v);
    }

    fn dm(&mut self, id: u32, msg: &Value) {
        let Some(me) = self.who_of(id) else { return };
        let to_id = int_of(msg.get("to"))
            .and_then(|t| u32::try_from(t).ok())
            .filter(|t| self.members.contains_key(t));
        let nonce = nonce_of(msg);
        let n = nonce.as_deref();
        let Some(to) = to_id else {
            return self.notice(id, "They aren't in the room anymore.", n);
        };
        let ip = self.me(id).map(|m| m.ip.clone()).unwrap_or_default();
        let entry = if let Some(src) = msg.get("src").filter(|s| truthy(s)) {
            if let Some(e) = self.ration("dm", &ip, LIM_MESSAGE) {
                return self.notice(id, e, n);
            }
            match forward_entry(self.source(src).as_ref(), &me, To::Member(to)) {
                Ok(e) => Some(e),
                Err(e) => return self.notice(id, &e, n),
            }
        } else {
            let e = dm_entry(msg, &me, to);
            if e.is_some()
                && let Some(err) = self.ration("dm", &ip, LIM_MESSAGE)
            {
                return self.notice(id, err, n);
            }
            e
        };
        let Some(entry) = entry else { return };
        for m in [to, id] {
            let mut v = json!({"t": "dm", "msg": entry});
            if m == id
                && let Some(n) = n
            {
                v["nonce"] = n.into();
            }
            self.send(m, &v);
        }
    }

    /// The stored message a forward copies: only from a channel that exists.
    pub(super) fn source(&self, src: &Value) -> Option<Value> {
        let c = src.get("channel")?.as_str()?;
        if !self.chats(c).iter().any(|x| x == c) {
            return None;
        }
        let id = int_of(src.get("id"))?;
        self.hist(c).iter().find(|m| int_of(m.get("id")) == Some(id)).cloned()
    }

    fn sound(&mut self, id: u32, msg: &Value) {
        let Some(me) = self.me(id) else { return };
        let Some(voice) = me.voice.clone() else { return };
        let Some(sound) = self
            .board
            .iter()
            .find(|s| s.get("url") == msg.get("url") && msg.get("url").is_some())
            .cloned()
        else {
            return;
        };
        let ip = me.ip.clone();
        if let Some(e) = self.ration("sound", &ip, LIM_SOUND) {
            return self.notice(id, e, None);
        }
        let ids: Vec<u32> = self
            .members
            .values()
            .filter(|m| m.voice.as_deref() == Some(&voice))
            .map(|m| m.id)
            .collect();
        for m in ids {
            self.send(
                m,
                &json!({"t": "sound", "from": id, "name": sound.get("name"), "url": sound.get("url")}),
            );
        }
    }

    pub(super) fn voice(&mut self, id: u32, msg: &Value) {
        let c = str_of(msg.get("channel"));
        let song: Vec<String> = if is_jam_voice(c) && self.chats(c).iter().any(|x| x == c) {
            vec![c[4..].to_string()]
        } else {
            vec![]
        };
        let Some(voice) = voice_of(msg, &self.voice_channels, &song) else {
            return;
        };
        if let Some(e) = self.limit("state", id, LIM_STATE, None) {
            return self.notice(id, e, None);
        }
        let Some(me) = self.me(id) else { return };
        let was = me.voice.clone();
        let there: Vec<&Member> = voice.as_ref().map_or(vec![], |v| {
            self.members
                .values()
                .filter(|m| m.id != id && m.voice.as_ref() == Some(v))
                .collect()
        });
        let click = there.iter().find_map(|m| m.click.clone()).or_else(|| {
            if voice.is_some() && there.is_empty() {
                click_back(msg.get("click"), now_ms(), id).map(Value::Object)
            } else {
                None
            }
        });
        let play = if voice.as_deref().is_some_and(is_jam_voice) {
            there
                .iter()
                .find_map(|m| m.play.clone())
                .or_else(|| if was == voice { me.play.clone() } else { None })
        } else {
            None
        };
        if let Some(m) = self.members.get_mut(&id) {
            m.voice.clone_from(&voice);
            m.click.clone_from(&click);
            m.play.clone_from(&play);
            if voice.is_none() {
                m.clip = false;
                m.mic = None;
            }
        }
        self.send(id, &click.unwrap_or_else(|| json!({"t": "click"})));
        if let Some(p) = play {
            self.send(id, &p);
        }
        let moved = voice
            .as_ref()
            .and(self.me(id))
            .and_then(|m| m.who.clone())
            .filter(|w| w.starts_with("a:"))
            .and_then(|w| {
                self.members
                    .values()
                    .find(|m| m.id != id && m.who.as_deref() == Some(&w) && m.voice.is_some())
                    .map(|m| m.id)
            });
        if let Some(o) = moved {
            if let Some(m) = self.members.get_mut(&o) {
                m.voice = None;
                m.click = None;
                m.play = None;
                m.clip = false;
                m.mic = None;
            }
            self.send(o, &json!({"t": "moved"}));
        }
        self.push_roster(if voice.is_some() { moved } else { Some(id) });
        if let Some(song) = voice
            .as_deref()
            .filter(|v| is_jam_voice(v) && was.as_deref() != Some(*v))
            .and_then(|v| v.strip_prefix("jam:"))
        {
            self.jam_voiced(id, song);
        }
    }

    pub(super) fn avatar(&mut self, id: u32, msg: &Value) {
        let Some(pic) = avatar_of(msg.get("pic")) else { return };
        if self.limit("avatar", id, LIM_AVATAR, None).is_some() {
            return;
        }
        if let Some(m) = self.members.get_mut(&id) {
            m.pic.clone_from(&pic);
        }
        self.all(&json!({"t": "avatar", "id": id, "pic": pic}));
    }

    pub(super) fn profile(&mut self, id: u32, msg: &Value) {
        let Some(profile) = profile_of(msg.get("profile")) else {
            return;
        };
        let profiled = self.me(id).is_some_and(|m| m.profiled);
        if self.limit("profile", id, LIM_PROFILE, None).is_some() && profiled {
            return;
        }
        if let Some(m) = self.members.get_mut(&id) {
            m.profiled = true;
            m.profile = Some(profile.clone());
        }
        self.all(&json!({"t": "profile", "id": id, "profile": profile}));
    }

    fn board_msg(&mut self, id: u32, msg: &Value) {
        let change = match self.limit("board", id, LIM_BOARD, None) {
            Some(e) => Err(e.to_string()),
            None => board_change(&self.board, msg),
        };
        match change {
            Err(e) => self.notice(id, &e, None),
            Ok(b) => {
                self.board = b;
                self.all(&json!({"t": "board", "sounds": self.board}));
            }
        }
    }

    fn emoji_msg(&mut self, id: u32, msg: &Value) {
        let admin = self.me(id).is_some_and(|m| m.admin);
        let change = match self.limit("emoji", id, LIM_EMOJI, None) {
            Some(e) => Err(e.to_string()),
            None => emoji_change(&self.emoji, msg, admin),
        };
        match change {
            Err(e) => self.notice(id, &e, None),
            Ok(l) => {
                self.emoji = l;
                self.all(&json!({"t": "emoji", "emoji": self.emoji}));
            }
        }
    }

    pub(super) fn event(&mut self, id: u32, msg: &Value) {
        let Some(me) = self.who_of(id) else { return };
        let change = match self.limit("event", id, LIM_EVENT, None) {
            Some(e) => Err(e.to_string()),
            None => event_change(
                Some(&Value::Array(self.events.clone())),
                msg,
                &me,
                &EventOpts {
                    admin: me.admin,
                    voices: &self.voice_channels,
                },
                now_ms(),
            ),
        };
        match change {
            Err(e) => self.notice(id, &e, None),
            Ok(l) => {
                self.events = l;
                self.send_events_all();
            }
        }
    }

    /// Everyone's scheduled jams, each their own mine.
    pub(super) fn send_events_all(&self) {
        let ev = Value::Array(self.events.clone());
        let ids: Vec<u32> = self.members.keys().copied().collect();
        for m in ids {
            if let Some(who) = self.who_of(m) {
                let (events, mine) = events_for(Some(&ev), &who);
                self.send(m, &json!({"t": "events", "events": events, "mine": mine}));
            }
        }
    }
}

/// The song and the outlines of a `jamDrag`, checked and stripped; None: the whole message is dropped.
fn drag_of(msg: &Value) -> Option<(&str, Vec<Value>)> {
    // an hour at 48 kHz: the timeline's end
    const HOUR: i64 = 48_000 * 3600;
    let song = msg.get("song")?.as_str().filter(|s| s.encode_utf16().count() <= 40)?;
    let at = match msg.get("at") {
        None | Some(Value::Null) => &[][..],
        Some(at) => at.as_array().filter(|a| a.len() <= 16)?,
    };
    let at = at.iter().map(|r| {
        let n = |k: &str, lo: i64, hi: i64| int_of(r.get(k)).filter(|n| (lo..=hi).contains(n));
        Some(json!({"track": n("track", 1, 1 << 31)?, "start": n("start", 0, HOUR)?, "length": n("length", 1, HOUR)?}))
    });
    Some((song, at.collect::<Option<_>>()?))
}
