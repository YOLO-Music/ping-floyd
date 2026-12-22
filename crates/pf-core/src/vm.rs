use std::collections::BTreeMap;
use std::sync::Arc;

use serde::Serialize;

use pf_proto::{
    ErrorCode, FileRef, Fwd, GifResult, Grant, Invites, LinkPreview, MemberId, Ms, MsgId, Presence, Profile, Reply,
    SearchHit, Sound, Voice,
};

use crate::call::{CallVm, Ears};

/// A view model whose revision goes up each time it changes.
pub(crate) trait Revised {
    fn revision_mut(&mut self) -> &mut u64;
}

/// Puts `cur` in the watch if anything but its revision changed, one revision on.
pub(crate) fn put<T: PartialEq + Clone + Revised>(tx: &tokio::sync::watch::Sender<T>, cur: &T) {
    tx.send_if_modified(|old| {
        let mut next = cur.clone();
        *next.revision_mut() = *old.revision_mut();
        if next == *old {
            return false;
        }
        *next.revision_mut() += 1;
        *old = next;
        true
    });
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
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Problem {
    pub message: String,
    pub code: Option<ErrorCode>,
}

/// Where the session is.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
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
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
#[allow(clippy::struct_excessive_bools)] // the room's own switches
pub struct RoomVm {
    pub revision: u64,
    /// The room it's of, as [`PeopleVm::room`].
    pub room: Option<crate::RoomUrl>,
    pub phase: Phase,
    pub me: Option<MemberId>,
    /// A lite session: history and roster only.
    pub lite: bool,
    /// The display name an admin gave the room, to show in place of its address.
    pub name: Option<String>,
    /// The room's picture, a PNG or GIF data URL.
    pub pic: Option<Arc<str>>,
    pub open: bool,
    /// Babytalk is on.
    pub babytalk: bool,
    /// The room's magic words, once an admin asked (`AdminReq::Magic` get): the room sends them to admins only.
    pub magic: Option<pf_proto::MagicWords>,
    /// Who has remembered access (admins ask with `AdminReq::Access`).
    pub grants: Vec<Grant>,
    /// Who may invite, once the room has said.
    pub invites: Option<Invites>,
    pub voice_channels: Vec<String>,
    /// The admin key the room gave us (keep it, join with it next time).
    pub key: Option<String>,
    /// Our voice channel, Mute and Deafen, and the call settings.
    pub call: CallVm,
    /// The room's shared soundboard (at most 48), in the room's order.
    pub board: Vec<Sound>,
    /// The soundboard's last sound search (Add sounds) and its answer.
    pub sounds: Option<SoundsVm>,
    /// Baby talk's seed while it's on: everyone's baby picture comes from it and the name.
    pub baby_seed: Option<u32>,
    /// The room's scheduled jams.
    pub schedule: crate::schedule::ScheduleVm,
    /// The most a room server stores of a chat file, in bytes (its welcome's `fileMax`); none on a host, where files go
    /// peer to peer only.
    pub file_max: Option<u32>,
    /// The room makes invite links that work once (`Command::InviteLink`); else an invite carries the password.
    pub links: bool,
    /// We may invite people here (`Command::GiveAccess`), as the room said when we joined; it checks again each time.
    pub may_invite: bool,
    /// The room's Google Drive is linked (a room server only).
    pub drive_linked: bool,
    /// The room's linked Google Drive in full: who linked it, and why it broke.
    pub drive: DriveVm,
}
revised!(RoomVm);

/// The room's Google Drive for jam audio and kept files (`server/drive.ts`).
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveVm {
    pub linked: bool,
    /// The Google account that linked it.
    pub email: Option<String>,
    /// Why it stopped working ("an admin must link it again").
    pub error: Option<String>,
    /// An admin pressed Link and is waiting for the room's sign-in page (the app opens it in the system browser).
    pub linking: bool,
    /// How full the room is (#644).
    pub space: crate::RoomSpace,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SoundsVm {
    pub q: String,
    pub loading: bool,
    pub results: Vec<Sound>,
    pub error: Option<String>,
}

/// Whether the room has our message yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Delivery {
    Sent,
    Pending,
    /// Refused or lost: show "Not sent" with Retry.
    Failed,
}

/// One message in a channel. `key` is stable while a pending message becomes the room's copy.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
#[allow(clippy::struct_excessive_bools)] // a row's flags, as the UI draws them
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
    pub pinned: bool,
    pub reply: Option<Reply>,
    pub image: Option<ImageVm>,
    pub poll: Option<PollVm>,
    /// Emoji in the order the room keeps them.
    pub reactions: Vec<ReactionVm>,
    /// A forward says who wrote it first and where.
    pub fwd: Option<Fwd>,
    /// It @mentions us or @everyone (never our own, never a forward, which would ping the original's mentions again).
    pub mentions_me: bool,
    /// A file shared in chat: its card's data (the transfer itself is the data channel's).
    pub file: Option<FileVm>,
    /// A riff: its player's data (the bytes come from `url`).
    pub riff: Option<RiffVm>,
    /// A jam event the room said (#637): a small grey line, with no actions, never unread.
    pub system: bool,
}

