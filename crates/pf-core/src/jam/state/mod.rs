//! `JamState`: the jam room as the one Store holds it (ADR-025; jam-next.md §1.2). Edits are today's ops, shown at once
//! through the ported rules on `confirmed ⊕ pending`, sent one at a time (2–3 once the room echoes `req`), coalesced
//! while they wait, and rebased on every `jamSong`. The room stays the authority: a refusal drops the op with its words.
//! The queue is the store's, not the open song's: edits made before a close or a switch still go.
//!
//! It does no I/O: each call returns `Effects` (frames to send, events for the app), and `wake_at` says when it wants
//! `tick` again. The Store forwards them.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

use pf_proto::{JamListItem, MemberId};

use serde_json::Value;

use super::db::{DbError, JamDb};
use super::edit::Edit;
use super::engine::{EngineCmd, TrackPlan};
use super::files::Prefetch;

use super::news::News;
use super::pass::FileRef;
use super::rules::Lock;

use super::together::{Together, TogetherEvent};
use super::vm::{JamVm, Layout};

mod transfer;

mod commands;
mod edits;
mod ids;
mod incoming;
mod live;
mod room;
mod show;
pub use commands::{JamCmd, SAVING};
use edits::{forget, frame_of, same_change};
pub use ids::{GONE, Renumber, renumber};
pub use incoming::is_refusal;

/// The room's edit ration (rules.ts `LIMITS.jamEdit`): 20 per 10 s, every jam frame but `open` and uploads. Counted
/// over 11 s: a frame's transit can differ from the one 20 before it by that much.
const RATION: usize = 20;
const RATION_MS: u64 = 11_000;
/// The room's words when the ration is spent anyway (another app behind the same address): the op waits and goes again.
const SLOW: &str = "Slow down: too many jam changes at once.";
/// The first wait after a "Slow down", doubling up to `RATION_MS`.
const SLOW_MS: u64 = 1_000;
/// Ops in flight at once: 1 until the room echoes `req` (an older room's acks are only "a song from me came").
const PIPELINE: usize = 3;
/// A batch's most ops (the room's).
const BATCH_MAX: usize = 16;
const UNDO_MAX: usize = 100;
/// Fields a queued `clip` (or `track`, `edit`) op may take over from the one queued before it: plain values, where the
/// later wins.
const COALESCE: [&str; 13] = [
    "start", "in", "length", "gain", "fadeIn", "fadeOut", "pan", "mute", "stereo", "color", "name", "bpm", "beats",
];

/// What the app does for the jam room.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub enum JamEvent {
    Engine(EngineCmd),
    /// MIDI regions of ours to bounce with the built-in synth (new or changed): render each, then `JamCmd::Bounce`.
    Bounce(Vec<super::pass::BounceJob>),
    /// Keep this for the user (`JamCmd::Init` gives it back).
    Layout(Layout),
    /// A song we made was opened.
    Opened(String),
    /// The click or play for everyone.
    Together(TogetherEvent),
    /// POST `size` bytes of `path` to `url` (the room's `jam/<ticket>`; with `drive`: PUT them to that Drive session
    /// instead), then say `JamCmd::Uploaded`.
    Upload {
        out: i64,
        ticket: String,
        drive: Option<String>,
        path: PathBuf,
        size: u64,
        url: String,
    },
    /// GET `url` (the room's `jam/blob/<blob>?key=<jam key>`) into `part`, rename it to `to`, then say
    /// `JamCmd::Fetched`.
    Fetch {
        file: FileRef,
        part: PathBuf,
        to: PathBuf,
        url: String,
    },
}

/// What a call asks the Store to do.
#[derive(Debug, Default, PartialEq)]
pub struct Effects {
    pub send: Vec<Value>,
    pub events: Vec<JamEvent>,
}

#[derive(Debug, Clone)]
struct Pending {
    /// The song it edits: it goes even once another is open.
    song: String,
    /// The frame without `t`, `song` and `req`.
    msg: Value,
    req: u32,
    sent: bool,
    /// The ids it makes: a guess until the room answers (`ids`), so ops naming them wait.
    makes: Range<u64>,
}

/// One undo step: its edits, and the ops it queued (an unsent one is cancelled locally on undo).
#[derive(Debug, Clone)]
struct Step {
    edits: Vec<Edit>,
    reqs: Vec<u32>,
}

