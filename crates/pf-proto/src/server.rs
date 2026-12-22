use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{
    ChatMessage, DirectMessage, Emoji, Fx, GifResult, Grant, IceServer, JamChat, JamDragAt, JamListItem, JamTicket,
    Loop, MagicWords, Member, MemberId, Ms, MsgId, OfflineMember, Profile, RoomEvent, SearchHit, Signal, SongBody,
    SongId, Sound,
};

/// A full welcome: `createRoom().welcome` in `shared/room-core.ts`. Fields marked optional are the ones an older server
/// lacks (no `resume`, no `voiceChannels`, ...) or that only the room server sends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct FullWelcome {
    pub v: u32,
    pub id: MemberId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resumed: Option<bool>,
    pub channels: Vec<String>,
    pub topics: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice_channels: Option<Vec<String>>,
    #[serde(deserialize_with = "crate::readable::by_channel")]
    pub history: BTreeMap<String, Vec<ChatMessage>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mine: Option<Vec<MsgId>>,
    pub pics: BTreeMap<String, String>,
    pub profiles: BTreeMap<String, Profile>,
    #[serde(deserialize_with = "crate::readable::list")]
    pub board: Vec<Sound>,
    #[serde(deserialize_with = "crate::readable::list")]
    pub emoji: Vec<Emoji>,
    /// The room stickers' names (#623); `None` from a server that has none to offer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stickers: Option<Vec<String>>,
    /// The display name an admin gave the room (#621); none: the address shows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room_name: Option<String>,
    /// The room's picture, a PNG or GIF data URL (#622).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room_pic: Option<String>,
    #[serde(deserialize_with = "crate::readable::list")]
    pub jams: Vec<JamListItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jam_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ee: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub babytalk: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baby_seed: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ice_servers: Option<Vec<IceServer>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offline: Option<Vec<OfflineMember>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_max: Option<u32>,
    /// We may invite people here (worker only; #547): an admin, or with access where members invite.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub may_invite: Option<bool>,
    /// The room makes invite links (`ClientMsg::Link`, worker only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub links: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

/// A lite welcome (`lite: true`): no resume, TURN, pictures, profiles, events or peek key.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct LiteWelcome {
    pub v: u32,
    pub id: MemberId,
    pub lite: bool,
    pub channels: Vec<String>,
    pub voice_channels: Vec<String>,
    #[serde(deserialize_with = "crate::readable::by_channel")]
    pub history: BTreeMap<String, Vec<ChatMessage>>,
    pub mine: Vec<MsgId>,
    pub latest: BTreeMap<String, Ms>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room_pic: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open: Option<bool>,
    /// We may invite people here (worker only; #547): an admin, or with access where members invite.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub may_invite: Option<bool>,
    /// The room makes invite links (`ClientMsg::Link`, worker only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub links: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

/// The lite welcome has `lite` and a full one doesn't, so the lite one is tried first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
#[serde(untagged)]
pub enum Welcome {
    Lite(LiteWelcome),
    Full(Box<FullWelcome>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
#[serde(rename_all = "camelCase")]
pub enum ErrorCode {
    PrivateServer,
    Deleted,
}

/// Search, sounds, GIFs and previews answer with their `results`, or an `error`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct SearchAnswer {
    pub q: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub results: Option<Vec<SearchHit>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct SoundsAnswer {
    pub q: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub results: Option<Vec<Sound>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Worker: `results` come from KLIPY; the host answers `error`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct GifsAnswer {
    pub q: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pos: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub results: Option<Vec<GifResult>>,
    /// KLIPY's next-page token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// These are stickers (#623); an older server ignores the ask and answers GIFs without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stickers: Option<bool>,
}

/// A link preview as the worker found it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct LinkPreview {
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumb: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub w: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub h: Option<u32>,
    // The thumb is a video (a GIF as mp4/webm), not an image.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video: Option<bool>,
}

/// Worker: a preview (none for a page without one), or an error. The host answers `error` only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct PreviewAnswer {
    pub url: String,
    /// `null` with an `error` is the worker's "no preview for that link" (cached); absent is a retry later or a host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(with = "crate::double_option")]
    #[ts(type = "import('./LinkPreview').LinkPreview | null", optional)]
    pub preview: Option<Option<LinkPreview>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Worker: whether the room's Google Drive is linked, or (after `link`) the consent page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct DriveAnswer {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Bytes the room's audio and files take on the server, of `max` (#644).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    /// The linked Drive's room budget.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drive_used: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drive_max: Option<f64>,
    /// This server isn't set up for Google Drive: offer no Link.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unset: Option<bool>,
}

/// `{t:'click'}` as relayed: all of `bpm`, `beats`, `at` and `id`, or none.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct ClickMsg {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bpm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beats: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<MemberId>,
}

/// `{t:'play'}` as relayed: a song, where in it, and when, or none.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct PlayMsg {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub song: Option<SongId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<Ms>,
    #[serde(rename = "loop")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loop_: Option<Loop>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<MemberId>,
}

