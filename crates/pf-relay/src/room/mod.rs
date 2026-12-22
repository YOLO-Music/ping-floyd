//! The room: members, rosters and every message type (`shared/room-core.ts` + `desktop/host.ts`). Plain synchronous
//! state owned by one actor task (`server`), so a handler never awaits between its read and its write.
use std::collections::{BTreeMap, HashMap, HashSet};

use pf_proto::ServerMsg;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::rules::{
    Who,
    chat::{self, *},
    jam, str_of, text,
};

/// What a socket task is told to do.
#[derive(Debug)]
pub enum Out {
    Text(String),
    /// A close frame, then the socket ends.
    Close,
    /// Drop it now.
    Kill,
}

/// Sockets of one address that haven't joined yet: a house full of devices coming back at once, not a flood.
const WAITING_MAX: usize = 32;
const IDLE_MS: u64 = 75_000;
const HOSTED_ACCESS: &str = "A hosted room uses its password: share it to invite someone.";
/// A room nobody joins for 90 days is deleted (its chat, songs and settings), as the room server's (worker.ts IDLE_MS).
pub const ROOM_IDLE_MS: u64 = 90 * DAY_MS;
const DAY_MS: u64 = 86_400_000;
/// An address's writes a UTC day in this room (worker.ts ADDR_WRITES): a join is one, a wrong password WRONG_COST.
pub const ADDR_WRITES: u32 = 1000;
const WRONG_COST: u32 = 10;
pub const WRITES_FULL: &str =
    "Slow down: your connection has saved a lot in this room today. Messages and changes work again at 00:00 UTC.";
/// Messages that may write, each one of the sender's budget (worker.ts WRITES), bar FREE's `t:do`.
const WRITES: [&str; 16] = [
    "chat", "forward", "react", "edit", "delete", "pin", "vote", "avatar", "profile", "event", "board", "emoji",
    "sticker", "jam", "admin", "read",
];
const FREE: [&str; 5] = ["sticker:get", "jam:open", "admin:kick", "admin:ban", "admin:disconnect"];

/// The wire gate: every outgoing message is a `pf-proto` `ServerMsg`, so a message the proto doesn't know never leaves.
fn wire(v: &Value) -> Option<String> {
    match serde_json::from_value::<ServerMsg>(v.clone()).and_then(|m| serde_json::to_string(&m)) {
        Ok(s) => Some(s),
        Err(e) => {
            tracing::error!("relay: a message doesn't match pf-proto, dropped: {e}");
            None
        }
    }
}