#[derive(Debug, Default)]
struct Open {
    id: String,
    /// The room's song as it last came (with its `mine`).
    confirmed: Option<Value>,
    /// `confirmed` with the pending ops applied.
    shown: Option<Arc<Value>>,
    /// Ids my pending ops made (a split's new part, a note): mine before the room's `mine` says so.
    made: Vec<Value>,
    /// Something `shown` or the plan depends on changed: `reshow` runs again only then.
    dirty: bool,
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// MIDI regions whose ids are guesses, to bounce once the room has them.
    unbounced: BTreeSet<u64>,
    /// How my guessed ids moved, newest last, numbered (`JamState::move_seq`).
    moves: Vec<(u64, Renumber)>,
    /// Which opening this is, of all this run's.
    since: u64,
    /// The song as you last closed it (what's new is against it).
    seen: Option<Value>,
    news: News,
    /// What the engine has.
    plan: Option<Vec<TrackPlan>>,
    /// Mix: the regions you flipped to Dry (only you hear them so), each playing its dry copy where this computer has it.
    dry: Vec<Value>,
    /// `confirmed` came from the room since we (re)joined; else it's this device's copy and edits wait.
    fresh: bool,
}

/// The jam db (a connection has no Debug).
#[derive(Default)]
struct Db(Option<JamDb>);

impl std::fmt::Debug for Db {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_some() { "Db(open)" } else { "Db(none)" })
    }
}

#[allow(clippy::struct_excessive_bools)] // separate facts: admin, online, the echo, a take's mute
#[derive(Debug, Default)]
pub struct JamState {
    me: Option<MemberId>,
    name: String,
    admin: bool,
    online: bool,
    list: Vec<JamListItem>,
    open: Option<Open>,
    locks: Vec<Lock>,
    req: u32,
    /// The room echoes `req`: exact acks, a few ops in flight, and batches.
    req_ok: bool,
    /// Edits on their way, every song's, in order.
    pending: VecDeque<Pending>,
    /// The room's latest of each song closed with ops waiting: an older room's song is told from their answer by it.
    left: BTreeMap<String, Value>,
    /// The last of `Open::moves`' numbers, and how many ids came to nothing (`ids`).
    move_seq: u64,
    gone: u64,
    /// When each counted jam frame went, for the ration.
    sent_at: VecDeque<u64>,
    /// The room said "Slow down" anyway: nothing goes before this, and how many times in a row.
    slow_until: u64,
    slow_n: u32,
    /// The cache's bytes as this device counts them, and its cap (`files::DEFAULT_CAP` unless set).
    cache_bytes: u64,
    cache_cap: u64,
    /// `reshow` runs, for the test that it runs only when something changed.
    #[cfg(test)]
    reshows: u32,
    status: Option<String>,
    layout: Layout,
    vm: JamVm,
    /// The room's address: the db's key.
    room: String,
    /// This member's jam key, which the room's downloads ask for (the welcome's `jamKey`).
    key: String,
    db: Db,
    /// The jam folder (native): the cache, the takes.
    dir: Option<PathBuf>,
    /// Songs kept on this device, and when each was changed as you last closed it.
    kept: BTreeMap<String, Option<f64>>,
    /// Blobs in the cache.
    have: BTreeSet<String>,
    prefetch: Prefetch,
    up: Option<transfer::Up>,
    /// Outbox entries the room won't take as they are, with its words.
    stuck: BTreeMap<i64, String>,
    /// Outbox entries refused again and again that still go again later, with the last words.
    trying: BTreeMap<i64, String>,
    /// Downloads that failed, by blob, with why (they wait for the user's Retry).
    fetch_failed: BTreeMap<String, String>,
    retry_at: Option<u64>,
    /// The uploads for this minute are spent: nothing of the outbox goes before this.
    out_hold: u64,
    /// Takes landed this run, by id: their blobs, for the pieces that join them (`Sidecar::join`).
    joined: BTreeMap<String, String>,
    /// The last uploads that landed: (`TransferVm::id`, blob).
    sent: Vec<(String, String)>,
    /// Takes being moved to the room's Google Drive.
    moving: Option<transfer::Moving>,
    /// The room has a Google Drive linked (the Move button needs one).
    drive_linked: bool,
    /// The takes our record lock was asked for, to ask again after a reconnect.
    takes: u32,
    /// We let our lock go and no roster has shown it gone yet: an `unlock` sent offline, or into a dead socket, is
    /// sent again at the next welcome (the room carries an old lock over a quick reconnect by itself).
    unlock_owed: bool,
    /// The record lock we asked for (song, tracks) and haven't let go: asked again after every reconnect.
    asked: Option<(Value, Vec<Value>)>,
    /// The song of our take, from the lock's grant until our own `Unlock`. The roster doesn't end it: a reconnect drops
    /// the lock for a moment (or for good, when someone else took it) while the take still records.
    take: Option<String>,
    /// The room clock, the click and the play for everyone.
    together: Together,
    /// The voice channel we're in (`jam:<id>` for a song's), and the room's names by member id.
    voice: Option<String>,
    names: BTreeMap<u64, String>,
    /// What others are dragging in the open song (#697), by member id: until when it's drawn, and where.
    drags: BTreeMap<u64, (u64, Vec<pf_proto::JamDragAt>)>,
    /// The tempo and meter our running click last followed the song to (a song's jam voice).
    followed: Option<(f64, u32)>,
    /// Who is in each song's jam voice (`jam:<song id>`), by song id.
    voices: BTreeMap<String, Vec<String>>,
    /// A take of ours muted us in voice (the store's `rec_mute`): the song says so.
    rec_muted: bool,
}