/// A riff's player: its length and 100 peaks, and where its audio downloads from.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RiffVm {
    pub blob: String,
    pub ext: String,
    /// Seconds.
    pub length: f64,
    pub peaks: Vec<f64>,
    pub url: String,
}

/// A file card's data, from the message's `📎 name (size)` line and `[file:id]` tag.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileVm {
    pub id: String,
    pub name: String,
    /// The size as the sender wrote it ("3.2 MB").
    pub size: String,
    /// Set when the room keeps the bytes, so anyone downloads them with the sender gone.
    pub stored: Option<FileRef>,
    /// Kept in the room's Google Drive (the Drive file's id): it downloads from there once its sender has left.
    pub drive: Option<String>,
    /// Where a stored or kept file downloads from the room (`jam/blob/<id>?key=`).
    pub url: Option<String>,
    /// Where our own file is `POSTed` to keep it in the room's Drive (its message's id; `jam/file/<id>?key=`).
    pub keep_url: Option<String>,
}

/// A picture's preview (a JPEG or GIF data URL) and its size, so the UI reserves room before it loads.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageVm {
    pub src: Arc<str>,
    pub w: Option<u32>,
    pub h: Option<u32>,
}

/// One reaction chip: who reacted (names, as the room keeps them) and whether we did.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReactionVm {
    pub emoji: String,
    pub who: Vec<String>,
    pub mine: bool,
}

/// A poll card. `ends` is when it closes, if it does (the UI compares it with its clock).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PollVm {
    pub question: String,
    pub options: Vec<PollOptionVm>,
    pub ends: Option<Ms>,
    /// The option we voted for.
    pub my_vote: Option<u32>,
    /// `ends` has passed: the card stops taking votes.
    pub closed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PollOptionVm {
    pub text: String,
    pub who: Vec<String>,
}

/// A text channel with its topic and messages, oldest first.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelVm {
    pub name: String,
    /// The name it had before an admin renamed it (#667): the app moves what it keeps under it (draft, bell, mute).
    pub was: Option<String>,
    pub topic: String,
    pub messages: Vec<MessageVm>,
    /// When we last read it (the newest time we or another device marked).
    pub read: Ms,
    /// Messages from others newer than `read`.
    pub unread: u32,
    /// Of those, the ones that @mention us.
    pub mentions: u32,
    /// Names typing here now, never ours.
    pub typing: Vec<String>,
    /// The channel's pins, as the room last listed them (ask with `Command::Pins`).
    pub pins: Vec<MessageVm>,
}

/// A direct-message conversation. Live only: the room stores nothing, and it ends with the session.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DmVm {
    pub with: MemberId,
    pub name: String,
    pub messages: Vec<MessageVm>,
    /// Messages from them since it was last read.
    pub unread: u32,
    /// They left the room: the box is off.
    pub gone: bool,
}

/// All text channels.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatVm {
    pub revision: u64,
    /// The room it's of, as [`PeopleVm::room`].
    pub room: Option<crate::RoomUrl>,
    pub channels: Vec<ChannelVm>,
    /// The open songs' chats (`jam:<id>`), apart from the room's channels.
    pub songs: Vec<ChannelVm>,
    /// Open conversations, in the order they began.
    pub dms: Vec<DmVm>,
    /// The last search and its answer.
    pub search: Option<SearchVm>,
    /// The GIF picker's last search and its answer (More GIFs adds to `results`).
    pub gifs: Option<GifsVm>,
    /// Link previews by URL, each asked for once per session.
    pub previews: BTreeMap<String, PreviewVm>,
    /// The room's own emoji (`:name:` and its picture), from the welcome and each change.
    pub emoji: Vec<pf_proto::Emoji>,
    /// The room's stickers (#623); `None` in a room that has none to offer. A picture is filled in once asked for
    /// (`Command::Sticker`).
    pub stickers: Option<Vec<StickerVm>>,
}
revised!(ChatVm);

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StickerVm {
    pub name: String,
    /// A PNG, GIF or WebP data URL.
    pub pic: Option<Arc<str>>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchVm {
    pub q: String,
    pub loading: bool,
    pub hits: Vec<SearchHit>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GifsVm {
    pub q: String,
    /// The Stickers tab's search.
    pub stickers: bool,
    pub loading: bool,
    pub results: Vec<GifResult>,
    /// Pass it back as `pos` for the next 50.
    pub next: Option<String>,
    pub error: Option<String>,
}

/// A link's card: asked, answered with none (stay a plain link), or a card.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PreviewVm {
    Loading,
    Unavailable,
    Card(LinkPreview),
}

/// A member of the room, from the roster.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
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
    pub pic: Option<Arc<str>>,
    /// Their name colour and font, and about me.
    pub profile: Option<Profile>,
    /// No signed identity, on a room server (listed under Guests). Always false on a host, which checks none.
    pub guest: bool,
    /// Your own mix of them (My ears), only for you.
    pub ears: Ears,
    /// One account is one person: its devices' labels ("Mac app", "Windows browser"), for the hover. Empty for a guest.
    pub devices: Vec<String>,
    /// Who they are (#551): `a:<account>` signed in, else `g:<per room>`; none from a server too old to say.
    pub who: Option<String>,
    /// Only their app is here, watching in the background (#542): every device of theirs in this room is.
    pub lite: bool,
}

