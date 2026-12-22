//! `JamState`: the jam room as the one Store holds it (ADR-025; jam-next.md §1.2). Edits are today's ops, shown at once
//! through the ported rules on `confirmed ⊕ pending`, sent one at a time (2–3 once the room echoes `req`), coalesced
//! while they wait, and rebased on every `jamSong`. The room stays the authority: a refusal drops the op with its words.
//! The queue is the store's, not the open song's: edits made before a close or a switch still go.
//!
//! It does no I/O: each call returns `Effects` (frames to send, events for the app), and `wake_at` says when it wants
//! `tick` again. The Store forwards them.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;

use pf_proto::{JamListItem, Member, MemberId, Voice};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::db::{DbError, JamDb};
use super::edit::{Dir, Edit, EditKind, PartRef, Whole, clip_edit, copy_ref, edit_step, remap_part, step_sent};
use super::engine::{EngineCmd, TrackPlan, patch, plan};
use super::files::{Prefetch, cache_file, dry_file};
use super::js::{deep_eq, get, has, list, n, nan, same, str_of};
use super::news::{self, News};
use super::pass::{FileRef, Pass, files_of};
use super::rules::{Caps, Lock, Me, Opts, clips_of, error_of, jam_batch, jam_change, over_limits};
use super::storage::{self, Unused};
use super::take::Sidecar;
use super::together::{ClickVm, Got, PlayVm, Together, TogetherEvent, TogetherVm};
use super::vm::{JamVm, Layout, LockVm, SongRowVm, SongVm};

mod transfer;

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

/// How the room's refusals of a jam change begin (rules.ts jamChange and jamBatch, `LIMITS.jamEdit`, the worker's write
/// budget; each up to its first variable part). Before the room echoes `req`, only a notice saying one of these is an
/// op's refusal. `tests/jam_rules.rs` checks every refusal in the fixtures is one.
const REFUSALS: &[&str] = &[
    "A bar has 1 to 12 beats.",
    "A batch holds 1 to 16 changes.",
    "A bounce is FLAC or WAV.",
    "A comp has ",
    "A comp needs passes to pick from",
    "A fade is a whole number of samples.",
    "A file can be up to ",
    "A marker sits on a whole beat of the song.",
    "A note holds ",
    "A note is text up to ",
    "A region holds up to ",
    "A room holds ",
    "A song holds ",
    "A song needs a name.",
    "A song plays ",
    "A take can't play past the end of its recording.",
    "A take can't start before the song.",
    "A take folder holds ",
    "A track's EQ is ",
    "An instrument track takes MIDI, not a recording",
    "Audio goes on an audio track",
    "Bad tracks to record.",
    "Give both parts the same gain first.",
    "Link a Google Drive first",
    "MIDI goes on an instrument track.",
    "No such pass.",
    "Notes go on an instrument track.",
    "Only an admin can delete a track with someone else's takes.",
    "Only takes split from one recording",
    "Only whoever made the song (or an admin) can delete it.",
    "Only whoever recorded it (or an admin) can delete a take.",
    "Only whoever wrote it (or an admin) can change a note.",
    "Pick another take first.",
    "Slow down: too many jam changes at once.",
    "Slow down: too many uploads this minute.",
    "Slow down: your connection has saved a lot in this room today.",
    "Song notes are text up to ",
    "Split inside the take.",
    "That bounce has no place on the timeline.",
    "That change can't go in a batch.",
    "That marker is gone.",
    "That note has no place on the timeline.",
    "That note is gone.",
    "That pass has nothing there.",
    "That region has no place on the timeline.",
    "That region is gone.",
    "That song is gone.",
    "That take has no place on the timeline.",
    "That take is gone",
    "That take is on the Drive already.",
    "That take's dry copy has a bad name.",
    "That track is gone.",
    "That track plays audio, not an instrument.",
    "The fades are longer than the take.",
    "The room is full (",
    "The room's Google Drive is full (",
    "The tempo goes from 30 to 300 BPM.",
    "The tracks changed meanwhile: try again.",
    "These parts have different takes in their folders",
    "This song's notes are full",
    "Unknown color.",
    "Unknown jam change.",
    "Unknown note change.",
    "Unknown sound.",
    "WAV, AIFF, FLAC, Ogg or MP3 only.",
    "You have ",
];

/// The room's words refusing a jam change (a record lock's: "<name> is recording …: wait for the take.").
pub fn is_refusal(text: &str) -> bool {
    REFUSALS.iter().any(|r| text.starts_with(r))
        || (text.contains(" is recording") && text.ends_with("wait for the take."))
}