impl JamState {
    pub fn vm(&self) -> &JamVm {
        &self.vm
    }

    /// When `tick` is next wanted (ms on the Store's clock): the ration's window opening again, a "Slow down" waited
    /// out, an upload's retry.
    pub fn wake_at(&self) -> Option<u64> {
        let waiting = self.online && self.pending.iter().any(|p| !p.sent);
        let ration =
            (waiting && self.sent_at.len() >= RATION).then(|| self.sent_at.front().map_or(0, |t| t + RATION_MS));
        let slow = (waiting && self.slow_until > 0).then_some(self.slow_until);
        let retry = self.retry_at.filter(|_| self.online && self.up.is_none());
        let sync = self
            .together
            .resync_at()
            .filter(|_| self.online && self.voice.is_some());
        let drag = self.drags.values().map(|d| d.0).min();
        ration
            .into_iter()
            .chain(slow)
            .chain(retry)
            .chain(sync)
            .chain(drag)
            .min()
    }

    /// The song a take of ours is under way on.
    pub fn my_take(&self) -> Option<String> {
        self.take.clone().or_else(|| self.held())
    }

    /// The song our record lock is on in the room.
    fn held(&self) -> Option<String> {
        let me = self.me.as_ref().and_then(|m| serde_json::to_value(m).ok())?;
        let l = self.locks.iter().find(|l| l.id == me)?;
        Some(l.song.as_str().map_or_else(|| l.song.to_string(), str::to_owned))
    }

    /// Whether a take of ours muted us in voice (shown in the song).
    pub fn set_rec_muted(&mut self, on: bool) {
        if self.rec_muted != on {
            self.rec_muted = on;
            self.paint();
        }
    }

    /// The cache's cap in bytes (`files::DEFAULT_CAP` unless set: tests set a small one).
    pub fn set_cache_cap(&mut self, bytes: u64) {
        self.cache_cap = bytes;
    }

    /// Something `shown` or the plan depend on changed.
    fn touch(&mut self) {
        if let Some(o) = &mut self.open {
            o.dirty = true;
        }
    }

    pub fn tick(&mut self, now: u64) -> Effects {
        let mut fx = Effects::default();
        if self.online && self.voice.is_some() && self.together.resync_at().is_some_and(|t| t <= now) {
            fx.send.push(self.together.start_round(now));
        }
        self.drags.retain(|_, d| d.0 > now);
        self.pump(now, &mut fx);
        self.pump_out(now, &mut fx);
        self.paint();
        fx
    }

    /// Our running click, for the room to carry on after a reconnect.
    pub fn click_back(&self, now: u64) -> Option<pf_proto::ClickState> {
        self.together.click_back(now)
    }

    /// Whether the room's Google Drive is linked.
    pub fn set_drive_linked(&mut self, on: bool) {
        self.drive_linked = on;
    }

    /// This member's jam key from the welcome, for the room's downloads.
    pub fn set_key(&mut self, key: Option<String>) {
        self.key = key.unwrap_or_default();
    }

    /// Where a room blob (a riff in chat) is downloaded: `jam/blob/<blob>?key=<jam key>`.
    pub fn blob_url(&self, blob: &str) -> String {
        self.http(&format!(
            "jam/blob/{}?key={}",
            transfer::esc(blob),
            transfer::esc(&self.key)
        ))
    }

