//! `{t:'sticker'}` (#623): the room's stickers. A welcome lists their names; an app asks for the pictures it shows.
use serde_json::{Value, json};

use super::Room;
use crate::rules::chat::{LIM_EMOJI, LIM_STICKER_GET, sticker_change};

impl Room {
    pub(super) fn sticker_names(&self) -> Vec<&str> {
        self.stickers.iter().map(|(n, _)| n.as_str()).collect()
    }

    pub(super) fn sticker_msg(&mut self, id: u32, msg: &Value) {
        if msg.get("do").and_then(Value::as_str) == Some("get") {
            if self.limit("stickerGet", id, LIM_STICKER_GET, None).is_none()
                && let Some((name, pic)) = self
                    .stickers
                    .iter()
                    .find(|(n, _)| Some(n.as_str()) == msg.get("name").and_then(Value::as_str))
            {
                self.send(id, &json!({"t": "sticker", "name": name, "pic": pic}));
            }
            return;
        }
        let admin = self.me(id).is_some_and(|m| m.admin);
        let change = match self.limit("emoji", id, LIM_EMOJI, None) {
            Some(e) => Err(e.to_string()),
            None => sticker_change(&self.stickers, msg, admin),
        };
        match change {
            Err(e) => self.notice(id, &e, None),
            Ok(list) => {
                self.stickers = list;
                self.all(&json!({"t": "stickers", "stickers": self.sticker_names()}));
            }
        }
    }
}
