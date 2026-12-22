use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use pf_proto::{
    AdminReq, BoardReq, DriveReq, EmojiReq, MemberId, MsgId, Presence, Profile, Reply, Search, Signal, Src, StickerReq,
};

use crate::call::{AudioQuality, Ears, VoiceBuffer};

/// A room server's WebSocket address, e.g. `wss://ping.shittydev.com/room/jam` or `ws://127.0.0.1:8787/room/x`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RoomUrl(pub String);

/// Everything `{t:'join'}` needs. `lite` (a room the app isn't showing) holds each channel's `since`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct JoinRequest {
    pub url: RoomUrl,
    pub name: String,
    pub password: String,
    /// This room's admin key, if we have one.
    pub key: Option<String>,
    /// A signed identity (worker only), used for the first connect only; later ones ask the `Identity`.
    pub identity: Option<String>,
    /// An invite link's code (#545): sent until the room lets us in, then forgotten. A secret: never logged.
    pub inv: Option<String>,
    pub lite: Option<BTreeMap<String, u64>>,
    /// Keep trying (1, 2, 4 … 60 s) when the first connect fails, as a launch join does. A lite join always does.
    pub retry: bool,
}

/// What the UI asks of the core (ADR-026). It never changes state any other way.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", content = "c", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Command {
    /// Join a room (replacing any current one).
    Join(Box<JoinRequest>),
    /// Leave the room and stay out.
    Leave,
    /// Ask the room for an invite link (`RoomVm::links`): `Event::InviteLink`, or `Event::InviteRefused`.
    InviteLink,
    /// Give `who` access to this room (`inviting.rs`): `Event::InviteAnswer`. `later`: leave them an invite too, as they
    /// aren't online with us.
    GiveAccess {
        who: String,
        #[serde(default)]
        later: bool,
    },
    /// Tell the account `who`, in this room too, that it has access to `room`: `Event::InviteAnswer`.
    Invite {
        who: String,
        room: String,
    },
    /// Send a message to a channel. It shows at once as pending.
    SendChat {
        channel: String,
        text: String,
        reply: Option<Reply>,
    },
    /// Send a picture (a `data:image/jpeg;base64,` or GIF data URL under 100,000 characters) with optional text.
    SendImage {
        channel: String,
        text: String,
        image: String,
        w: Option<u32>,
        h: Option<u32>,
    },
    /// Ask the room to store a chat file up to its `file_max` (jam `file`): the answer is `Event::FileTicket` or
    /// `Event::FileRefused`. `text` is the message's `📎` line and `[file:id]` tag; `id` names the upload.
    StoreFile {
        id: String,
        channel: String,
        size: u64,
        text: String,
        image: Option<String>,
        w: Option<u32>,
        h: Option<u32>,
    },
    /// Ask the room to take a riff (jam `riff`), answered as [`Command::StoreFile`] is; the MP3 goes to the ticket's URL.
    StoreRiff {
        id: String,
        channel: String,
        size: u32,
        /// Seconds.
        length: f64,
        /// The waveform, 0 to 1.
        peaks: Vec<f64>,
    },
    /// Ask the room to take a jam take recorded in the browser (jam `upload`, the desktop outbox's own message: `take`
    /// holds its `song`, `track`, `ext`, `size` and place), answered as [`Command::StoreFile`] is; the file goes to the
    /// ticket's URL.
    StoreTake {
        id: String,
        take: serde_json::Value,
    },
    /// Post a poll: 2 to 10 options; `hours` closes it after that long.
    SendPoll {
        channel: String,
        question: String,
        options: Vec<String>,
        hours: Option<f64>,
    },
    /// Send a message that failed again.
    Retry {
        channel: String,
        key: String,
    },
    /// Message one person (live only: the room stores nothing). It shows at once as pending.
    SendDm {
        to: MemberId,
        text: String,
        image: Option<String>,
        w: Option<u32>,
        h: Option<u32>,
    },
    /// Send a direct message that failed again.
    RetryDm {
        to: MemberId,
        key: String,
    },
    /// Mark a conversation read (opening one nobody wrote in yet starts it).
    ReadDm {
        with: MemberId,
    },
    /// Close a conversation (its ×): it and any unsent messages in it are dropped.
    CloseDm {
        with: MemberId,
    },
    /// Change your own message.
    Edit {
        channel: String,
        id: MsgId,
        text: String,
    },
    /// Delete your own message (or any as an admin).
    Delete {
        channel: String,
        id: MsgId,
    },
    /// React with an emoji; the same again takes it back.
    React {
        channel: String,
        id: MsgId,
        emoji: String,
    },
    Pin {
        channel: String,
        id: MsgId,
        pinned: bool,
    },
    /// Ask for a channel's pins (they arrive in `ChannelVm.pins`).
    Pins {
        channel: String,
    },
    /// Vote in a poll; `None` takes the vote back.
    Vote {
        channel: String,
        id: MsgId,
        option: Option<u32>,
    },
    /// Copy a message into another channel (the room makes the copy and says who wrote it first).
    Forward {
        channel: String,
        src: Src,
    },
    /// Forward a message to one person.
    ForwardDm {
        to: MemberId,
        src: Src,
    },
    /// Search the room's channels; the answer lands in `ChatVm.search`.
    Search(Search),
    /// The GIF picker: search (or trending with an empty `q`); `pos` is `GifsVm.next` for More GIFs.
    Gifs {
        q: String,
        pos: Option<String>,
        /// KLIPY stickers instead.
        #[serde(default)]
        stickers: bool,
    },
    /// A room sticker's picture, or (admins) adding or removing one.
    Sticker(StickerReq),
    /// Ask for a link's preview card, once per URL per session.
    Preview {
        url: String,
    },
    /// Mark a channel unread from this message on, on this device only.
    MarkUnread {
        channel: String,
        id: MsgId,
    },
    /// Send the read times waiting out the 30 s throttle now (the page is hiding or closing).
    FlushReads,
    /// Mark a channel read up to its newest message. Sent to the room only when signed in (guests keep read state
    /// per device).
    MarkRead {
        channel: String,
    },
    /// Tell the room we're typing.
    Typing {
        channel: String,
    },
    /// Join a voice channel, or leave voice with `None`; calls follow the roster (`CallEvent::Peers`).
    SetVoice(Option<String>),
    /// Leave a song's jam voice: back to the voice channel you came from, if it's still there, else out of voice.
    LeaveJamVoice,
    /// Our mute and deafen, as friends see them.
    SetMic {
        muted: bool,
        deafened: bool,
    },
    /// Our status line, emoji, presence and activity.
    SetStatus {
        status: Option<String>,
        emoji: Option<String>,
        presence: Option<Presence>,
        activity: Option<String>,
    },
    /// Change our name.
    Rename(String),
    /// A call's signalling to one friend (the platform's calls hand it over; sent only while joined).
    Signal {
        to: MemberId,
        data: Signal,
    },
    /// Your own mix of a friend (My ears), kept by their name.
    SetEars {
        name: String,
        ears: Ears,
    },
    /// Mute friends' instruments: every friend's instrument track, their voices left alone.
    SetInstrumentsOff(bool),
    /// The Audio quality choice (per device).
    SetAudioQuality(AudioQuality),
    /// Max everything (per device): speech at the music rate too.
    SetMaxEverything(bool),
    /// The voice buffer.
    SetVoiceBuffer(VoiceBuffer),
    /// Our profile picture (a JPEG data URL, the UI crops it to 128 px), or `None` to remove it. Kept across joins and
    /// sent after every welcome.
    SetAvatar(Option<String>),
    /// Our name colour and font, and about me. Kept across joins and sent after every welcome.
    SetProfile(Profile),
    /// An admin request (or `/claim`, `/ee`): the room checks we may, and answers with a notice.
    Admin(AdminReq),
    /// The room's Google Drive (room server only): its status, an admin's Link (the answer is `Event::DriveSignIn`) or
    /// Unlink (everyone gets the new status).
    Drive(DriveReq),
    /// The jam room (jam-next.md).
    Jam(crate::jam::state::JamCmd),
    /// Play a board sound for our voice channel (it must be on the board; the room relays it to everyone there, us too).
    PlaySound {
        url: String,
    },
    /// Search for sounds to add (the soundboard's Add sounds); the answer lands in `RoomVm.sounds`.
    Sounds {
        q: String,
    },
    /// Add a sound to the board or remove one (anyone may).
    Board(BoardReq),
    /// Add or remove a room emoji (admins; the room says why it can't).
    Emoji(EmojiReq),
    /// Ring a friend into our voice channel (the room checks we're in voice and limits how often).
    Ring {
        to: MemberId,
    },
    /// The platform's calls say who we're connected to and who is speaking, sorted (the tiles' "Connecting…" and ring).
    CallState {
        up: Vec<MemberId>,
        speaking: Vec<MemberId>,
        /// Friends whose camera we're receiving.
        cameras: Vec<MemberId>,
        /// Friends sending an instrument track.
        instruments: Vec<MemberId>,
        /// Friends whose screen share we're receiving.
        shares: Vec<MemberId>,
    },
    /// Someone else is signed in on this device now (or nobody): the room is joined again as them, with a new id. The call
    /// goes on, the direct messages don't. `key`: this device's admin key for the room.
    Reidentify {
        key: Option<String>,
    },
    /// The platform's calls answer [`CallEvent::HandOver`](crate::CallEvent::HandOver): what they send from now on is the
    /// new room's.
    HandedOver,
    /// Scheduled jams: add, edit, answer, delete (the list is `RoomVm.schedule`).
    Schedule(crate::schedule::ScheduleCmd),
}