/// What the UI asks of the jam room.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum JamCmd {
    /// Where the jam room keeps its files (`None`: nothing on disk, as on the web), and the layout the app kept.
    Init {
        dir: Option<PathBuf>,
        layout: Layout,
    },
    Open(String),
    Close,
    New {
        name: Option<String>,
        bpm: Option<f64>,
        beats: Option<u32>,
    },
    Dup(String),
    /// A copy of a track of the open song (#667), made by the room: not undoable, delete it instead.
    DupTrack(Value),
    Delete(String),
    /// One edit on the open song: today's op without `t` and `song` (`{do:'clip', track, clip, start}`).
    Op(Value),
    /// Several, all or none (one batch where the room has it).
    Ops(Vec<Value>),
    Undo,
    Redo,
    /// The record lock: always with its tracks (none: only new ones), and the takes it records.
    Lock {
        tracks: Vec<Value>,
        takes: u32,
    },
    Unlock,
    Layout(Layout),
    /// "Free up space": delete the ticked takes, as one change.
    FreeUp(Vec<Unused>),
    /// A region with a news tag was played over or selected: its tag goes.
    Seen {
        clip: Value,
    },
    /// A take is armed: its sidecar is its truth from now on (jam-next.md §2.1).
    TakeArmed(Sidecar),
    /// The engine closed a take's file with these passes: it goes to the outbox.
    TakeDone {
        id: String,
        passes: Vec<Pass>,
    },
    /// The app's upload of an outbox entry ended: the blob (or the Drive file's id), or the room's or network's words.
    Uploaded {
        out: i64,
        result: Result<String, String>,
    },
    /// A download failed, with the words for why (a stalled one says so): it isn't tried again by itself, the user's
    /// Retry (`RetryFetch`) does.
    FetchFailed {
        blob: String,
        why: String,
    },
    /// Download again a file that failed.
    RetryFetch(String),
    /// A download ended.
    Fetched {
        blob: String,
        ok: bool,
    },
    /// A file onto the open song (a new track named `name`, or onto `track`), `length` samples at `start`: it goes up
    /// through the outbox (offline too), and into the cache once it lands. The app has checked it's audio. `song`: the
    /// one it was for; not added if another is open by now.
    Import {
        song: String,
        path: PathBuf,
        ext: String,
        name: String,
        start: f64,
        length: f64,
        track: Option<Value>,
    },
    /// A MIDI region's bounce, rendered into `path` (WAV): it goes up through the outbox and replaces the region's
    /// sound once it lands. `end` is the file's length in samples, its synth tail past the region's end.
    Bounce {
        path: PathBuf,
        job: super::pass::BounceJob,
        tail: f64,
        end: f64,
    },
    /// Rebounce (#1134): a region's sound through its track's rack, rendered into `path` (WAV), goes up as a new take
    /// in the region's folder (`into`), at `start` for `length` samples.
    Rebounce {
        /// The song it was rendered for: dropped if another is open now.
        song: String,
        path: PathBuf,
        track: Value,
        into: Value,
        start: f64,
        length: f64,
        /// The dry take it played: the new take names it (its `dry`), so the old sound stays one click away.
        dry: Option<String>,
    },
    /// Mix's Wet/Dry flips and Re-amp: the open song's regions that play their dry copy (empty: all Wet).
    Dry(Vec<Value>),
    /// Move N takes to Google Drive (the room has one linked): the open song's files in the room's own storage, one at a
    /// time through the outbox, skipping takes on someone else's locked track.
    MoveToDrive,
    /// Stop moving after the file under way.
    CancelMove,
    /// A take the room won't take (its song is gone, over a cap): its file and row go, once the user saved it or chose
    /// Discard. The id is its `TransferVm::id`.
    Discard(i64),
    /// Upload again a take the room refused (a Drive was linked since).
    Retry(i64),
    /// Click for everyone in the voice channel: `bpm` and `beats` (a song's jam voice follows the song's; none: the open
    /// song's).
    Click {
        bpm: Option<f64>,
        beats: Option<u32>,
    },
    /// Anyone stops the click.
    StopClick,
    /// Play the open song for everyone in the voice channel, from sample `from`, cycling `loop_` (bars from 0,
    /// `to` not in it) if set.
    PlayEveryone {
        from: f64,
        loop_: Option<(f64, f64)>,
    },
    /// Anyone stops the play.
    StopPlay,
    /// Join the play the room has (the song is open here).
    JoinPlay,
    /// The song stops for us alone (Plays for Just me, the song closed): the others play on.
    LeavePlay,
    /// The call is deafened (or not): the click for everyone is silent while it is.
    Deafened(bool),
}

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
    /// Splits sent by undo/redo whose new part's id the room gives.
    parts: Vec<PartRef>,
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
    /// Each outbox entry's last ticket and Drive session: a retry sends with them again, so an upload whose answer
    /// was lost lands once (the room answers a used ticket's blob; Google says how much a session has).
    // shortcut: in memory, so a crash in that moment asks a new ticket; keep it in the outbox row if that shows up
    resume: BTreeMap<i64, (String, Option<String>)>,
    /// Outbox entries the room won't take as they are, with its words.
    stuck: BTreeMap<i64, String>,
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
    /// The tempo and meter our running click last followed the song to (a song's jam voice).
    followed: Option<(f64, u32)>,
    /// Who is in each song's jam voice (`jam:<song id>`), by song id.
    voices: BTreeMap<String, Vec<String>>,
    /// A take of ours muted us in voice (the store's `rec_mute`): the song says so.
    rec_muted: bool,
}

#[derive(Deserialize)]
struct Head<'a> {
    #[serde(borrow)]
    t: &'a str,
}

fn frame_of(msg: &Value, song: &str, req: u32) -> Value {
    let mut f = Map::new();
    f.insert("t".into(), json!("jam"));
    if let Some(o) = msg.as_object() {
        f.extend(o.clone());
    }
    f.insert("song".into(), json!(song));
    f.insert("req".into(), json!(req));
    Value::Object(f)
}

fn op_of(msg: &Value) -> &str {
    str_of(msg, "do").unwrap_or("")
}

/// The later queued op replaces the earlier: the same target and the same plain fields (a `clip` with `start` alone is
/// a move, with `in`/`length` a window edit: merged, one would mean the other).
fn coalesces(a: &Value, b: &Value) -> bool {
    let (Some(a), Some(b)) = (a.as_object(), b.as_object()) else {
        return false;
    };
    let target = ["do", "track", "clip", "marker"];
    let fields = |o: &Map<String, Value>| -> Vec<String> {
        o.keys().filter(|k| !target.contains(&k.as_str())).cloned().collect()
    };
    let (fa, fb) = (fields(a), fields(b));
    matches!(a.get("do").and_then(Value::as_str), Some("clip" | "track" | "edit"))
        && target.iter().all(|k| a.get(*k) == b.get(*k))
        && fa.iter().chain(&fb).all(|k| COALESCE.contains(&k.as_str()))
        && fa.len() == fb.len()
        && fa.iter().all(|k| fb.contains(k))
}

/// The same song but for what the room's clock and the member decide (times, `mine`): an older room's ack of my op is
/// the op's own change, not just any song from me (my take landing is one too).
fn same_change(a: &Value, b: &Value) -> bool {
    fn strip(v: &Value) -> Value {
        match v {
            Value::Object(o) => Value::Object(
                o.iter()
                    .filter(|(k, _)| !matches!(k.as_str(), "ts" | "changed" | "since" | "mine"))
                    .map(|(k, v)| (k.clone(), strip(v)))
                    .collect(),
            ),
            Value::Array(a) => Value::Array(a.iter().map(strip).collect()),
            v => v.clone(),
        }
    }
    deep_eq(&strip(a), &strip(b))
}

