use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{
    ClickState, JamDragAt, JamReq, Loop, MemberId, Ms, MsgId, PollSpec, Presence, Profile, Reply, Signal, SongId, Src,
};

/// A seamless reconnect: this member id back.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct Resume {
    pub id: MemberId,
    pub secret: String,
}

/// A lite join for a room the app isn't showing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct Lite {
    pub since: BTreeMap<String, Ms>,
}

/// `{t:'join'}`: the first message on every socket.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct Join {
    pub v: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    /// Worker only: this room's admin key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_keys_old: Option<Vec<String>>,
    /// Worker only: a signed identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<Resume>,
    /// Worker only: an invite link's code (#545), good for one join. A secret: never logged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inv: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lite: Option<Lite>,
}

/// A chat message to send. `image` is a JPEG or GIF data URL.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct Chat {
    pub channel: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub w: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub h: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<Reply>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poll: Option<PollSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nonce: Option<String>,
}

/// A direct message: `text` (with `image`), or `src` to forward a message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct Dm {
    pub to: MemberId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub w: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub h: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub src: Option<Src>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nonce: Option<String>,
}

/// `{t:'search'}`: `q` (2 to 100 characters, or empty with a filter) and filters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct Search {
    pub q: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(rename = "in")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has: Option<SearchHas>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<Ms>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<Ms>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
#[serde(rename_all = "lowercase")]
pub enum SearchHas {
    Link,
    File,
    Image,
    Riff,
}

/// `{t:'play'}` as a client sends it: no `song` stops.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct Play {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub song: Option<SongId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<Ms>,
    #[serde(rename = "loop")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loop_: Option<Loop>,
}

/// `{t:'click'}`: none of them stops.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct Click {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bpm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beats: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<Ms>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct MagicChange {
    pub op: MagicOp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub word: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
