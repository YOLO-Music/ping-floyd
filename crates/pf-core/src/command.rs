use std::collections::BTreeMap;

use pf_proto::{Presence, Reply};

/// A room server's WebSocket address, e.g. `wss://ping.shittydev.com/room/jam` or `ws://127.0.0.1:8787/room/x`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RoomUrl(pub String);

/// Everything `{t:'join'}` needs. `lite` (a room the app isn't showing) holds each channel's `since`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct JoinRequest {
    pub url: RoomUrl,
    pub name: String,
    pub password: String,
    /// This room's admin key, if we have one.
    pub key: Option<String>,
    pub owner_key: Option<String>,
    pub owner_keys_old: Vec<String>,
    /// A signed identity (worker only).
    pub identity: Option<String>,
    /// Signed in to an account: a private server's refusal asks once for a fresh identity
    /// ([`crate::Event::IdentityNeeded`]) before the join fails.
    pub signed_in: bool,
    pub lite: Option<BTreeMap<String, u64>>,
}

/// What the UI asks of the core (ADR-026). It never changes state any other way.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// Join a room (replacing any current one).
    Join(Box<JoinRequest>),
    /// Leave the room and stay out.
    Leave,
    /// Send a message to a channel. It shows at once as pending.
    SendChat {
        channel: String,
        text: String,
        reply: Option<Reply>,
    },
    /// Send a message that failed again.
    Retry { channel: String, key: String },
    /// Tell the room we're typing.
    Typing { channel: String },
    /// Join a voice channel, or leave voice with `None`. (The calls themselves are a later issue.)
    SetVoice(Option<String>),
    /// Our mute and deafen, as friends see them.
    SetMic { muted: bool, deafened: bool },
    /// Our status line, emoji, presence and activity.
    SetStatus {
        status: Option<String>,
        emoji: Option<String>,
        presence: Option<Presence>,
        activity: Option<String>,
    },
    /// Change our name.
    Rename(String),
    /// The answer to [`crate::Event::IdentityNeeded`] for `url`: a fresh signed identity, or `None` when there is none.
    Identity { url: RoomUrl, identity: Option<String> },
}