/// What a song's `mine` lists (rules.ts jamSongFor): the song, its tracks, clips and notes by id, take folders' takes by
/// file.
fn own_ids(song: &Value) -> impl Iterator<Item = &Value> {
    let lanes = clips_of(song)
        .flat_map(|c| list(c, "lanes"))
        .filter_map(|l| get(l, "blob"));
    let ids = std::iter::once(song)
        .chain(list(song, "tracks"))
        .chain(clips_of(song))
        .chain(list(song, "comments"))
        .filter_map(|x| get(x, "id"));
    ids.chain(lanes)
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
        ration.into_iter().chain(slow).chain(retry).chain(sync).min()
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
        self.pump(now, &mut fx);
        self.pump_out(now, &mut fx);
        self.paint();
        fx
    }

    // ---- the room ----

    /// A welcome (a first join or a reconnect): who we are, the list, and the open song again.
    pub fn welcome(&mut self, me: MemberId, name: &str, room: &str, jams: Vec<JamListItem>, now: u64) -> Effects {
        let mut fx = Effects::default();
        if self.room != room {
            room.clone_into(&mut self.room);
            self.moving = None; // its rows are the old room's
            self.load_kept();
            self.evict_cache();
        }
        // an upload asked for before the drop: its answer is lost, so it's asked again
        self.up = None;
        self.me = Some(me);
        name.clone_into(&mut self.name);
        self.list = jams;
        self.online = true;
        // an op sent before the drop may or may not have landed: the song that comes says which; never sent twice. The
        // unsent ones, every song's, go now.
        let lost = self.pending.iter().filter(|p| p.sent).count();
        self.pending.retain(|p| !p.sent);
        if lost > 0 {
            self.status = Some("Reconnected: check your last edit.".into());
        }
        if let Some(o) = &mut self.open {
            o.fresh = false;
            o.dirty = true;
            fx.send.push(json!({ "t": "jam", "do": "open", "song": o.id }));
        }
        // a take under way: the room may have forgotten its record lock, so it's asked for again; one that ended
        // meanwhile is let go
        let ours = serde_json::to_value(&self.me).unwrap_or_default();
        if self.unlock_owed {
            self.locks.retain(|l| l.id != ours);
            self.direct(json!({ "t": "jam", "do": "unlock" }), now, &mut fx);
        } else if let Some((song, tracks)) = self.asked.clone() {
            // under whatever member id we have now
            let m = json!({ "t": "jam", "do": "lock", "song": song, "tracks": tracks, "takes": self.takes.max(1) });
            self.direct(m, now, &mut fx);
        }
        fx.send.push(self.together.start_round(now));
        self.refresh(now, &mut fx);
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
        let base = self
            .room
            .strip_prefix("ws")
            .map_or_else(|| self.room.clone(), |r| format!("http{r}"));
        format!("{base}/{path}")
    }

    /// The socket closed: the open song stays, read-only.
    pub fn offline(&mut self) {
        self.online = false;
        self.paint();
    }

    /// Left the room: nothing carries over.
    pub fn reset(&mut self) {
        let (db, dir, have) = (
            std::mem::take(&mut self.db),
            self.dir.take(),
            std::mem::take(&mut self.have),
        );
        *self = Self {
            layout: self.layout.clone(),
            db,
            dir,
            have,
            ..Self::default()
        };
        self.paint();
    }

    pub fn list(&mut self, jams: Vec<JamListItem>) {
        self.list = jams;
        self.paint();
    }

    /// The roster: whose record locks hold what, and whether we're an admin.
    pub fn roster(&mut self, members: &[Member], now: u64) -> Effects {
        let locks: Vec<Lock> = members
            .iter()
            .filter_map(|m| {
                Some(Lock {
                    id: serde_json::to_value(&m.id).ok()?,
                    name: m.name.clone(),
                    song: serde_json::to_value(m.rec.as_ref()?).ok()?,
                    tracks: m
                        .rec_tracks
                        .as_ref()
                        .and_then(|t| serde_json::to_value(t).ok()?.as_array().cloned()),
                    takes: 0.0,
                })
            })
            .collect();
        let admin = members.iter().any(|m| Some(&m.id) == self.me.as_ref() && m.admin);
        if locks != self.locks || admin != self.admin {
            self.touch();
        }
        let me = self.me.as_ref().and_then(|m| serde_json::to_value(m).ok());
        if self.online && !locks.iter().any(|l| Some(&l.id) == me.as_ref()) {
            self.unlock_owed = false;
        }
        self.locks = locks;
        if self.asked.is_some()
            && let Some(song) = self.held()
        {
            self.take = Some(song);
        }
        self.admin = admin;
        let mut fx = Effects::default();
        self.names = members.iter().map(|m| (u64::from(m.id.0), m.name.clone())).collect();
        let mut voices: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for m in members {
            if let Voice::In(c) = &m.voice
                && let Some(id) = c.strip_prefix("jam:")
            {
                voices.entry(id.to_owned()).or_default().push(m.name.clone());
            }
        }
        if voices != self.voices {
            self.voices = voices;
            self.touch();
        }
        let voice = members
            .iter()
            .find(|m| Some(&m.id) == self.me.as_ref())
            .and_then(|m| match &m.voice {
                Voice::In(c) => Some(c.clone()),
                Voice::Out => None,
            });
        // the room put us elsewhere (another device took the voice, a refused move): as if we asked
        self.set_voice(voice, now, &mut fx);
        self.refresh(now, &mut fx);
        fx
    }

    /// We asked for `voice` (another channel, or out). What plays in the old channel ends now, as today's `voiceChanged`:
    /// the room's answer hands over the new channel's click and play before the roster that shows us there (#1171), so
    /// waiting for the roster would drop them.
    pub fn voice_asked(&mut self, voice: Option<String>, now: u64) -> Effects {
        let mut fx = Effects::default();
        self.set_voice(voice, now, &mut fx);
        self.refresh(now, &mut fx);
        fx
    }

    /// Into `voice`: another channel is another click and play.
    fn set_voice(&mut self, voice: Option<String>, now: u64, fx: &mut Effects) {
        if voice == self.voice {
            return;
        }
        self.voice = voice;
        fx.events
            .extend(self.together.left_voice().into_iter().map(JamEvent::Together));
        if self.voice.is_some() && self.together.stale(now) {
            fx.send.push(self.together.start_round(now));
        }
    }

    /// A frame from the room; jam ones are ours (`jamSong`, a `notice` answering our `req`). Others: nothing.
    pub fn frame(&mut self, text: &str, now: u64) -> Effects {
        let mut fx = Effects::default();
        let Ok(head) = serde_json::from_str::<Head>(text) else {
            return fx;
        };
        if matches!(head.t, "time" | "click" | "play") {
            self.together_frame(head.t, text, now, &mut fx);
            self.paint();
            return fx;
        }
        if !matches!(head.t, "jamSong" | "notice" | "jamTicket") {
            return fx;
        }
        let Ok(v) = serde_json::from_str::<Value>(text) else {
            return fx;
        };
        let req = get(&v, "req")
            .and_then(Value::as_u64)
            .and_then(|r| u32::try_from(r).ok());
        // the room refuses an edit with a req as a ticket when the address's write budget is spent
        let edit = req.is_some_and(|r| self.pending.iter().any(|p| p.req == r));
        if head.t == "jamTicket" && edit {
            let e = str_of(&v, "error")
                .unwrap_or("The room refused that change.")
                .to_owned();
            self.refused(req, &e, now, &mut fx);
        } else if head.t == "jamTicket" {
            self.ticket(&v, req, now, &mut fx);
        } else if head.t == "notice" {
            self.refused(req, str_of(&v, "text").unwrap_or(""), now, &mut fx);
        } else {
            self.song(&v, req, now, &mut fx);
        }
        fx
    }

    fn mine_from(&self, from: Option<&Value>) -> bool {
        let me = self.me.as_ref().and_then(|m| serde_json::to_value(m).ok());
        from.is_some() && same(from, me.as_ref())
    }

    fn song(&mut self, v: &Value, req: Option<u32>, now: u64, fx: &mut Effects) {
        let Some(song) = get(v, "song") else { return };
        let id = str_of(song, "id").unwrap_or("").to_owned();
        let from_me = self.mine_from(get(v, "from"));
        if req.is_some() {
            self.req_ok = true;
        }
        // the ack, whichever song is open: exact by req; from an older room, a song from us that is my op's own change
        let acked = match req {
            Some(r) => self.pending.iter().position(|p| p.req == r),
            None if from_me && !self.req_ok => self
                .pending
                .iter()
                .position(|p| p.sent && p.song == id)
                .filter(|&i| self.own_change(&self.pending[i], song, now)),
            None => None,
        };
        if let Some(i) = acked {
            self.pending.remove(i);
            self.slow_n = 0;
            self.touch();
        }
        if get(v, "created") == Some(&Value::Bool(true)) && from_me {
            // ours: the app that made it opens it, as today
            self.open_song(&id, fx);
            fx.events.push(JamEvent::Opened(id.clone()));
        }
        if get(song, "deleted") == Some(&Value::Bool(true)) {
            self.pending.retain(|p| p.song != id);
            if self.open.as_ref().is_some_and(|o| o.id == id) {
                let r = self.db.0.as_ref().map(|d| d.drop_song(&self.room, &id));
                self.db_ok(r);
                self.kept.remove(&id);
                self.open = None;
                self.status = Some("This song was deleted.".into());
            }
            self.refresh(now, fx);
            return;
        }
        if self.open.as_ref().is_none_or(|o| o.id != id) {
            self.refresh(now, fx);
            return;
        }
        // a relayed song can be anything: one no room allows isn't taken (it would freeze the app)
        if let Some(e) = over_limits(song) {
            self.status = Some(e);
            self.refresh(now, fx);
            return;
        }
        let Some(o) = self.open.as_mut().filter(|o| o.id == id) else {
            return;
        };
        o.dirty = true;
        let first = !o.fresh;
        o.fresh = true;
        o.confirmed = Some(song.clone());
        if first {
            o.news = news::diff(o.seen.as_ref(), song);
            if let Some(line) = o.news.removed_line() {
                self.status = Some(line);
            }
        }
        let mut stacks: Vec<&mut Vec<Edit>> = o
            .undo
            .iter_mut()
            .chain(o.redo.iter_mut())
            .map(|s| &mut s.edits)
            .collect();
        o.parts.retain(|r| !remap_part(song, r, &mut stacks));
        let r = self
            .db
            .0
            .as_ref()
            .map(|d| d.put_song(&self.room, &id, &song.to_string()));
        if self.db_ok(r).is_some() {
            self.kept.entry(id).or_insert(None);
        }
        self.refresh(now, fx);
    }

    /// An older room's song from me is the in-flight op's ack only if it is that op's change on the song we had (a song
    /// we don't hold: taken as it, today's assumption).
    fn own_change(&self, p: &Pending, song: &Value, now: u64) -> bool {
        let Some(had) = self
            .open
            .as_ref()
            .filter(|o| o.id == p.song)
            .and_then(|o| o.confirmed.as_ref())
        else {
            return true;
        };
        let made = self.open.as_ref().map_or(&[][..], |o| o.made.as_slice());
        self.apply(had, &p.msg, now, made)
            .is_ok_and(|want| same_change(&want, song))
    }

    fn refused(&mut self, req: Option<u32>, text: &str, now: u64, fx: &mut Effects) {
        // an older room's refusal carries no req: a notice in the room's refusal words while an op is in flight is its
        let i = match req {
            Some(r) => self.pending.iter().position(|p| p.req == r),
            None if !self.req_ok && is_refusal(text) => self.pending.iter().position(|p| p.sent),
            None => None,
        };
        match i {
            // the ration spent anyway (another app at the same address): the op waits and goes again
            Some(i) if text == SLOW => {
                if let Some(p) = self.pending.get_mut(i) {
                    p.sent = false;
                }
                self.slow_until = now + (SLOW_MS << self.slow_n.min(4)).min(RATION_MS);
                self.slow_n += 1;
            }
            Some(i) => {
                if let Some(p) = self.pending.remove(i)
                    && let Some(o) = self.open.as_mut().filter(|o| o.id == p.song)
                {
                    forget(o, p.req);
                }
                self.status = Some(text.to_owned());
                self.touch();
            }
            // our req on something not queued (a lock, a new song): its words
            None if req.is_some_and(|r| r > 0 && r <= self.req) => self.status = Some(text.to_owned()),
            None => return,
        }
        self.refresh(now, fx);
    }

    // ---- commands ----

    #[allow(clippy::too_many_lines)] // one arm a command
    pub fn command(&mut self, c: JamCmd, now: u64) -> Effects {
        let mut fx = Effects::default();
        match c {
            JamCmd::Init { dir, layout } => {
                self.layout = layout;
                self.init(dir, now);
            }
            JamCmd::Open(id) => self.open_song(&id, &mut fx),
            JamCmd::Close => self.close(now),
            JamCmd::New { name, bpm, beats } => {
                let m = json!({ "t": "jam", "do": "new", "name": name, "bpm": bpm, "beats": beats });
                self.direct(m, now, &mut fx);
            }
            JamCmd::Dup(song) => self.direct(json!({ "t": "jam", "do": "dupsong", "song": song }), now, &mut fx),
            JamCmd::DupTrack(track) => {
                if let Some(song) = self.open.as_ref().map(|o| o.id.clone()) {
                    self.direct(
                        json!({ "t": "jam", "do": "duptrack", "song": song, "track": track }),
                        now,
                        &mut fx,
                    );
                }
            }
            JamCmd::Delete(song) => self.direct(json!({ "t": "jam", "do": "delsong", "song": song }), now, &mut fx),
            JamCmd::Op(op) => self.edit(&[op], now),
            JamCmd::Ops(ops) => self.edit(&ops, now),
            JamCmd::FreeUp(picked) => self.edit(&storage::delete_ops(&picked), now),
            JamCmd::Undo => self.step(Dir::Undo, now),
            JamCmd::Redo => self.step(Dir::Redo, now),
            JamCmd::Lock { tracks, takes } => {
                self.takes = takes;
                // no take, no lock: the song would roll with nothing recording it
                if let Some(o) = self.open.as_ref().filter(|_| takes > 0) {
                    self.unlock_owed = false;
                    self.asked = Some((o.id.clone().into(), tracks.clone()));
                    let m = json!({ "t": "jam", "do": "lock", "song": o.id, "tracks": tracks, "takes": takes });
                    self.direct(m, now, &mut fx);
                }
            }
            JamCmd::Unlock => {
                // ours is let go here at once: the room may not hear of it until we are back
                let me = self.me.as_ref().and_then(|m| serde_json::to_value(m).ok());
                self.locks.retain(|l| Some(&l.id) != me.as_ref());
                self.unlock_owed = true;
                self.asked = None;
                self.take = None;
                self.touch();
                // offline, `welcome` sends it: nothing to say over what the take said
                if self.online {
                    self.direct(json!({ "t": "jam", "do": "unlock" }), now, &mut fx);
                }
            }
            JamCmd::Layout(l) => {
                self.layout = l.clone();
                fx.events.push(JamEvent::Layout(l));
            }
            JamCmd::Seen { clip } => {
                if let Some(o) = &mut self.open {
                    o.news.changes.retain(|c| !same(Some(&c.clip), Some(&clip)));
                }
            }
            JamCmd::TakeArmed(s) => self.armed(s),
            JamCmd::TakeDone { id, passes } => self.take_done(&id, passes, now),
            JamCmd::Uploaded { out, result } => self.uploaded(out, result, now, &mut fx),
            JamCmd::Import {
                song,
                path,
                ext,
                name,
                start,
                length,
                track,
            } => {
                self.import(&song, &path, (&ext, &name), start, length, track);
            }
            JamCmd::Bounce { path, job, tail, end } => self.bounce(&path, &job, tail, end),
            JamCmd::FetchFailed { blob, why } => {
                self.prefetch.done(&blob);
                self.prefetch.failed.insert(blob.clone());
                self.fetch_failed.insert(blob, why);
                self.touch();
            }
            JamCmd::RetryFetch(blob) => {
                self.fetch_failed.remove(&blob);
                self.prefetch.failed.remove(&blob);
                if let Some(song) = self.open.as_ref().and_then(|o| o.confirmed.clone()) {
                    self.fetch(&song, &mut fx);
                }
                self.touch();
            }
            JamCmd::Fetched { blob, ok } => {
                if ok {
                    self.fetch_failed.remove(&blob);
                    self.prefetch.failed.remove(&blob);
                    self.cached(&blob);
                }
                self.touch();
                self.prefetch.done(&blob);
            }
            JamCmd::Rebounce {
                song,
                path,
                track,
                into,
                start,
                length,
                dry,
            } => self.rebounce(&song, &path, (&track, &into), (start, length), dry),
            JamCmd::Dry(clips) => self.set_dry(clips),
            JamCmd::MoveToDrive => self.move_to_drive(),
            JamCmd::CancelMove => self.cancel_move(),
            JamCmd::Discard(out) => self.discard(out),
            JamCmd::Retry(out) => {
                self.stuck.remove(&out);
            }
            JamCmd::Click { bpm, beats } => self.start_click(bpm, beats, now, &mut fx),
            JamCmd::StopClick => self.together_send(json!({ "t": "click" }), &mut fx),
            JamCmd::PlayEveryone { from, loop_ } => {
                let song = self.open.as_ref().map(|o| o.id.clone());
                match song {
                    Some(id) if self.voice.is_some() => {
                        let m = self.together.send_play(&id, from, loop_, now);
                        self.together_send(m, &mut fx);
                    }
                    _ => self.together.set_note(Some(
                        "Join a voice channel first: the song plays for everyone in it.".into(),
                    )),
                }
            }
            JamCmd::StopPlay => self.together_send(json!({ "t": "play" }), &mut fx),
            JamCmd::JoinPlay => {
                if let Some(e) = self.together.join(now) {
                    fx.events.push(JamEvent::Together(e));
                    self.engine_click(&mut fx);
                }
            }
            JamCmd::LeavePlay => {
                self.together.leave_play();
                self.engine_click(&mut fx);
            }
            JamCmd::Deafened(on) => {
                if self.together.set_deafened(on) && self.together.click().is_some() {
                    self.engine_click(&mut fx);
                }
            }
        }
        self.refresh(now, &mut fx);
        fx
    }

    /// Not an edit of the open song (the list's, the lock): sent as is (with a req, so a refusal finds its words), the
    /// room's answer is the truth. It spends the ration like an edit.
    fn direct(&mut self, mut m: Value, now: u64, fx: &mut Effects) {
        if !self.online {
            self.status = Some("Offline: that waits for the room.".into());
            return;
        }
        // the name/bpm/beats of a new song are optional: absent, not null
        self.req = self.req.wrapping_add(1).max(1);
        if let Some(o) = m.as_object_mut() {
            o.retain(|_, v| !v.is_null());
            o.insert("req".into(), json!(self.req));
        }
        self.sent_at.push_back(now);
        fx.send.push(m);
    }

    fn open_song(&mut self, id: &str, fx: &mut Effects) {
        if self.open.as_ref().is_some_and(|o| o.id == id) {
            return;
        }
        // the one open is closed; its unsent edits stay queued and still go
        if let Some(o) = self.open.take() {
            self.keep_seen(&o, 0);
        }
        // this device's copy shows at once (offline: the only one, read-only); the room's replaces it
        let row = self.db.0.as_ref().map(|d| d.song(&self.room, id));
        let row = self.db_ok(row).flatten();
        let parse = |s: &str| serde_json::from_str::<Value>(s).ok();
        let confirmed = row
            .as_ref()
            .and_then(|r| parse(&r.json))
            .filter(|c| over_limits(c).is_none());
        let seen = row.as_ref().and_then(|r| r.seen.as_deref()).and_then(parse);
        let news = confirmed
            .as_ref()
            .map_or_else(News::default, |c| news::diff(seen.as_ref(), c));
        self.open = Some(Open {
            id: id.to_owned(),
            confirmed,
            seen,
            news,
            dirty: true,
            ..Open::default()
        });
        self.status =
            (!self.online && row.is_none()).then(|| "Offline, and this song isn't on this device.".to_owned());
        if self.online {
            fx.send.push(json!({ "t": "jam", "do": "open", "song": id }));
        }
    }

    /// Mix's Dry flips: the plan follows when they changed.
    fn set_dry(&mut self, clips: Vec<Value>) {
        if let Some(o) = self.open.as_mut().filter(|o| o.dry != clips) {
            o.dry = clips;
            o.dirty = true;
        }
    }

    /// Online with the room's own copy of the song.
    fn can_edit(&self) -> bool {
        self.online && self.open.as_ref().is_some_and(|o| o.fresh)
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

    /// Me as the room sees me: what I made is the song's `mine`, and what my pending ops made (`made`).
    fn me_for(&self, song: &Value, made: &[Value]) -> Me {
        Me {
            id: self
                .me
                .as_ref()
                .and_then(|m| serde_json::to_value(m).ok())
                .unwrap_or(Value::Null),
            name: self.name.clone(),
            admin: self.admin,
            by_key: None,
            by_keys: Vec::new(),
            mine: Some(list(song, "mine").iter().chain(made).cloned().collect()),
        }
    }

    fn opts(&self, now: u64) -> Opts {
        #[allow(clippy::cast_precision_loss)] // ms since 1970 fit an f64 exactly
        Opts {
            now: now as f64,
            locks: self.locks.clone(),
            caps: Caps::default(),
            uuid: String::new(),
        }
    }

    /// `msg` on `song` as the room will make it: the new song, or the room's words.
    fn apply(&self, song: &Value, msg: &Value, now: u64, made: &[Value]) -> Result<Value, String> {
        let msg = {
            let mut m = msg.clone();
            if let Some(o) = m.as_object_mut() {
                o.insert("song".into(), song["id"].clone());
            }
            m
        };
        let me = self.me_for(song, made);
        let r = if op_of(&msg) == "batch" {
            jam_batch(std::slice::from_ref(song), &msg, &me, &self.opts(now))
        } else {
            jam_change(std::slice::from_ref(song), &msg, &me, &self.opts(now))
        };
        if let Some(e) = error_of(&r) {
            return Err(e.to_owned());
        }
        r.get("song")
            .cloned()
            .ok_or_else(|| "That change can't be shown.".to_owned())
    }

    /// `apply` of one of my ops, adding what it made to `made`.
    fn apply_mine(&self, song: &Value, msg: &Value, now: u64, made: &mut Vec<Value>) -> Result<Value, String> {
        let after = self.apply(song, msg, now, made)?;
        let had: std::collections::HashSet<String> = own_ids(song).map(Value::to_string).collect();
        made.extend(own_ids(&after).filter(|v| !had.contains(&v.to_string())).cloned());
        Ok(after)
    }

    /// Bodies applied in turn, as the room will.
    fn fold(&self, song: &Value, msgs: &[Value], now: u64, made: &mut Vec<Value>) -> Result<Value, String> {
        msgs.iter()
            .try_fold(song.clone(), |s, m| self.apply_mine(&s, m, now, made))
    }

    /// The user's edits: undo entries made, checked on what's shown, queued (one batch when the room has batches).
    fn edit(&mut self, ops: &[Value], now: u64) {
        if ops.is_empty() {
            return;
        }
        if !self.can_edit() {
            self.status = Some("Offline: edits wait for the room.".into());
            return;
        }
        let Some((id, shown, mut made)) = self
            .open
            .as_ref()
            .and_then(|o| Some((o.id.clone(), o.shown.clone()?, o.made.clone())))
        else {
            return;
        };
        // an op from a question asked in another song is refused: track and region ids count from 1 in every song
        if ops
            .iter()
            .any(|o| o.get("song").is_some_and(|s| s.as_str() != Some(&id)))
        {
            self.status = Some("That was asked about another song: nothing changed.".into());
            return;
        }
        let ops: Vec<Value> = ops
            .iter()
            .cloned()
            .map(|mut o| {
                if let Some(m) = o.as_object_mut() {
                    m.remove("song");
                }
                o
            })
            .collect();
        let ops = ops.as_slice();
        // refused here as the room would: nothing queued, its words shown
        let whole = self.group(ops.to_vec());
        if let Err(e) = self.fold(&shown, &whole, now, &mut made) {
            self.status = Some(e);
            return;
        }
        let mut copies = 0.0;
        let edits: Vec<Edit> = ops
            .iter()
            .filter_map(|m| {
                let e = edit_of(&shown, m, copies);
                copies += f64::from(u8::from(op_of(m) == "copy"));
                e
            })
            .collect();
        let reqs = self.queue(whole, &id);
        if let Some(o) = &mut self.open {
            // a copy's new id is a guess (the song's next): remapped to the room's once the song shows it
            o.parts.extend(
                ops.iter()
                    .zip(&edits)
                    .filter(|(m, _)| op_of(m) == "copy")
                    .filter_map(|(m, e)| copy_ref(e, m)),
            );
            if !edits.is_empty() {
                o.undo.push(Step { edits, reqs });
                if o.undo.len() > UNDO_MAX {
                    o.undo.remove(0);
                }
            }
            o.redo.clear();
            o.dirty = true;
        }
        self.status = None;
    }

    /// Ops as frames' bodies: one batch (≤ 16 a batch) where the room has them, else one by one.
    fn group(&self, ops: Vec<Value>) -> Vec<Value> {
        if ops.len() < 2 || !self.req_ok {
            return ops;
        }
        ops.chunks(BATCH_MAX)
            .map(|c| json!({ "do": "batch", "ops": c }))
            .collect()
    }

    /// Queues bodies for `song` behind the pending ones (an unsent op on the same target and fields takes the new one's
    /// place), and gives their reqs.
    fn queue(&mut self, bodies: Vec<Value>, song: &str) -> Vec<u32> {
        let mut reqs = Vec::new();
        for msg in bodies {
            match self.pending.back_mut() {
                Some(last) if !last.sent && last.song == song && coalesces(&last.msg, &msg) => {
                    last.msg = msg;
                    reqs.push(last.req);
                }
                _ => {
                    self.req = self.req.wrapping_add(1).max(1);
                    self.pending.push_back(Pending {
                        song: song.to_owned(),
                        msg,
                        req: self.req,
                        sent: false,
                    });
                    reqs.push(self.req);
                }
            }
        }
        reqs
    }

    fn step(&mut self, dir: Dir, now: u64) {
        if !self.can_edit() {
            self.status = Some("Offline: edits wait for the room.".into());
            return;
        }
        let Some(o) = &mut self.open else { return };
        let Some(mut s) = (if dir == Dir::Undo { o.undo.pop() } else { o.redo.pop() }) else {
            return;
        };
        // not sent yet, and no other step's (a coalesced op holds several): just take it back
        let shared = o
            .undo
            .iter()
            .chain(&o.redo)
            .any(|t| t.reqs.iter().any(|r| s.reqs.contains(r)));
        let unsent = |r: &u32| self.pending.iter().any(|p| p.req == *r && !p.sent);
        if dir == Dir::Undo && !shared && !s.reqs.is_empty() && s.reqs.iter().all(unsent) {
            self.pending.retain(|p| !s.reqs.contains(&p.req));
            o.redo.push(s);
            o.dirty = true;
            return;
        }
        let (Some(shown), id, mut made) = (o.shown.clone(), o.id.clone(), o.made.clone()) else {
            return;
        };
        let msgs: Option<Vec<Value>> = s.edits.iter().map(|e| edit_step(&shown, e, dir)).collect();
        let Some(msgs) = msgs else {
            self.status = Some("Someone changed that take since: nothing to undo there.".into());
            return;
        };
        let bodies: Vec<Value> = msgs
            .iter()
            .cloned()
            .map(|mut m| {
                if let Some(x) = m.as_object_mut() {
                    x.remove("song");
                }
                m
            })
            .collect();
        let whole = self.group(bodies);
        if let Err(e) = self.fold(&shown, &whole, now, &mut made) {
            // refused here (a friend's record lock, say): the step stays, to try once that's over
            self.status = Some(e);
            if let Some(o) = &mut self.open {
                if dir == Dir::Undo {
                    o.undo.push(s);
                } else {
                    o.redo.push(s);
                }
            }
            return;
        }
        if let Some(o) = &mut self.open {
            for (e, m) in s.edits.iter_mut().zip(&msgs) {
                if let Some(r) = step_sent(e, m) {
                    o.parts.push(r);
                }
            }
        }
        s.reqs = self.queue(whole, &id);
        if let Some(o) = &mut self.open {
            o.dirty = true;
            if dir == Dir::Undo {
                o.redo.push(s);
            } else {
                o.undo.push(s);
            }
        }
    }

    // ---- the pump: send, show, plan ----

    fn pump(&mut self, now: u64, fx: &mut Effects) {
        while self.sent_at.front().is_some_and(|t| now >= t + RATION_MS) {
            self.sent_at.pop_front();
        }
        if !self.online || now < self.slow_until {
            return;
        }
        self.slow_until = 0;
        let room = if self.req_ok { PIPELINE } else { 1 };
        loop {
            let flying = self.pending.iter().filter(|p| p.sent).count();
            if flying >= room || self.sent_at.len() >= RATION {
                break;
            }
            let Some(p) = self.pending.iter_mut().find(|p| !p.sent) else {
                break;
            };
            p.sent = true;
            self.sent_at.push_back(now);
            fx.send.push(frame_of(&p.msg, &p.song, p.req));
        }
    }

    /// Send what may go, show `confirmed ⊕ pending` (an unsent op that no longer applies is dropped, with why), plan
    /// the engine, paint.
    fn refresh(&mut self, now: u64, fx: &mut Effects) {
        self.pump(now, fx);
        self.pump_out(now, fx);
        if let Some(o) = self.open.take() {
            let o = self.reshow(o, now, fx);
            self.open = Some(o);
        }
        self.follow_tempo(now, fx);
        self.paint();
    }

    /// `confirmed ⊕ pending` and the plan again, only when something they depend on changed (`dirty`).
    fn reshow(&mut self, mut o: Open, now: u64, fx: &mut Effects) -> Open {
        if !o.dirty {
            return o;
        }
        o.dirty = false;
        #[cfg(test)]
        {
            self.reshows += 1;
        }
        let Some(mut song) = o.confirmed.clone() else { return o };
        let (mut made, mut dropped) = (Vec::new(), None);
        let mut pending = std::mem::take(&mut self.pending);
        pending.retain(|p| {
            if p.song != o.id {
                return true;
            }
            match self.apply_mine(&song, &p.msg, now, &mut made) {
                Ok(s) => {
                    song = s;
                    true
                }
                // a sent one is the room's to answer; an unsent one won't apply now: someone's edit got there first
                Err(e) => {
                    if !p.sent {
                        dropped = Some((e, p.req));
                    }
                    p.sent
                }
            }
        });
        self.pending = pending;
        if let Some((e, req)) = dropped {
            forget(&mut o, req);
            self.status = Some(format!("Your edit was dropped: {e}"));
        }
        o.made = made;
        // a file not cached yet isn't loaded: the plan patches it in once the download lands
        let next = plan(&song, &o.dry, |p| {
            let ext = p.ext.as_deref().unwrap_or("wav");
            // flipped to Dry: its dry copy, where this computer recorded one (else the take as everyone hears it)
            let dry = (p.dry_take.as_deref())
                .zip(self.dir.as_deref())
                .and_then(|(k, d)| dry_file(d, k, "flac"))
                .filter(|f| crate::jam::disk::exists(f));
            if let Some(f) = dry {
                return Some(f.to_string_lossy().into_owned());
            }
            match &self.dir {
                Some(d) => self
                    .have
                    .contains(&p.blob)
                    .then(|| cache_file(d, &p.blob, ext))
                    .flatten()
                    .map(|p| p.to_string_lossy().into_owned()),
                None => Some(format!("cache/{}.{ext}", p.blob)),
            }
        });
        self.fetch(&song, fx);
        let cmd = match &o.plan {
            None => Some(EngineCmd::SongLoad {
                key: o.id.clone(),
                tracks: next.clone(),
            }),
            Some(was) if *was == next => None,
            Some(was) => Some(patch(was, &next).unwrap_or_else(|| EngineCmd::SongLoad {
                key: o.id.clone(),
                tracks: next.clone(),
            })),
        };
        if let Some(c) = cmd {
            fx.events.push(JamEvent::Engine(c));
        }
        o.plan = Some(next);
        if o.shown.as_deref() != Some(&song) {
            let jobs = super::pass::bounce_jobs(o.shown.as_deref(), &song, &self.name);
            if !jobs.is_empty() {
                fx.events.push(JamEvent::Bounce(jobs));
            }
            o.shown = Some(Arc::new(song));
        }
        o
    }

    #[allow(clippy::cast_precision_loss)] // ms since 1970 fit an f64 exactly
    fn paint(&mut self) {
        let songs = self
            .list
            .iter()
            .map(|j| SongRowVm {
                id: j.id.0.clone(),
                name: j.name.clone(),
                by: j.by.clone(),
                changed: j.changed.0 as f64,
                tracks: j.track_count,
                news: self
                    .kept
                    .get(&j.id.0)
                    .copied()
                    .flatten()
                    .is_some_and(|seen| seen < j.changed.0 as f64),
                kept: self.kept.contains_key(&j.id.0),
            })
            .collect();
        let me = self.me.as_ref().and_then(|m| serde_json::to_value(m).ok());
        let open = self.open.as_ref().map(|o| {
            let locks = self
                .locks
                .iter()
                .filter(|l| l.song.as_str() == Some(o.id.as_str()))
                .map(|l| LockVm {
                    name: l.name.clone(),
                    tracks: l.tracks.clone(),
                    mine: same(Some(&l.id), me.as_ref()),
                })
                .collect();
            let mine = o.confirmed.as_ref().map_or(&[][..], |c| list(c, "mine"));
            let (meter, unused) = o.shown.as_deref().map_or_else(Default::default, |s| {
                (
                    storage::meter(std::slice::from_ref(s), &self.name, &[], &Caps::default()),
                    storage::unused(s, mine),
                )
            });
            let clips = (o.shown.iter())
                .flat_map(|s| list(s, "tracks"))
                .flat_map(|t| list(t, "clips"));
            let coming = (clips.filter(|_| self.dir.is_some()))
                .flat_map(files_of)
                .map(|f| f.blob)
                .filter(|b| !self.have.contains(b))
                .collect();
            SongVm {
                coming,
                id: o.id.clone(),
                song: o.shown.clone(),
                offline: !self.online,
                pending: self.pending.iter().filter(|p| p.song == o.id).count(),
                can_undo: !o.undo.is_empty(),
                can_redo: !o.redo.is_empty(),
                locks,
                news: o.news.changes.clone(),
                meter,
                unused,
                movable: self.movable_here(),
            }
        });
        let revision = self.vm.revision;
        self.vm = JamVm {
            revision,
            blob_url: self.http(&format!("jam/blob/{{blob}}?key={}", transfer::esc(&self.key))),
            songs,
            open,
            layout: self.layout.clone(),
            transfers: self.transfers(),
            sent: self.sent.clone(),
            status: self.status.clone(),
            drive: self.drive_linked,
            moving: self.moving_vm(),
            voices: self.voices.clone(),
            me: self.name.clone(),
            rec_muted: self.rec_muted,
            admin: self.admin,
            voice: self
                .voice
                .as_deref()
                .and_then(|v| v.strip_prefix("jam:"))
                .map(str::to_owned),
            together: self.together_vm(),
        };
    }

    // ---- playing together ----

    fn together_send(&mut self, m: Value, fx: &mut Effects) {
        if self.voice.is_some() {
            fx.send.push(m);
        } else {
            self.together
                .set_note(Some("Join a voice channel first: it plays for everyone in it.".into()));
        }
    }

    /// The click grid the engine plays: none while we play a song for everyone (one metronome).
    fn engine_click(&self, fx: &mut Effects) {
        let grid = self.together.grid().filter(|_| !self.together.joined());
        fx.events.push(JamEvent::Together(TogetherEvent::Click(grid)));
    }

    /// In a song's jam voice our click is the song's tempo and meter: when they change, the starter sends it again.
    fn follow_tempo(&mut self, now: u64, fx: &mut Effects) {
        let (Some(o), Some(k), Some(me)) = (&self.open, self.together.click(), &self.me) else {
            return;
        };
        if self.voice.as_deref() != Some(&format!("jam:{}", o.id)) || k.id != Some(u64::from(me.0)) {
            return;
        }
        let Some(s) = o.shown.as_ref() else { return };
        let bpm = s.get("bpm").and_then(Value::as_f64);
        let beats = s
            .get("beats")
            .and_then(Value::as_u64)
            .and_then(|b| u32::try_from(b).ok());
        let (Some(bpm), Some(beats)) = (bpm, beats) else { return };
        let want = (bpm.round(), beats);
        if want == (k.bpm, k.beats) || self.followed == Some(want) {
            return;
        }
        self.followed = Some(want);
        if let Some(m) = self.together.send_click(bpm, beats, now) {
            fx.send.push(m);
        }
    }

    fn start_click(&mut self, bpm: Option<f64>, beats: Option<u32>, now: u64, fx: &mut Effects) {
        let song = self
            .open
            .as_ref()
            .and_then(|o| Some((o.id.as_str(), o.shown.as_deref()?)));
        let own = song.map(|(id, s)| {
            (
                id,
                s.get("bpm").and_then(Value::as_f64),
                s.get("beats")
                    .and_then(Value::as_u64)
                    .and_then(|b| u32::try_from(b).ok()),
            )
        });
        // in a song's jam voice the click is that song's tempo and meter
        let in_jam = own.is_some_and(|(id, ..)| self.voice.as_deref() == Some(&format!("jam:{id}")));
        let (bpm, beats) = match own {
            Some((_, b, m)) if in_jam => (b, m),
            Some((_, b, m)) => (bpm.or(b), beats.or(m)),
            None => (bpm, beats),
        };
        let (bpm, beats) = (bpm.unwrap_or(120.0), beats.unwrap_or(4));
        if self.voice.is_none() {
            self.together.set_note(Some(
                "Join a voice channel first: the click is for everyone in it.".into(),
            ));
        } else if let Some(m) = self.together.send_click(bpm, beats, now) {
            fx.send.push(m);
        }
    }

    fn together_frame(&mut self, t: &str, text: &str, now: u64, fx: &mut Effects) {
        let Ok(v) = serde_json::from_str::<Value>(text) else {
            return;
        };
        match t {
            "time" => {
                let (next, moved) = self.together.got_time(&v, now);
                fx.send.extend(next);
                if moved && self.together.click().is_some() {
                    self.engine_click(fx);
                }
            }
            "click" if self.voice.is_some() => {
                if self.together.got_click(&v) {
                    self.together.set_note(None);
                    self.engine_click(fx);
                }
            }
            "play" if self.voice.is_some() => match self.together.got_play(&v) {
                Got::Stop => {
                    fx.events.extend(self.together.end().map(JamEvent::Together));
                    self.engine_click(fx);
                }
                Got::New(over) => {
                    if let Some(over) = over {
                        fx.events.push(JamEvent::Together(over));
                        self.engine_click(fx); // not joined any more: the click's grid is back
                    }
                    if let Some(p) = self.together.play() {
                        let mine = p.id.is_some() && p.id == self.me.as_ref().map(|m| u64::from(m.0));
                        let by = p.id.and_then(|i| self.names.get(&i).cloned()).unwrap_or_default();
                        fx.events.push(JamEvent::Together(TogetherEvent::Played {
                            song: p.song.clone(),
                            by,
                            mine,
                        }));
                    }
                }
                Got::Same => {}
            },
            _ => {}
        }
    }

    fn together_vm(&self) -> TogetherVm {
        let me = self.me.as_ref().map(|m| u64::from(m.0));
        let by = |id: Option<u64>| id.and_then(|i| self.names.get(&i).cloned()).unwrap_or_default();
        TogetherVm {
            sync_ms: self.together.sync_ms(),
            click: self.together.click().map(|k| ClickVm {
                bpm: k.bpm,
                beats: k.beats,
                mine: k.id.is_some() && k.id == me,
                by: by(k.id),
            }),
            play: self.together.play().map(|p| PlayVm {
                song: p.song.clone(),
                mine: p.id.is_some() && p.id == me,
                by: by(p.id),
                joined: self.together.joined(),
            }),
            note: self.together.note(),
            in_voice: self.voice.is_some(),
        }
    }
}