#[serde(rename_all = "lowercase")]
pub enum MagicOp {
    Get,
    Toggle,
    All,
    Save,
    Remove,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
#[serde(rename_all = "lowercase")]
pub enum Invites {
    Members,
    Admins,
}

/// `{t:'admin', do, ...}`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
#[serde(rename_all = "lowercase", rename_all_fields = "camelCase")]
#[serde(tag = "do")]
pub enum AdminReq {
    Kick {
        id: MemberId,
    },
    Ban {
        id: MemberId,
    },
    Unban,
    Admin {
        id: MemberId,
    },
    Unadmin {
        id: MemberId,
    },
    NewChannel {
        name: String,
    },
    DeleteChannel {
        name: String,
    },
    NewVoice {
        name: String,
    },
    DeleteVoice {
        name: String,
    },
    /// A text channel's new name (#667): its history, topic, pins and read places move with it.
    RenameChannel {
        name: String,
        to: String,
    },
    RenameVoice {
        name: String,
        to: String,
    },
    /// Out of voice, still in the room (#667).
    Disconnect {
        id: MemberId,
    },
    Topic {
        name: String,
        text: String,
    },
    Open {
        open: bool,
    },
    DeleteRoom,
    Magic(MagicChange),
    Babytalk {
        on: bool,
    },
    Claim,
    Password {
        password: String,
    },
    Access,
    Invites {
        invites: Invites,
    },
    Revoke {
        who: String,
    },
    RevokeAll,
    Ee {
        op: String,
        phrase: String,
    },
    /// The room's display name; empty clears it.
    RoomName {
        name: String,
    },
    /// The room's picture, a PNG or GIF data URL; null removes it.
    RoomPic {
        pic: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
#[serde(rename_all = "lowercase", rename_all_fields = "camelCase")]
#[serde(tag = "do")]
pub enum BoardReq {
    Add {
        name: String,
        url: String,
    },
    Remove {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
#[serde(rename_all = "lowercase", rename_all_fields = "camelCase")]
#[serde(tag = "do")]
pub enum EmojiReq {
    Add {
        name: String,
        pic: String,
    },
    Remove {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pic: Option<String>,
    },
}

/// Room stickers (#623): admins add and remove them; anyone asks for one's picture.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
#[serde(rename_all = "lowercase", rename_all_fields = "camelCase")]
#[serde(tag = "do")]
pub enum StickerReq {
    Add { name: String, pic: String },
    Remove { name: String },
    Get { name: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
#[serde(rename_all = "lowercase", rename_all_fields = "camelCase")]
#[serde(tag = "do")]
pub enum EventReq {
    Add {
        title: String,
        when: Ms,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        voice: Option<String>,
    },
    Rsvp {
        id: String,
        going: bool,
    },
    Delete {
        id: String,
    },
    /// Change a jam's title, time and channel (its maker or an admin); who's going stays. Rust relay only: today's
    /// worker answers "Unknown change".
    Edit {
        id: String,
        title: String,
        when: Ms,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        voice: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
#[serde(rename_all = "lowercase", rename_all_fields = "camelCase")]
#[serde(tag = "do")]
pub enum DriveReq {
    Status,
    Link,
    Unlink,
}

/// A message from a client to a room server, `{t, ...fields}`. Use `parse_client` to skip a `t` we don't know.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
#[serde(tag = "t")]
pub enum ClientMsg {
    Join(Join),
    Chat(Chat),
    Forward {
        channel: String,
        src: Src,
    },
    React {
        channel: String,
        id: MsgId,
        emoji: String,
    },
    Edit {
        channel: String,
        id: MsgId,
        text: String,
    },
    Delete {
        channel: String,
        id: MsgId,
    },
    Pin {
        channel: String,
        id: MsgId,
        pinned: bool,
    },
    /// `option: null` takes a vote back.
    Vote {
        channel: String,
        id: MsgId,
        #[ts(optional = false)]
        option: Option<u32>,
    },
    Pins {
        channel: String,
    },
    Search(Search),
    Typing {
        channel: String,
    },
    Read {
        reads: BTreeMap<String, Ms>,
    },
    /// Asked once after a welcome: the song chats' messages since they were read, for the unread counts (#631). `reads`:
    /// this device's marks on song chats; `since`: for a song with no mark here or on the account.
    SongNews {
        reads: BTreeMap<String, Ms>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        since: Option<Ms>,
    },
    Dm(Dm),
    Rename {
        name: String,
    },
    /// `pic: null` removes the picture.
    Avatar {
        #[ts(optional = false)]
        pic: Option<String>,
    },
    Profile {
        profile: Profile,
    },
    Status {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        emoji: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        presence: Option<Presence>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        activity: Option<String>,
    },
    Leave,
    Voice {
        joined: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        click: Option<ClickState>,
    },
    Mic {
        muted: bool,
        deafened: bool,
    },
    Clip {
        on: bool,
    },
    Signal {
        to: MemberId,
        data: Signal,
    },
    Ring {
        to: MemberId,
    },
    Sound {
        url: String,
    },
    Time {
        c: f64,
    },
    Click(Click),
    Play(Play),
    Sounds {
        q: String,
    },
    Board(BoardReq),
    Emoji(EmojiReq),
    Sticker(StickerReq),
    Event(EventReq),
    Gifs {
        q: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pos: Option<String>,
        /// KLIPY stickers, not GIFs (#623).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(optional, as = "Option<bool>")]
        stickers: bool,
    },
    Preview {
        url: String,
    },
    Grant {
        who: String,
        /// They aren't here to be told: the invite waits on the account server until their app looks (worker only, #548).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(optional, as = "Option<bool>")]
        later: bool,
    },
    /// Worker only: tell the account `who`, in this room too, that it has access to `room` (#547).
    Invite {
        who: String,
        room: String,
    },
    /// Worker only: make an invite link (#545); the answer is `ServerMsg::Link`.
    Link,
    Drive(DriveReq),
    Admin(AdminReq),
    Jam(JamReq),
    /// Regions being dragged, for the others who have that song open (#697); no `at` ends it.
    JamDrag {
        song: SongId,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        at: Vec<JamDragAt>,
    },
}
