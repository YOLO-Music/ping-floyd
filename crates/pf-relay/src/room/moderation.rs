//! An admin's requests: removing people, channels and the room itself.

use serde_json::{Value, json};

use super::{HOSTED_ACCESS, Out, Room, loopback, out_of_voice, wire};
use crate::rules::{Who, chat::*, str_of, text};

impl Room {
    // ---------- admin
    pub(super) fn admin(&mut self, id: u32, msg: &Value) {
        let Some(me) = self.who_of(id) else { return };
        let d = str_of(msg.get("do")).to_string();
        let known = [
            "kick",
            "ban",
            "unban",
            "admin",
            "unadmin",
            "newchannel",
            "deletechannel",
            "deleteroom",
            "topic",
            "newvoice",
            "deletevoice",
            "renamechannel",
            "renamevoice",
            "disconnect",
            "open",
            "ee",
            "magic",
            "babytalk",
            "roomname",
            "roompic",
        ];
        if !known.contains(&d.as_str()) {
            // the server's own: access, invites, revoke, revokeall, password, claim
            if !me.admin {
                return self.notice(id, "Only room admins can do that.", None);
            }
            let text = match d.as_str() {
                "access" | "invites" | "revoke" | "revokeall" => HOSTED_ACCESS,
                "password" => "Change a hosted room's password in the host's app.",
                "claim" => "The host is the admin here.",
                _ => "Unknown command.",
            };
            return self.notice(id, text, None);
        }
        let them = int_of(msg.get("id"))
            .and_then(|t| u32::try_from(t).ok())
            .and_then(|t| self.me(t))
            .map(|m| Target {
                id: m.id,
                admin: m.admin,
            });
        let same_ip = || {
            let t = them.as_ref().and_then(|t| self.me(t.id));
            t.zip(self.me(id)).is_some_and(|(t, m)| t.ip == m.ip)
        };
        let error = admin_error(&me, msg, them.as_ref()).or_else(|| {
            (d == "ban" && same_ip()).then(|| "They share your internet connection: kick them instead.".to_string())
        });
        if let Some(e) = error {
            return self.notice(id, &e, None);
        }
        let all_notice = |s: &Self, t: String| s.all(&json!({"t": "notice", "text": t}));
        match d.as_str() {
            "kick" | "ban" => {
                let Some(t) = them.map(|t| t.id) else { return };
                if d == "ban"
                    && let Some((ip, who)) = self.me(t).map(|m| (m.ip.clone(), m.who.clone()))
                {
                    self.bans.insert(ip);
                    self.bans.extend(who);
                }
                let name = self.me(t).map(|m| m.name.clone()).unwrap_or_default();
                self.remove(t, &format!("{} removed you from the room.", me.name));
                self.push_roster(Some(t));
                all_notice(
                    self,
                    format!("{} {} {name}.", me.name, if d == "ban" { "banned" } else { "removed" }),
                );
            }
            "renamechannel" | "renamevoice" => self.rename_channel(id, &me, msg),
            "disconnect" => {
                let Some(t) = them.map(|t| t.id) else { return };
                self.disconnect(id, &me, t);
            }
            "unban" => {
                self.bans.clear();
                self.notice(id, "Everyone banned can join again.", None);
            }
            "admin" | "unadmin" => {
                let Some(t) = them.map(|t| t.id) else { return };
                let on = d == "admin";
                if let Some(m) = self.members.get_mut(&t) {
                    m.admin = on;
                }
                self.push_roster(None);
                let name = self.me(t).map(|m| m.name.clone()).unwrap_or_default();
                all_notice(
                    self,
                    format!(
                        "{name} {}.",
                        if on { "is now an admin" } else { "is no longer an admin" }
                    ),
                );
            }
            "newchannel" | "deletechannel" => self.text_channel(id, &me, msg),
            "newvoice" | "deletevoice" => self.voice_channel(id, &me, msg),
            "roomname" | "roompic" => self.set_look(id, &me.name, msg),
            "deleteroom" => {
                if let Some(why) = self.destroy(id, &format!("{} deleted the room.", me.name)) {
                    self.notice(id, &why, None);
                }
            }
            "topic" => {
                let channels = self.texts();
                match topic_change(&channels, &self.topics, msg) {
                    Err(e) => self.notice(id, &e, None),
                    Ok(c) => {
                        self.topics = c.topics;
                        self.all(&json!({"t": "channels", "channels": channels, "topics": self.topics}));
                        all_notice(
                            self,
                            format!(
                                "{} {} the topic of #{}.",
                                me.name,
                                if c.text.is_empty() { "cleared" } else { "set" },
                                c.name
                            ),
                        );
                    }
                }
            }
            "open" => {
                let open = msg.get("open").and_then(Value::as_bool) == Some(true);
                self.open = open;
                self.all(&json!({"t": "open", "open": open}));
                all_notice(self, open_notice(&me.name, open));
            }
            "ee" => {
                let r = match self.limit("ee", id, LIM_EE, None) {
                    Some(e) => Err(e.to_string()),
                    None => text::ee_change(&self.ee, msg),
                };
                match r {
                    Err(e) => self.notice(id, &e, None),
                    Ok((list, t)) => {
                        self.ee = list;
                        self.all(&json!({"t": "ee", "ee": self.ee}));
                        self.notice(id, &t, None);
                    }
                }
            }
            "magic" => {
                if str_of(msg.get("op")) == "get" {
                    return self.send(id, &json!({"t": "magic", "magic": text::magic_of(Some(&self.magic))}));
                }
                let r = match self.limit("magic", id, LIM_MAGIC, None) {
                    Some(e) => Err(e.to_string()),
                    None => text::magic_change(&text::magic_of(Some(&self.magic)), msg),
                };
                match r {
                    Err(e) => self.notice(id, &e, None),
                    Ok(m) => {
                        self.magic = m.clone();
                        for a in self.members.values().filter(|m| m.admin) {
                            self.send(a.id, &json!({"t": "magic", "magic": m}));
                        }
                    }
                }
            }
            "babytalk" => {
                if let Some(e) = self.limit("babytalk", id, LIM_BABYTALK, None) {
                    return self.notice(id, e, None);
                }
                let seed = if msg.get("on").and_then(Value::as_bool) == Some(true) {
                    text::baby_seed()
                } else {
                    0
                };
                self.babytalk = seed;
                let mut v = json!({"t": "babytalk", "on": seed != 0});
                if seed != 0 {
                    v["seed"] = seed.into();
                }
                self.all(&v);
                all_notice(self, text::baby_notice(&me.name, seed != 0));
            }
            _ => {}
        }
    }