/// The room refused op `req` (or it was dropped): the steps that made it never happened (an undo's goes back to undo).
fn forget(o: &mut Open, req: u32) {
    o.undo.retain(|s| !s.reqs.contains(&req));
    let (back, keep): (Vec<Step>, Vec<Step>) = std::mem::take(&mut o.redo)
        .into_iter()
        .partition(|s| s.reqs.contains(&req));
    o.redo = keep;
    o.undo.extend(back);
}

/// One track moved to another place: which, from where, to where.
fn order_edit(shown: &Value, msg: &Value) -> Option<Edit> {
    let old: Vec<&Value> = list(shown, "tracks").iter().filter_map(|t| get(t, "id")).collect();
    let new: Vec<&Value> = list(msg, "tracks").iter().collect();
    let i = old.iter().zip(&new).position(|(a, b)| !same(Some(a), Some(b)))?;
    let without = |v: &[&Value], id: &Value| -> Vec<Value> {
        v.iter()
            .filter(|x| !same(Some(x), Some(id)))
            .map(|x| (*x).clone())
            .collect()
    };
    let id = if without(&old, old[i]) == without(&new, old[i]) {
        old[i]
    } else {
        new[i]
    };
    let at = |v: &[&Value]| {
        let i = v.iter().position(|x| same(Some(x), Some(id)))?;
        Some(Map::from_iter([("at".to_owned(), json!(i))]))
    };
    Some(Edit {
        kind: EditKind::Order,
        track: id.clone(),
        clip: Value::Null,
        before: Some(at(&old)?),
        after: Some(at(&new)?),
        at: None,
        whole: None,
        part: None,
    })
}