/// A signed-in account that isn't here (worker only).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OfflineVm {
    pub who: String,
    pub name: String,
    pub pic: Option<Arc<str>>,
    pub seen: Ms,
}

/// Who is in the room.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PeopleVm {
    pub revision: u64,
    /// The room it's of: each view model reaches the app on its own, so one may still be the last room's.
    pub room: Option<crate::RoomUrl>,
    pub members: Vec<PersonVm>,
    /// Accounts seen before and not here now, last seen first, at most 100.
    pub offline: Vec<OfflineVm>,
    /// The voice another device of our account is in while this one is out (#1545). Our own row, one per account,
    /// shows that voice as anyone's does, so ask [`Self::my_voice`] whether *this* device is in a call.
    pub elsewhere: Option<String>,
    /// A friend's row to the device of theirs that is in voice, where that isn't the row's own: what the calls know
    /// (speaking, links, levels, cameras, shares) goes by the device. Ask [`Self::call_id`] and [`Self::caller`].
    pub calls: std::collections::BTreeMap<MemberId, MemberId>,
}
revised!(PeopleVm);

impl PeopleVm {
    /// The id the calls have for the friend whose row is `id`.
    #[must_use]
    pub fn call_id<'a>(&'a self, id: &'a MemberId) -> &'a MemberId {
        self.calls.get(id).unwrap_or(id)
    }

    /// The row of the friend the calls know as `id`.
    #[must_use]
    pub fn caller(&self, id: &MemberId) -> Option<&PersonVm> {
        self.members.iter().find(|m| self.call_id(&m.id) == id)
    }

    /// The voice this device is in, by the roster.
    #[must_use]
    pub fn my_voice(&self) -> Option<&str> {
        match &self.members.iter().find(|m| m.is_me)?.voice {
            pf_proto::Voice::In(c) if self.elsewhere.is_none() => Some(c),
            _ => None,
        }
    }
}

/// One-off things for the UI (a toast, a reset), not state.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "t", content = "c", rename_all = "camelCase")]
pub enum Event {
    /// The room refused something and said why.
    Notice(String),
    /// The room made us an admin, or told us its key: keep it.
    Key(String),
    /// We were taken out of voice: our account joined it on another device, or an admin disconnected us.
    Moved,
    /// A reconnect didn't get our id back (a new one): everything was cleared and rebuilt from the new welcome.
    SessionReset,
    /// The jam room's: an engine command, the layout to keep, a song we made opened.
    Jam(crate::jam::state::JamEvent),
    /// A board sound to play now (from us or a friend in our voice channel). Already skipped while we're out of voice
    /// or deafened, and when it's from someone muted for us; never shown in chat. The player still skips friends' sounds
    /// (`from` isn't `RoomVm.me`) while the "sounds from friends" switch (`soundBoard`) is off.
    Sound { from: MemberId, name: String, url: String },
    /// The invite link we asked for (`Command::InviteLink`): works once, for a week. A secret: never logged.
    InviteLink(String),
    /// No invite link, and why.
    InviteRefused(String),
    /// What this room says to our `Command::GiveAccess` or `Command::Invite` about `who`: done, or why not.
    InviteAnswer { who: String, error: Option<String> },
    /// Someone here gave us access to another room on this server (its name). The app must drop it from a room that isn't
    /// on our own room server: a hosted one can say anything.
    Invited { from: MemberId, room: String },
    /// Google's sign-in page for linking the room's Drive: open it in the system browser (Google refuses embedded ones).
    DriveSignIn(String),
    /// A friend rings us into their voice channel.
    Ring { from: MemberId, channel: String },
    /// A live message set off room effects (never history): at most 3, layered.
    Effects(Vec<crate::chat::beth::Effect>),
    /// An admin turned baby talk on or off just now (never the welcome): its fanfare.
    Babytalk(bool),
    /// A scheduled jam you're going to (or may) starts in 10 minutes: a chat notice and a notification.
    Reminder(crate::schedule::Reminder),
    /// Jam activity (someone started jamming, a new song or take, a note for you): the `Notifier` decides if it shows.
    JamAlert(crate::jam::alerts::JamAlert),
    /// The room gave a ticket for a chat file ([`Command::StoreFile`]): POST its bytes to `url`; the room then posts the
    /// message itself.
    FileTicket { id: String, url: String },
    /// The room won't store that file, and says why: it goes peer to peer instead.
    FileRefused { id: String, text: String },
}