/// A message from a room server to a client, `{t, ...fields}`. Use `parse_server` to skip a `t` we don't know.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
#[serde(tag = "t")]
pub enum ServerMsg {
    Welcome(Welcome),
    Members {
        members: Vec<Member>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gone: Option<MemberId>,
    },
    Error {
        msg: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<ErrorCode>,
    },
    Notice {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        nonce: Option<String>,
    },
    /// Worker: you were made admin.
    Key {
        key: String,
    },
    /// Worker: the key for this room's peek URL (64 hex characters).
    Peek {
        peek: String,
    },
    Offline {
        who: String,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pic: Option<String>,
        seen: Ms,
    },
    /// Leave voice: your account joined it on another device, or (`by`, #667) an admin of that name disconnected you.
    Moved {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<String>,
    },
    /// An admin renamed a channel (#667): sent before the new list, so what an app keeps under `from` moves to `to`.
    ChannelRenamed {
        from: String,
        to: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        voice: bool,
    },
    Open {
        open: bool,
    },
    Babytalk {
        on: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seed: Option<u32>,
    },
    Channels {
        channels: Vec<String>,
        topics: BTreeMap<String, String>,
    },
    VoiceChannels {
        voice_channels: Vec<String>,
    },
    Jams {
        #[serde(deserialize_with = "crate::readable::list")]
        jams: Vec<JamListItem>,
    },
    /// A new message; the sender's own copy carries `nonce`.
    Chat {
        msg: ChatMessage,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fx: Option<Vec<Fx>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        nonce: Option<String>,
    },
    /// A new system line in a song's chat (#637): never a `chat`, so older apps ignore it.
    System {
        msg: ChatMessage,
    },
    /// A stored message changed (reaction, edit, tombstone, pin, vote, a chat file's copy).
    Update {
        msg: ChatMessage,
    },
    Dm {
        msg: DirectMessage,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        nonce: Option<String>,
    },
    Pins {
        channel: String,
        #[serde(deserialize_with = "crate::readable::list")]
        msgs: Vec<ChatMessage>,
    },
    /// The answer to `songNews`: each song chat's newer messages (songs with none are left out).
    SongNews {
        #[serde(deserialize_with = "crate::readable::by_channel")]
        history: BTreeMap<String, Vec<ChatMessage>>,
        mine: Vec<MsgId>,
    },
    Search(SearchAnswer),
    Typing {
        id: MemberId,
        channel: String,
    },
    Read {
        reads: BTreeMap<String, Ms>,
    },
    Avatar {
        id: MemberId,
        #[ts(optional = false)]
        pic: Option<String>,
    },
    Profile {
        id: MemberId,
        profile: Profile,
    },
    Click(ClickMsg),
    Play(PlayMsg),
    Time {
        c: f64,
        s: f64,
    },
    Signal {
        from: MemberId,
        data: Signal,
    },
    Ee {
        ee: Vec<String>,
    },
    Ring {
        from: MemberId,
        channel: String,
    },
    Sound {
        from: MemberId,
        name: String,
        url: String,
    },
    Sounds(SoundsAnswer),
    Board {
        #[serde(deserialize_with = "crate::readable::list")]
        sounds: Vec<Sound>,
    },
    Emoji {
        #[serde(deserialize_with = "crate::readable::list")]
        emoji: Vec<Emoji>,
    },
    Stickers {
        stickers: Vec<String>,
    },
    /// One sticker's picture, asked for.
    Sticker {
        name: String,
        pic: String,
    },
    /// The room's display name and picture after a change; an absent one is unset.
    RoomLook {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pic: Option<String>,
    },
    Events {
        #[serde(deserialize_with = "crate::readable::list")]
        events: Vec<RoomEvent>,
        mine: Vec<String>,
    },
    Gifs(GifsAnswer),
    Preview(PreviewAnswer),
    Drive(DriveAnswer),
    Magic {
        magic: MagicWords,
    },
    /// The answer to our `ClientMsg::Grant`: they have access now, or why not.
    Grant {
        who: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Someone here gave our account access to another room on this server and says so (#547): a room's name only.
    Invite {
        from: MemberId,
        room: String,
    },
    /// The answer to our `ClientMsg::Invite`: they were told, or why not.
    Invited {
        who: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// The invite link we asked for (`ClientMsg::Link`): its `code`, or why not.
    Link {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    Access {
        grants: Vec<Grant>,
        invites: crate::Invites,
    },
    JamChat(JamChat),
    JamSong {
        song: SongBody,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<MemberId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        created: Option<bool>,
    },
    JamTicket(JamTicket),
    /// A friend is dragging regions in a song we have open (#697); `at` empty: they let go.
    JamDrag {
        id: MemberId,
        song: SongId,
        at: Vec<JamDragAt>,
    },
}