/// The undo entry for an op the user made, from the song as shown (clip edits, splits and joins: today's undo).
fn edit_of(shown: &Value, msg: &Value, copies: f64) -> Option<Edit> {
    if op_of(msg) == "order" {
        return order_edit(shown, msg);
    }
    let track = get(msg, "track")?;
    let clips = list(shown, "tracks")
        .iter()
        .find(|t| same(get(t, "id"), Some(track)))
        .map(|t| list(t, "clips"))?;
    let c = clips.iter().find(|c| same(get(c, "id"), get(msg, "clip")))?;
    let whole = |a: &Value, len: f64| Whole {
        start: nan(a, "start"),
        length: len,
    };
    match op_of(msg) {
        "clip" if has(msg, "to") && !same(get(msg, "to"), Some(track)) => {
            // across tracks: the start goes along (the only other field the app sends with it)
            let start = |v: &Value| {
                Some(Map::from_iter([(
                    "start".to_owned(),
                    get(v, "start").cloned().unwrap_or(json!(0)),
                )]))
            };
            Some(Edit {
                kind: EditKind::Move,
                track: track.clone(),
                clip: c["id"].clone(),
                before: start(c),
                after: start(msg),
                at: None,
                whole: None,
                part: get(msg, "to").cloned(),
            })
        }
        "copy" => {
            let dest = get(msg, "to").unwrap_or(track);
            Some(Edit {
                kind: EditKind::Copy,
                track: dest.clone(),
                clip: n(nan(shown, "next") + copies),
                before: Some(Map::from_iter([
                    ("track".to_owned(), track.clone()),
                    ("clip".to_owned(), c["id"].clone()),
                    ("blob".to_owned(), get(c, "blob").cloned().unwrap_or(Value::Null)),
                ])),
                after: None,
                at: get(msg, "start").and_then(Value::as_f64),
                whole: None,
                part: None,
            })
        }
        "clip" => {
            let mut change = msg.as_object()?.clone();
            for k in ["do", "song", "track", "clip", "req"] {
                change.remove(k);
            }
            Some(clip_edit(track, c, &change, None))
        }
        "split" => Some(Edit {
            kind: EditKind::Split,
            track: track.clone(),
            clip: c["id"].clone(),
            before: None,
            after: None,
            at: get(msg, "at").and_then(Value::as_f64),
            whole: Some(whole(c, nan(c, "length"))),
            part: None,
        }),
        "join" => {
            let other = clips.iter().find(|x| same(get(x, "id"), get(msg, "with")))?;
            let (a, b) = if nan(c, "start") < nan(other, "start") {
                (c, other)
            } else {
                (other, c)
            };
            Some(Edit {
                kind: EditKind::Join,
                track: track.clone(),
                clip: a["id"].clone(),
                before: None,
                after: None,
                at: Some(nan(b, "start")),
                whole: Some(whole(a, nan(a, "length") + nan(b, "length"))),
                part: Some(b["id"].clone()),
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(plan[0].pieces[0].id.ends_with("~k"), "{:?}", plan[0].pieces);
    }
}
