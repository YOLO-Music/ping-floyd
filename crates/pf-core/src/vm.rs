use pf_proto::{ErrorCode, MemberId, Ms, MsgId, Presence, Profile, Voice};

/// A view model whose revision goes up each time it changes.
pub(crate) trait Revised {
    fn revision_mut(&mut self) -> &mut u64;
}

macro_rules! revised {
    ($t:ty) => {
        impl Revised for $t {
            fn revision_mut(&mut self) -> &mut u64 {
                &mut self.revision
            }
        }
    };
}

/// What went wrong and the room server's words for it.
#[derive(Debug, Clone, PartialEq)]
pub struct Problem {
    pub message: String,
    pub code: Option<ErrorCode>,
}

/// Where the session is.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Phase {
    #[default]
    Idle,
    Connecting,
    Joined,
    /// The socket dropped; `attempt` is how many tries so far (1, 2, 4 … 60 s apart).
    Reconnecting {
        attempt: u32,
    },
    /// A join the room refused (wrong password, banned, a private server), or no way to reach it. Not retried.
    Failed(Problem),
    /// Kicked, banned or the room deleted while joined. Not retried.
    Removed(Problem),
}

/// The session and the room's settings.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RoomVm {
    pub revision: u64,
    pub phase: Phase,
    pub me: Option<MemberId>,
    /// A lite session: history and roster only.
    pub lite: bool,
    pub open: bool,
    pub voice_channels: Vec<String>,
    /// The admin key the room gave us (keep it, join with it next time).
    pub key: Option<String>,
}
revised!(RoomVm);

/// Whether the room has our message yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    Sent,
    Pending,
    /// Refused or lost: show "Not sent" with Retry.
    Failed,
}

/// One message in a channel. `key` is stable while a pending message becomes the room's copy.
#[derive(Debug, Clone, PartialEq)]
pub struct MessageVm {
    pub key: String,
    pub id: Option<MsgId>,
    pub from: Option<MemberId>,
    pub name: String,
    pub text: String,
    pub ts: Ms,
    pub mine: bool,
    pub edited: bool,
    pub delivery: Delivery,
}

/// A text channel with its topic and messages, oldest first.
#[derive(Debug, Clone, PartialEq)]
pub struct ChannelVm {
    pub name: String,
    pub topic: String,
    pub messages: Vec<MessageVm>,
}

/// All text channels.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ChatVm {
    pub revision: u64,
    pub channels: Vec<ChannelVm>,
}
revised!(ChatVm);

/// A member of the room, from the roster.
#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::struct_excessive_bools)] // a roster row's flags, as the UI draws them
pub struct PersonVm {
    pub id: MemberId,
    pub name: String,
    pub is_me: bool,
    pub admin: bool,
    pub voice: Voice,
    pub muted: bool,
    pub deafened: bool,
    pub status: Option<String>,
    pub emoji: Option<String>,
    pub presence: Option<Presence>,
    pub activity: Option<String>,
    /// Gone from the roster after our reconnect, kept for up to 20 s in case they're back.
    pub ghost: bool,
    /// Their profile picture (a JPEG data URL); `None`: a letter avatar.
    pub pic: Option<String>,
    /// Their name colour and font, and about me.
    pub profile: Option<Profile>,
    /// No signed identity, on a room server (listed under Guests). Always false on a host, which checks none.
    pub guest: bool,
    /// One account is one person: its devices' labels ("Mac app", "Windows browser"), for the hover. Empty for a guest.
    pub devices: Vec<String>,
}

/// A signed-in account that isn't here (worker only).
#[derive(Debug, Clone, PartialEq)]
pub struct OfflineVm {
    pub who: String,
    pub name: String,
    pub pic: Option<String>,
    pub seen: Ms,
}

/// Who is in the room.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PeopleVm {
    pub revision: u64,
    pub members: Vec<PersonVm>,
    /// Accounts seen before and not here now, last seen first, at most 100.
    pub offline: Vec<OfflineVm>,
}
revised!(PeopleVm);

/// One-off things for the UI (a toast, a reset), not state.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// The room refused something and said why.
    Notice(String),
    /// The room made us an admin, or told us its key: keep it.
    Key(String),
    /// Our account joined voice on another device.
    Moved,
    /// A reconnect didn't get our id back (a new one): everything was cleared and rebuilt from the new welcome.
    SessionReset,
}
