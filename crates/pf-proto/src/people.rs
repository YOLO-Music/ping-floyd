use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{MemberId, Ms, SongId, TrackId};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
#[serde(rename_all = "lowercase")]
pub enum Presence {
    Idle,
    Dnd,
    Invisible,
}

/// `{color?, font?, about?}`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct Profile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<String>,
}

/// A roster entry. `voice` is a voice channel, a song's `jam:<id>`, or `false`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct Member {
    pub id: MemberId,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub who: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    #[ts(type = "string | false")]
    pub voice: Voice,
    pub admin: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lite: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rec: Option<SongId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rec_tracks: Option<Vec<TrackId>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presence: Option<Presence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub muted: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deafened: Option<bool>,
}

/// Where a member is in voice: out, or in a channel (`jam:<id>` for a song's jam voice).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Voice {
    Out,
    In(String),
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum VoiceWire {
    In(String),
    Out(bool),
}

impl Serialize for Voice {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Voice::Out => VoiceWire::Out(false),
            Voice::In(c) => VoiceWire::In(c.clone()),
        }
        .serialize(s)
    }
}

impl<'de> Deserialize<'de> for Voice {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        match VoiceWire::deserialize(d)? {
            VoiceWire::In(c) => Ok(Voice::In(c)),
            // shortcut: a roster `voice: true` (a server from before voice channels) is refused, not mapped to the first channel
            VoiceWire::Out(false) => Ok(Voice::Out),
            VoiceWire::Out(true) => Err(serde::de::Error::custom(
                "voice: true is from servers before voice channels",
            )),
        }
    }
}

/// A signed-in account that is not here (worker only).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct OfflineMember {
    pub who: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pic: Option<String>,
    pub seen: Ms,
}

/// A browser `RTCIceServer`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct IceServer {
    pub urls: IceUrls,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
#[serde(untagged)]
pub enum IceUrls {
    One(String),
    Many(Vec<String>),
}

/// The running click a rejoin hands back, and what `click` messages carry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct ClickState {
    pub bpm: f64,
    pub beats: u32,
    pub at: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<MemberId>,
}

/// A song's loop in bars.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct Loop {
    pub from: f64,
    pub to: f64,
}

/// A grant of access by `who` (worker only).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct Grant {
    pub who: String,
    pub by: String,
    pub at: Ms,
}