    /// Where a chat file's bytes (or a kept file's) are `POSTed`: `jam/<ticket>`.
    pub fn ticket_url(&self, ticket: &str) -> String {
        self.http(&format!("jam/{}", transfer::esc(ticket)))
    }

    /// Where our file is `POSTed` to keep it in the room's Drive: `jam/file/<message id>?key=<jam key>`.
    pub fn keep_url(&self, message: &str) -> String {
        self.http(&format!(
            "jam/file/{}?key={}",
            transfer::esc(message),
            transfer::esc(&self.key)
        ))
    }

    /// The room's HTTP address for `path`: `wss://h/room/x` → `https://h/room/x/<path>` (today's `httpBase`).
    pub(super) fn http(&self, path: &str) -> String {
        format!("{}/{path}", crate::http_url(&self.room))
    }

    /// A db call's result; a failure says so in the status line (the song still works from memory).
    fn db_ok<T>(&mut self, r: Option<Result<T, DbError>>) -> Option<T> {
        match r? {
            Ok(v) => Some(v),
            Err(e) => {
                self.status = Some(format!("This device's copy of the jam room failed: {e}"));
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The pending ops are applied again only when the song, the queue, the locks or the cache changed: not on every
    /// frame, tick or command (a big song's re-apply is the costly part).
    #[test]
    fn reshow_runs_only_when_something_changed() {
        let mut jam = JamState::default();
        jam.welcome(MemberId(1), "ann", "ws://room", Vec::new(), 0);
        jam.command(JamCmd::Open("s1".into()), 0);
        let song = json!({ "t": "jamSong", "song": { "id": "s1", "next": 5, "tracks": [{ "id": 1, "clips": [] }], "mine": [] } });
        jam.frame(&song.to_string(), 10);
        let after = jam.reshows;
        jam.tick(20);
        jam.frame(r#"{"t":"notice","text":"bob joined"}"#, 30);
        jam.roster(&[], 40);
        jam.command(JamCmd::Seen { clip: json!(1) }, 50);
        assert_eq!(jam.reshows, after, "nothing it depends on changed");
        jam.command(JamCmd::Op(json!({ "do": "track", "track": 1, "gain": 0.5 })), 60);
        assert_eq!(jam.reshows, after + 1, "a local op");
        jam.frame(&song.to_string(), 70);
        assert_eq!(jam.reshows, after + 2, "a jamSong");
    }

    /// A delete asked about one song never reaches another that has the same ids.
    #[test]
    fn an_op_naming_another_song_is_dropped() {
        let mut jam = JamState::default();
        jam.welcome(MemberId(1), "ann", "ws://room", Vec::new(), 0);
        jam.command(JamCmd::Open("s2".into()), 0);
        let song = json!({ "t": "jamSong", "song": { "id": "s2", "next": 5, "tracks": [{ "id": 3, "clips": [] }], "mine": [] } });
        jam.frame(&song.to_string(), 10);
        jam.command(JamCmd::Op(json!({ "do": "deltrack", "song": "s1", "track": 3 })), 20);
        assert!(jam.pending.is_empty());
        jam.command(JamCmd::Op(json!({ "do": "deltrack", "song": "s2", "track": 3 })), 30);
        assert_eq!(jam.pending.len(), 1);
    }

    /// Mix's Dry flips (#1134): a flip re-plans the song (its piece names its dry take); the same flips again don't.
    #[test]
    fn a_dry_flip_replans_once() {
        let mut jam = JamState::default();
        jam.welcome(MemberId(1), "ann", "ws://room", Vec::new(), 0);
        jam.command(JamCmd::Open("s1".into()), 0);
        let clip =
            json!({ "id": 7, "by": "ann", "start": 0, "length": 480, "in": 0, "blob": "b", "dry": { "key": "k" } });
        let song = json!({ "t": "jamSong", "song": { "id": "s1", "next": 9, "tracks": [{ "id": 1, "clips": [clip] }], "mine": [] } });
        jam.frame(&song.to_string(), 10);
        let after = jam.reshows;
        jam.command(JamCmd::Dry(vec![json!(7)]), 20);
        jam.command(JamCmd::Dry(vec![json!(7)]), 30);
        assert_eq!(jam.reshows, after + 1);
        let plan = jam.open.as_ref().and_then(|o| o.plan.clone()).unwrap();
        assert!(plan[0].pieces[0].id.contains("~k@"), "{:?}", plan[0].pieces);
    }
}