fn hash(s: &str) -> [u8; 32] {
    Sha256::digest(s.as_bytes()).into()
}
fn hex(k: &str) -> String {
    use std::fmt::Write;
    Sha256::digest(k.as_bytes()).iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

struct Conn {
    ip: String,
    host: String,
    opened: u64,
    seen: u64,
    joined: bool,
    member: Option<u32>,
    tx: Line,
}

struct Member {
    id: u32,
    conn: u64,
    tx: Line,
    name: String,
    voice: Option<String>,
    click: Option<Value>,
    play: Option<Value>,
    mic: Option<(bool, bool)>,
    clip: bool,
    jam_lock: Option<jam::JamLock>,
    jam_key: Option<String>,
    by_key: Option<String>,
    by_keys: Vec<String>,
    lite: bool,
    /// The jam song it last opened: who others' drags in it are told (#697).
    song: Option<String>,
    st: chat::Obj,
    admin: bool,
    who: Option<String>,
    profiled: bool,
    ip: String,
    pic: Option<String>,
    profile: Option<Value>,
}

impl Member {
    fn who(&self) -> Who {
        Who {
            id: self.id,
            name: self.name.clone(),
            by_key: self.by_key.clone(),
            by_keys: self.by_keys.clone(),
            admin: self.admin,
        }
    }
    fn jam_member(&self) -> jam::JamMember {
        jam::JamMember {
            id: self.id,
            name: self.name.clone(),
            jam_lock: self.jam_lock.clone(),
        }
    }
    fn text(&self, s: Option<String>) {
        if let Some(s) = s {
            self.tx.text(s);
        }
    }
}

/// Settings for a room.
pub struct Config {
    pub password: String,
    pub data_file: std::path::PathBuf,
}

/// The room's whole state.
pub struct Room {
    password: String,
    pub data_file: std::path::PathBuf,
    conns: HashMap<u64, Conn>,
    members: BTreeMap<u32, Member>,
    history: Vec<(String, Vec<Value>)>,
    voice_channels: Vec<String>,
    topics: chat::Obj,
    board: Vec<Value>,
    emoji: Vec<Value>,
    /// Room stickers (#623): name and data: URL.
    stickers: Vec<(String, String)>,
    /// The room's display name and picture (#621, #622); empty: unset.
    title: String,
    icon: String,
    events: Vec<Value>,
    ee: Vec<String>,
    magic: Value,
    babytalk: u64,
    open: bool,
    pub(crate) jams: Vec<Value>,
    reads: HashMap<String, HashMap<String, i64>>,
    bans: HashSet<String>,
    next_id: u32,
    next_msg: i64,
    resumes: Vec<(u32, [u8; 32])>,
    fails: HashMap<String, (u32, u64)>,
    times: HashMap<&'static str, HashMap<String, Vec<u64>>>,
    pub(crate) tickets: HashMap<String, Value>,
    /// Tickets whose bytes are on their way: what each announced.
    underway: HashMap<String, Value>,
    landed: HashMap<String, String>,
    landed_order: std::collections::VecDeque<String>,
    pending_sounds: Vec<(u32, String)>,
    unlinks: Vec<String>,
    jam_dir_gone: bool,
    jam_gen: u64,
    pub dirty: bool,
    /// When someone last joined (ms), kept as `!lastJoin`: 90 days after it the room is deleted.
    last_join: u64,
    /// Each address's writes today: lockoutKey -> (UTC day, count).
    // shortcut: in memory, so a restart of the host forgets today's counts; store them if a flooder ever restarts it
    // shortcut: one entry per address a day (dropped at 00:00 UTC), like `fails`; cap it if strangers ever pile them up
    writes: HashMap<String, (u64, u32)>,
    /// The time in ms; tests set their own.
    pub clock: fn() -> u64,
}

fn loopback(ip: &str) -> bool {
    ip == "127.0.0.1" || ip == "::1"
}

impl Room {
    pub fn new(cfg: &Config, loaded: Option<Value>) -> Self {
        let mut room = Room {
            password: cfg.password.clone(),
            data_file: cfg.data_file.clone(),
            conns: HashMap::new(),
            members: BTreeMap::new(),
            history: CHANNELS.iter().map(|c| ((*c).to_string(), vec![])).collect(),
            voice_channels: VOICE_CHANNELS.iter().map(|c| (*c).to_string()).collect(),
            topics: chat::Obj::new(),
            board: vec![],
            emoji: vec![],
            stickers: vec![],
            title: String::new(),
            icon: String::new(),
            events: vec![],
            ee: vec![],
            magic: text::magic_of(None),
            babytalk: 0,
            open: false,
            jams: vec![],
            reads: HashMap::new(),
            bans: HashSet::new(),
            next_id: 1,
            next_msg: 1,
            resumes: vec![],
            fails: HashMap::new(),
            times: HashMap::new(),
            tickets: HashMap::new(),
            underway: HashMap::new(),
            landed: HashMap::new(),
            landed_order: std::collections::VecDeque::new(),
            pending_sounds: vec![],
            unlinks: vec![],
            jam_dir_gone: false,
            jam_gen: 0,
            dirty: false,
            last_join: now_ms(),
            writes: HashMap::new(),
            clock: now_ms,
        };
        if let Some(Value::Object(mut l)) = loaded {
            room.load(&mut l);
        }
        room.expire_idle();
        room
    }

    fn load(&mut self, l: &mut chat::Obj) {
        let take = |l: &mut chat::Obj, k: &str| l.remove(k);
        if let Some(Value::Array(v)) = take(l, "!voice") {
            let v: Vec<String> = v.into_iter().filter_map(|x| x.as_str().map(str::to_string)).collect();
            if !v.is_empty() {
                self.voice_channels = v;
            }
        }
        self.board = take(l, "!board")
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(sound_of)
            .collect();
        let topics = take(l, "!topics");
        self.emoji = take(l, "!emoji")
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(emoji_of)
            .collect();
        self.stickers = take(l, "!stickers")
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(sticker_of)
            .collect();
        let msg = json!({"name": take(l, "!roomName"), "pic": take(l, "!roomPic")});
        self.title = room_name_change(&msg).unwrap_or_default();
        self.icon = room_pic_change(&msg).unwrap_or_default();
        self.jams = take(l, "!jam")
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
            .into_iter()
            .filter(|s| s.get("id").is_some_and(truthy) && s.get("tracks").is_some_and(Value::is_array))
            .collect();
        self.events = events_now(take(l, "!events").as_ref(), now_ms());
        self.ee = text::ee_of(take(l, "!ee").as_ref());
        self.magic = text::magic_of(take(l, "!magic").as_ref());
        self.babytalk = text::baby_seed_of(take(l, "!babytalk").as_ref());
        if let Some(Value::Object(r)) = take(l, "!reads") {
            for (who, v) in r {
                let map = reads_of(Some(&v), &|_| true, now_ms()).into_iter().collect();
                self.reads.insert(who, map);
            }
        }
        // a room from before `!lastJoin` starts its 90 days now
        if let Some(t) = take(l, "!lastJoin").and_then(|v| v.as_u64()) {
            self.last_join = t;
        }
        if let Some(Value::Array(b)) = take(l, "!bans") {
            self.bans = b.into_iter().filter_map(|x| x.as_str().map(str::to_string)).collect();
        }
        self.resumes = take(l, "!resumes")
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        let landed: Vec<(String, String)> = take(l, "!landed")
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        for (ticket, blob) in landed {
            self.mark_landed(&ticket, &blob);
        }
        let next_id = take(l, "!nextId")
            .and_then(|v| v.as_u64())
            .and_then(|v| u32::try_from(v).ok());
        // the next message's number; past 2^53 (JSON's exact integers) it is junk
        let next_msg = take(l, "!nextMsg")
            .and_then(|v| v.as_i64())
            .filter(|n| *n < 1 << 53);
        // a key this version doesn't know (a newer one's "!…" meta key, or not a message list) is no channel
        l.retain(|k, v| !k.starts_with('!') && v.is_array());
        self.history = l
            .iter()
            .map(|(k, v)| (k.clone(), v.as_array().cloned().unwrap_or_default()))
            .collect();
        if self.history.is_empty() {
            self.history = CHANNELS.iter().map(|c| ((*c).to_string(), vec![])).collect();
        }
        let chans = self.texts();
        self.topics = topics_of(&chans, topics.as_ref());
        let stored: Vec<&Value> = self.history.iter().flat_map(|(_, m)| m.iter()).collect();
        self.next_id = 1 + stored
            .iter()
            .filter_map(|m| int_of(m.get("from")))
            .max()
            .unwrap_or(0)
            .max(0) as u32;
        self.next_id = self.next_id.max(next_id.unwrap_or(0));
        self.next_msg = 1 + stored
            .iter()
            .filter_map(|m| int_of(m.get("id")))
            .max()
            .unwrap_or(0)
            .max(0);
        self.next_msg = self.next_msg.max(next_msg.unwrap_or(0));
    }

    /// The whole state in chat.json's shape.
    pub fn snapshot(&self) -> String {
        let mut o = chat::Obj::new();
        for (c, m) in &self.history {
            o.insert(c.clone(), Value::Array(m.clone()));
        }
        o.insert("!voice".into(), json!(self.voice_channels));
        o.insert("!topics".into(), Value::Object(self.topics.clone()));
        o.insert("!board".into(), json!(self.board));
        o.insert("!emoji".into(), json!(self.emoji));
        // shortcut: up to 10 MB of pictures serialised with every save; a table of their own if saving ever lags
        let stickers: Vec<Value> = self
            .stickers
            .iter()
            .map(|(name, pic)| json!({"name": name, "pic": pic}))
            .collect();
        o.insert("!stickers".into(), json!(stickers));
        o.insert("!jam".into(), json!(self.jams));
        o.insert("!roomName".into(), json!(self.title));
        o.insert("!roomPic".into(), json!(self.icon));
        o.insert("!events".into(), json!(self.events));
        o.insert("!ee".into(), json!(self.ee));
        o.insert("!magic".into(), self.magic.clone());
        o.insert("!babytalk".into(), json!(self.babytalk));
        o.insert("!reads".into(), json!(self.reads));
        let mut bans: Vec<&String> = self.bans.iter().collect();
        bans.sort();
        o.insert("!bans".into(), json!(bans));
        o.insert("!lastJoin".into(), json!(self.last_join));
        // as the room server's `resumes` and `nextId`: a restart still knows who may come back, and gives no id twice
        o.insert("!resumes".into(), json!(self.resumes)); // hashes only
        o.insert("!nextId".into(), json!(self.next_id));
        // as the room server's `lastMsg`: a deleted channel's or song's message numbers are not given out again (#1608)
        o.insert("!nextMsg".into(), json!(self.next_msg));
        // used tickets with their blobs, saved with the takes: a retry after a restart adds nothing (#1589)
        // shortcut: the newest LANDED_MAX; an older retry uploads again
        let landed: Vec<(&String, &String)> = (self.landed_order.iter())
            .filter_map(|t| self.landed.get(t).filter(|b| !b.is_empty()).map(|b| (t, b)))
            .collect();
        o.insert("!landed".into(), json!(landed));
        Value::Object(o).to_string()
    }

    // ---------- plumbing
    fn texts(&self) -> Vec<String> {
        self.history
            .iter()
            .filter(|(c, _)| !is_jam_voice(c))
            .map(|(c, _)| c.clone())
            .collect()
    }
    fn song_ids(&self) -> Vec<String> {
        self.jams
            .iter()
            .filter_map(|s| s.get("id").and_then(Value::as_str).map(str::to_string))
            .collect()
    }
    fn chats(&self, c: &str) -> Vec<String> {
        chat_channels(&self.texts(), c, &self.song_ids())
    }
    fn chats_of(&self, msg: &Value) -> Vec<String> {
        self.chats(str_of(msg.get("channel")))
    }
    fn hist(&self, c: &str) -> &[Value] {
        self.history.iter().find(|(k, _)| k == c).map_or(&[], |(_, v)| v)
    }
    fn hist_mut(&mut self, c: &str) -> &mut Vec<Value> {
        if let Some(i) = self.history.iter().position(|(k, _)| k == c) {
            return &mut self.history[i].1;
        }
        self.history.push((c.to_string(), vec![]));
        let last = self.history.len() - 1;
        &mut self.history[last].1
    }
    fn send(&self, id: u32, v: &Value) {
        if let Some(m) = self.members.get(&id) {
            m.text(wire(v));
        }
    }
    fn all(&self, v: &Value) {
        let s = wire(v);
        for m in self.members.values() {
            m.text(s.clone());
        }
    }
    fn notice(&self, id: u32, text: &str, nonce: Option<&str>) {
        let mut v = json!({"t": "notice", "text": text});
        if let Some(n) = nonce {
            v["nonce"] = n.into();
        }
        self.send(id, &v);
    }
    fn ration(&mut self, kind: &'static str, key: &str, l: Limit) -> Option<&'static str> {
        limited(self.times.entry(kind).or_default(), key, l, (self.clock)())
    }
    /// A ration the host's own app (loopback admin) is exempt from.
    fn limit(&mut self, kind: &'static str, id: u32, l: Limit, key: Option<&str>) -> Option<&'static str> {
        let (exempt, ip) = self
            .members
            .get(&id)
            .map_or((true, String::new()), |m| (m.admin && loopback(&m.ip), m.ip.clone()));
        if exempt {
            None
        } else {
            self.ration(kind, key.unwrap_or(&ip), l)
        }
    }
    fn baby(&self) -> Option<Baby> {
        (self.babytalk != 0).then(|| Baby {
            names: self.members.values().map(|m| m.name.clone()).collect(),
            ee: self.ee.clone(),
        })
    }

    fn roster_json(&self) -> Value {
        let now = now_ms();
        let list: Vec<Value> = self
            .members
            .values()
            .map(|m| {
                let mut o = chat::Obj::new();
                o.insert("id".into(), m.id.into());
                o.insert("name".into(), m.name.clone().into());
                if let Some(w) = &m.who {
                    o.insert("who".into(), w.clone().into());
                }
                o.insert("voice".into(), m.voice.clone().map_or(Value::Bool(false), Value::from));
                o.insert("admin".into(), m.admin.into());
                if m.lite {
                    o.insert("lite".into(), true.into());
                }
                if let Value::Object(r) = jam::rec_of(&m.jam_member(), now) {
                    o.extend(r);
                }
                if m.voice.is_some() && m.clip {
                    o.insert("clip".into(), true.into());
                }
                for (k, v) in &m.st {
                    o.insert(k.clone(), v.clone());
                }
                if m.voice.is_some()
                    && let Some((muted, deaf)) = m.mic
                {
                    if muted {
                        o.insert("muted".into(), true.into());
                    }
                    if deaf {
                        o.insert("deafened".into(), true.into());
                    }
                }
                Value::Object(o)
            })
            .collect();
        json!({"t": "members", "members": list})
    }
    fn push_roster(&self, gone: Option<u32>) {
        let mut v = self.roster_json();
        if let Some(g) = gone.filter(|g| *g != 0) {
            v["gone"] = g.into();
        }
        self.all(&v);
    }

    // ---------- jam room
    fn jam(&mut self, id: u32, msg: &Value) {
        self.jam_message(id, msg);
    }
}

mod admin;
mod jamroom;
pub use jamroom::{HttpEvent, TicketAnswer};

mod history;
mod join;
mod line;
pub use line::{BACKLOG_MAX, Line, LineRx, line};
mod messages;
mod moderation;
mod sockets;
mod stickers;
use history::history_obj;
use messages::out_of_voice;

impl Room {
    /// Quitting: sockets closed.
    pub fn shutdown(&mut self) {
        for c in self.conns.values() {
            c.tx.kill();
        }
        self.members.clear();
    }
    pub fn take_unlinks(&mut self) -> Vec<String> {
        std::mem::take(&mut self.unlinks)
    }
    pub fn take_jam_dir_gone(&mut self) -> bool {
        std::mem::take(&mut self.jam_dir_gone)
    }
    /// Blobs freed once no other message lists them (a forward still does).
    fn free_blobs(&mut self, blobs: &[String]) {
        if blobs.is_empty() {
            return; // every message without audio comes by here
        }
        let listed: Vec<Value> = jam::riffs_in(
            &self
                .history
                .iter()
                .flat_map(|(_, m)| m.iter().cloned())
                .collect::<Vec<_>>(),
        );
        for b in blobs {
            if !listed.iter().any(|r| r.get("blob").and_then(Value::as_str) == Some(b)) {
                self.unlinks.push(b.clone());
            }
        }
    }
    fn free_riffs(&mut self, msgs: &[Value]) {
        let blobs: Vec<String> = msgs
            .iter()
            .filter_map(|m| {
                m.get("riff")
                    .and_then(|r| r.get("blob"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .collect();
        self.free_blobs(&blobs);
    }
}
