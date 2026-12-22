//! Admin actions on channels and voice (#667, shared/room-core.ts): rename a text or voice channel, disconnect someone.
use super::*;

/// rules.ts `renameChange`: `(from, to, channels)`, `None` when `to` is its name already, or the room's words.
fn rename_change(channels: &[String], msg: &Value) -> Result<Option<(String, String, Vec<String>)>, String> {
    let tag = if str_of(msg.get("do")) == "renamevoice" {
        "🔊 "
    } else {
        "#"
    };
    let from = channel_name(msg.get("name"));
    let Some(from) = from.clone().filter(|f| channels.contains(f)) else {
        let typed: String = str_of(msg.get("name")).chars().take(24).collect();
        return Err(format!("There's no {tag}{}.", from.unwrap_or(typed)));
    };
    let Some(to) = channel_name(msg.get("to")) else {
        return Err("A channel name is letters, numbers, - or _, up to 24.".into());
    };
    if to == from {
        return Ok(None);
    }
    if channels.contains(&to) {
        return Err(format!("{tag}{to} already exists."));
    }
    let next = channels
        .iter()
        .map(|c| if *c == from { to.clone() } else { c.clone() })
        .collect();
    Ok(Some((from, to, next)))
}

impl Room {
    /// `channelRenamed` goes first, so apps move what they keep under the old name before the new list arrives.
    pub(super) fn rename_channel(&mut self, id: u32, me: &Who, msg: &Value) {
        let voice = str_of(msg.get("do")) == "renamevoice";
        let channels = if voice {
            self.voice_channels.clone()
        } else {
            self.texts()
        };
        let (from, to, next) = match rename_change(&channels, msg) {
            Err(e) => return self.notice(id, &e, None),
            Ok(None) => return,
            Ok(Some(c)) => c,
        };
        if let Some(e) = self.limit("channelRename", id, LIM_LOOK, None) {
            return self.notice(id, e, None);
        }
        let mut renamed = json!({"t": "channelRenamed", "from": from, "to": to});
        if voice {
            renamed["voice"] = true.into();
            self.voice_channels.clone_from(&next);
            for m in self.members.values_mut().filter(|m| m.voice.as_deref() == Some(&from)) {
                m.voice = Some(to.clone());
            }
            self.all(&renamed);
            self.all(&json!({"t": "voiceChannels", "voiceChannels": next}));
            self.push_roster(None);
            self.rename_events(&from, &to);
        } else {
            self.all(&renamed);
            for (name, msgs) in &mut self.history {
                if *name == from {
                    name.clone_from(&to);
                    for m in msgs {
                        m["channel"] = to.clone().into();
                    }
                }
            }
            for reads in self.reads.values_mut() {
                reads.remove(&to); // left by an earlier channel of that name
                if let Some(ts) = reads.remove(&from) {
                    reads.insert(to.clone(), ts);
                }
            }
            if let Some(topic) = self.topics.remove(&from) {
                self.topics.insert(to.clone(), topic);
            }
            self.all(&json!({"t": "channels", "channels": next, "topics": self.topics}));
        }
        let tag = if voice { "🔊 " } else { "#" };
        self.all(&json!({"t": "notice", "text": format!("{} renamed {tag}{from} to {tag}{to}.", me.name)}));
    }

    /// A renamed voice channel's scheduled jams follow it.
    fn rename_events(&mut self, from: &str, to: &str) {
        let mut any = false;
        for e in &mut self.events {
            if e.get("voice").and_then(Value::as_str) == Some(from) {
                e["voice"] = to.into();
                any = true;
            }
        }
        if any {
            self.send_events_all();
        }
    }

    /// Out of voice, still in the room: their app hangs up on `moved`, as for a move to another device.
    pub(super) fn disconnect(&mut self, id: u32, me: &Who, them: u32) {
        let Some(name) = self
            .members
            .get(&them)
            .filter(|m| m.voice.is_some())
            .map(|m| m.name.clone())
        else {
            return self.notice(id, "They aren't in voice.", None);
        };
        if let Some(m) = self.members.get_mut(&them) {
            out_of_voice(m);
        }
        self.send(them, &json!({"t": "moved", "by": me.name}));
        self.push_roster(None);
        self.all(&json!({"t": "notice", "text": format!("{} disconnected {name} from voice.", me.name)}));
    }
}