    /// Out now: told why, its socket closed, its resume forgotten.
    pub(super) fn remove(&mut self, id: u32, why: &str) {
        if let Some(m) = self.members.remove(&id) {
            m.text(wire(&json!({"t": "error", "msg": why})));
            let _ = m.tx.send(Out::Close);
            self.resumes.retain(|(i, _)| *i != id);
            self.forget(id);
        }
    }

    fn text_channel(&mut self, id: u32, me: &Who, msg: &Value) {
        let channels = self.texts();
        let c = match channel_change(&channels, msg) {
            Err(e) => return self.notice(id, &e, None),
            Ok(c) => c,
        };
        let gone = (str_of(msg.get("do")) == "deletechannel").then(|| c.name.clone());
        if let Some(g) = &gone
            && let Some(i) = self.history.iter().position(|(k, _)| k == g)
        {
            let (_, msgs) = self.history.remove(i);
            self.free_riffs(&msgs);
        }
        let songs: Vec<(String, Vec<Value>)> = self.history.iter().filter(|(k, _)| is_jam_voice(k)).cloned().collect();
        let mut next: Vec<(String, Vec<Value>)> = c
            .channels
            .iter()
            .map(|ch| (ch.clone(), self.hist(ch).to_vec()))
            .collect();
        next.extend(songs);
        self.history = next;
        if let Some(g) = &gone {
            self.topics.remove(g);
        }
        self.all(&json!({"t": "channels", "channels": c.channels, "topics": self.topics}));
        self.all(&json!({"t": "notice", "text": format!("{} {} #{}.", me.name, if gone.is_some() { "deleted" } else { "added" }, c.name)}));
    }

    fn voice_channel(&mut self, id: u32, me: &Who, msg: &Value) {
        let c = match channel_change(&self.voice_channels, msg) {
            Err(e) => return self.notice(id, &e, None),
            Ok(c) => c,
        };
        self.voice_channels.clone_from(&c.channels);
        for m in self
            .members
            .values_mut()
            .filter(|m| m.voice.as_deref() == Some(&c.name))
        {
            out_of_voice(m);
        }
        self.all(&json!({"t": "voiceChannels", "voiceChannels": c.channels}));
        let del = str_of(msg.get("do")) == "deletevoice";
        if del {
            self.push_roster(None);
        }
        self.all(&json!({"t": "notice", "text": format!("{} {} 🔊 {}.", me.name, if del { "deleted" } else { "added" }, c.name)}));
    }

    /// The Danger zone: everything the room keeps goes, and everyone is out. Only the host's own app may.
    fn destroy(&mut self, id: u32, why: &str) -> Option<String> {
        let m = self.me(id)?;
        if !(m.admin && loopback(&m.ip)) {
            return Some("Only the host can delete a hosted room.".into());
        }
        self.erase();
        let v = json!({"t": "error", "msg": why, "code": "deleted"});
        for m in self.members.values() {
            m.text(wire(&v));
            let _ = m.tx.send(Out::Close);
        }
        self.members.clear();
        None
    }

    /// Everything the room keeps goes; it starts again from nothing (its password is the host's setting).
    pub(super) fn erase(&mut self) {
        self.tickets.clear();
        self.landed.clear();
        self.landed_order.clear();
        self.history = CHANNELS.iter().map(|c| ((*c).to_string(), vec![])).collect();
        self.jams.clear();
        self.voice_channels = VOICE_CHANNELS.iter().map(|c| (*c).to_string()).collect();
        self.topics.clear();
        self.board.clear();
        self.emoji.clear();
        self.title.clear();
        self.icon.clear();
        self.events.clear();
        self.ee.clear();
        self.magic = text::magic_of(None);
        self.babytalk = 0;
        self.open = false;
        self.reads.clear();
        self.bans.clear();
        self.jam_dir_gone = true;
        self.jam_gen += 1;
        self.resumes.clear();
        self.fails.clear();
        self.writes.clear();
    }
}
