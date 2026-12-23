use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{MemberId, Ms, MsgId};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct Reply {
    pub id: MsgId,
    pub name: String,
    pub text: String,
}

/// A poll as the sender asks for it (`chat.poll`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct PollSpec {
    pub question: String,
    pub options: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hours: Option<f64>,
}

/// A poll as stored: `votes` maps a voter's name to the option index.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct Poll {
    pub question: String,
    pub options: Vec<String>,
    pub votes: BTreeMap<String, u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ends: Option<Ms>,
}

/// Where a forwarded message first came from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct Fwd {
    pub name: String,
    pub channel: String,
    pub ts: Ms,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct RiffRef {
    pub blob: String,
    pub ext: String,
    pub size: u32,
    pub length: f64,
    pub peaks: Vec<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct FileRef {
    pub blob: String,
    pub size: u32,
}

/// A stored chat message as clients get it (never its `byKey`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct StoredMessage {
    pub id: MsgId,
    pub channel: String,
    pub from: MemberId,
    pub name: String,
    pub text: String,
    pub ts: Ms,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub w: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub h: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<Reply>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poll: Option<Poll>,
    // emoji and who reacted with it, in the order the room has them: the order they are drawn in
    #[serde(default, skip_serializing_if = "Option::is_none", with = "in_order")]
    #[ts(as = "Option<BTreeMap<String, Vec<String>>>")]
    pub reactions: Option<Vec<(String, Vec<String>)>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fwd: Option<Fwd>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub riff: Option<RiffRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<FileRef>,
    /// The Drive file id of a kept chat file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drive: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drive_size: Option<u32>,
    /// A jam event the room itself said (#637): `song`, `voice` or `take`. Nobody owns it or can act on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<String>,
}

/// What a delete leaves, so ids are never reused.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct Tombstone {
    pub id: MsgId,
    pub channel: String,
    pub deleted: bool,
}

/// A chat message or its tombstone (the tombstone has `deleted` and nothing else, so it is tried first).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
#[serde(untagged)]
pub enum ChatMessage {
    Deleted(Tombstone),
    Stored(Box<StoredMessage>),
}

/// A magic word's marker on a new message (`chat.fx`): a built-in's `id`, or a custom word's style, emoji and sound.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct Fx {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound: Option<String>,
}

/// A direct message, never stored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct DirectMessage {
    pub from: MemberId,
    pub to: MemberId,
    pub name: String,
    pub text: String,
    pub ts: Ms,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub w: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub h: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fwd: Option<Fwd>,
}

/// One row of a chat search.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct SearchHit {
    pub channel: String,
    pub name: String,
    pub text: String,
    pub ts: Ms,
}

/// A source message for a forward: a message in a channel the sender sees.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct Src {
    pub channel: String,
    pub id: MsgId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct Sound {
    pub name: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct Emoji {
    pub name: String,
    pub pic: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct GifResult {
    pub title: String,
    pub preview: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub w: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub h: Option<u32>,
}

/// A scheduled jam.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct RoomEvent {
    pub id: String,
    pub title: String,
    pub when: Ms,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<String>,
    pub by: String,
    pub going: Vec<String>,
}

/// A room's magic words (admins only).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct MagicWords {
    pub off: Vec<String>,
    pub custom: Vec<MagicWord>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct MagicWord {
    pub word: String,
    pub style: String,
    pub emoji: Vec<String>,
    pub sound: String,
    pub on: bool,
}

/// A JSON object read and written as its entries, in the order they are in it.
mod in_order {
    use serde::de::{Deserializer, MapAccess, Visitor};
    use serde::ser::{SerializeMap as _, Serializer};

    type Entries = Option<Vec<(String, Vec<String>)>>;

    #[allow(clippy::ref_option)] // serde's signature
    pub fn serialize<S: Serializer>(v: &Entries, s: S) -> Result<S::Ok, S::Error> {
        let Some(v) = v else { return s.serialize_none() };
        let mut map = s.serialize_map(Some(v.len()))?;
        for (k, who) in v {
            map.serialize_entry(k, who)?;
        }
        map.end()
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Entries, D::Error> {
        struct Map;
        impl<'de> Visitor<'de> for Map {
            type Value = Entries;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a map or null")
            }

            fn visit_unit<E>(self) -> Result<Entries, E> {
                Ok(None)
            }

            fn visit_none<E>(self) -> Result<Entries, E> {
                Ok(None)
            }

            fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Entries, D::Error> {
                d.deserialize_map(Map)
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Entries, A::Error> {
                let mut out = vec![];
                while let Some(e) = map.next_entry()? {
                    out.push(e);
                }
                Ok(Some(out))
            }
        }
        d.deserialize_option(Map)
    }
}
