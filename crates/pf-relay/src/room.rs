//! The room: members, rosters and every message type (`shared/room-core.ts` + `desktop/host.ts`). Plain synchronous
//! state owned by one actor task (`server`), so a handler never awaits between its read and its write.
use std::collections::{BTreeMap, HashMap, HashSet};

use pf_proto::ServerMsg;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tokio::sync::mpsc::UnboundedSender;

use crate::rules::{
    Who,
    chat::{self, *},
    jam, plain, str_of, text,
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

const WAITING_MAX: usize = 16;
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
const WRITES: [&str; 15] = [
    "chat", "forward", "react", "edit", "delete", "pin", "vote", "avatar", "profile", "event", "board", "emoji", "jam",
    "admin", "read",
];
const FREE: [&str; 4] = ["jam:open", "admin:kick", "admin:ban", "admin:disconnect"];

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
    tx: UnboundedSender<Out>,
}

struct Member {
    id: u32,
    conn: u64,
    tx: UnboundedSender<Out>,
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
            let _ = self.tx.send(Out::Text(s));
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
        self.next_msg = 1 + stored
            .iter()
            .filter_map(|m| int_of(m.get("id")))
            .max()
            .unwrap_or(0)
            .max(0);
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

    // ---------- sockets
    pub fn open_conn(&mut self, conn: u64, ip: String, host: String, tx: UnboundedSender<Out>) {
        // a stranger can't hold thousands of sockets open without a password
        if !loopback(&ip) && self.conns.values().filter(|c| c.ip == ip && !c.joined).count() >= WAITING_MAX {
            let _ = tx.send(Out::Kill);
            return;
        }
        let now = (self.clock)();
        self.conns.insert(
            conn,
            Conn {
                ip,
                host,
                opened: now,
                seen: now,
                joined: false,
                member: None,
                tx,
            },
        );
    }

    pub fn close_conn(&mut self, conn: u64) {
        let Some(c) = self.conns.remove(&conn) else { return };
        if let Some(id) = c.member
            && self.members.get(&id).is_some_and(|m| m.conn == conn)
        {
            self.members.remove(&id);
            self.forget(id);
            self.push_roster(None);
        }
    }

    /// Sockets that went silent, or never joined, are dropped.
    pub fn sweep(&mut self) {
        let now = (self.clock)();
        for c in self.conns.values() {
            if now.saturating_sub(c.seen) > IDLE_MS || (!c.joined && now.saturating_sub(c.opened) > JOIN_WAIT_MS) {
                let _ = c.tx.send(Out::Kill);
            }
        }
        for t in self.times.values_mut() {
            t.retain(|_, v| v.last().is_some_and(|&t| now.saturating_sub(t) < 3_600_000));
        }
        let day = now / DAY_MS;
        self.writes.retain(|_, w| w.0 == day);
        self.expire_idle();
    }

    /// 90 days after the last join the room is deleted (worker.ts alarm): everything it keeps goes, and a stranger's
    /// socket that never joined goes with it. Members here keep it (their join was its last).
    fn expire_idle(&mut self) {
        let now = (self.clock)();
        if now.saturating_sub(self.last_join) < ROOM_IDLE_MS {
            return;
        }
        self.last_join = now;
        self.dirty = true;
        if !self.members.is_empty() {
            return;
        }
        for c in self.conns.values() {
            let _ = c.tx.send(Out::Close);
        }
        self.erase();
    }

    /// An address's write budget today (worker.ts spend): `cost` more, or why not.
    fn spend(&mut self, ip: &str, cost: u32) -> Option<&'static str> {
        let day = (self.clock)() / DAY_MS;
        let w = self.writes.entry(ip.to_string()).or_insert((day, 0));
        if w.0 != day {
            *w = (day, 0);
        }
        if w.1 >= ADDR_WRITES {
            return Some(WRITES_FULL);
        }
        w.1 = w.1.saturating_add(cost);
        None
    }

    fn forget(&mut self, id: u32) {
        let key = id.to_string();
        for kind in ["time", "signal", "typing", "open"] {
            if let Some(t) = self.times.get_mut(kind) {
                t.remove(&key);
            }
        }
        let old = (self.clock)().saturating_sub(60_000);
        if let Some(t) = self.times.get_mut("joinTimes") {
            t.retain(|_, v| v.last().is_some_and(|&t| t > old));
        }
    }

    pub fn password_set(&mut self, p: String) {
        self.password = p;
    }

    /// A text frame from a socket.
    pub fn frame(&mut self, conn: u64, raw: &str) {
        let now = (self.clock)();
        let Some(c) = self.conns.get_mut(&conn) else { return };
        c.seen = now;
        if raw == "ping" {
            let _ = c.tx.send(Out::Text("pong".into()));
            return;
        }
        let Ok(msg) = serde_json::from_str::<Value>(raw) else {
            return;
        };
        if !msg.is_object() {
            return;
        }
        match self.conns.get(&conn).and_then(|c| c.member) {
            None => self.join(conn, &msg),
            Some(id) => {
                if self.members.get(&id).is_none_or(|m| m.conn != conn) {
                    return; // removed by an admin (its socket is closing), or its id resumed on a newer socket
                }
                if let Some(e) = self.over_budget(id, &msg) {
                    let t = str_of(msg.get("t"));
                    // a read in the background: no notice
                    if t == "jam"
                        && let Some(req) = int_of(msg.get("req"))
                    {
                        self.send(id, &json!({"t": "jamTicket", "req": req, "error": e}));
                    } else if t != "read" {
                        self.notice(id, e, nonce_of(&msg).as_deref());
                    }
                    return;
                }
                self.message(id, &msg);
            }
        }
        self.dirty = true;
    }

    /// A message that writes spends one of its address's budget; the host's own app (its loopback admin) is exempt, as
    /// from every limit here.
    fn over_budget(&mut self, id: u32, msg: &Value) -> Option<&'static str> {
        let t = str_of(msg.get("t"));
        let free = msg
            .get("do")
            .and_then(Value::as_str)
            .is_some_and(|d| FREE.contains(&format!("{t}:{d}").as_str()));
        let m = self.members.get(&id)?;
        if !WRITES.contains(&t) || free || (m.admin && loopback(&m.ip)) {
            return None;
        }
        let ip = m.ip.clone();
        self.spend(&ip, 1)
    }

    fn resume_ok(&self, asked: Option<&Value>) -> Option<u32> {
        let (id, secret) = resume_of(asked)?;
        let (_, h) = self.resumes.iter().find(|(i, _)| *i == id)?;
        bool::from(hash(&secret).ct_eq(h)).then_some(id)
    }

    fn close_out(&self, conn: u64, v: &Value) {
        if let Some(c) = self.conns.get(&conn) {
            if let Some(s) = wire(v) {
                let _ = c.tx.send(Out::Text(s));
            }
            let _ = c.tx.send(Out::Close);
        }
    }

    fn join(&mut self, conn: u64, msg: &Value) {
        if str_of(msg.get("t")) != "join" {
            return;
        }
        let Some(ip) = self.conns.get(&conn).map(|c| c.ip.clone()) else {
            return;
        };
        let now = (self.clock)();
        let fail = self.fails.get(&ip).copied().unwrap_or((0, 0));
        let error = |s: &str| json!({"t": "error", "msg": s});
        if self.bans.contains(&ip) {
            return self.close_out(conn, &error("You are banned from this room."));
        }
        if !self.open && now < fail.1 {
            return self.close_out(conn, &error("Too many wrong passwords. Wait a minute, then try again."));
        }
        let texts = self.texts();
        let lite = lite_of(msg.get("lite"), &texts);
        let asked = if lite.is_some() { None } else { msg.get("resume") };
        let again = self.resume_ok(asked);
        if !loopback(&ip)
            && again.is_none()
            && let Some(e) = self.ration("joinTimes", &ip, LIM_JOIN)
        {
            return self.close_out(conn, &error(e));
        }
        // every join writes (worker.ts: its resume row, the alarm), a resume too; loopback is exempt, as from the ration
        if !loopback(&ip)
            && let Some(e) = self.spend(&ip, 1)
        {
            return self.close_out(conn, &error(e));
        }
        let given = msg.get("password").and_then(Value::as_str).unwrap_or("");
        if !self.open && !bool::from(hash(given).ct_eq(&hash(&self.password))) {
            if !loopback(&ip) {
                let _ = self.spend(&ip, WRONG_COST - 1);
            }
            let n = fail.0 + 1;
            self.fails.insert(
                ip,
                if n >= LOCKOUT_TRIES {
                    (0, now + LOCKOUT_MS)
                } else {
                    (n, fail.1)
                },
            );
            return self.close_out(conn, &error("Wrong password"));
        }
        self.fails.remove(&ip);
        self.last_join = now;
        let owner = jam::owner_key_of(msg.get("ownerKey"));
        let by_key = owner.as_deref().map(hex);
        let by_keys: Vec<String> = jam::owner_keys_of(msg.get("ownerKeysOld"))
            .iter()
            .map(|k| hex(k))
            .collect();
        let who = owner
            .as_deref()
            .map(|k| format!("g:{}", &hex(&format!("who:{}:{k}", self.host_header(conn)))[..16]));
        let name = {
            let n = name_from(msg.get("name"));
            if n.is_empty() { "anon".to_string() } else { n }
        };
        if again.is_none() {
            let keys: Vec<String> = by_key.iter().chain(by_keys.iter()).cloned().collect();
            let seats: Vec<Seat<'_>> = self
                .members
                .values()
                .filter(|m| lite.is_none() || m.lite)
                .map(|m| Seat {
                    id: m.id,
                    name: &m.name,
                    ip: &m.ip,
                    by_key: m.by_key.as_deref(),
                    by_keys: &m.by_keys,
                })
                .collect();
            match join_name(&name, &seats, &keys, &ip) {
                Some(NameClash::Error(e)) => return self.close_out(conn, &error(&e)),
                Some(NameClash::Ghost(g)) => self.drop_member(g),
                None => {}
            }
        }
        let back = again.map(|id| self.resumed(id));
        let id = back.as_ref().map_or_else(
            || {
                let i = self.next_id;
                self.next_id += 1;
                i
            },
            |b| b.0,
        );
        self.next_id = self.next_id.max(id + 1);
        let resume = lite.is_none().then(|| uuid::Uuid::new_v4().to_string());
        if let Some(r) = &resume {
            self.resumes.retain(|(i, _)| *i != id);
            self.resumes.push((id, hash(r)));
            if self.resumes.len() > RESUMES {
                self.resumes.remove(0);
            }
        }
        let jam_key = lite.is_none().then(|| uuid::Uuid::new_v4().to_string());
        let Some(c) = self.conns.get_mut(&conn) else { return };
        c.joined = true;
        c.member = Some(id);
        let tx = c.tx.clone();
        let b = back.unwrap_or((id, None, None, None, false, None, None));
        let m = Member {
            id,
            conn,
            tx,
            name,
            voice: b.1,
            click: b.2,
            play: b.3,
            clip: b.4,
            mic: b.5,
            jam_lock: b.6,
            jam_key,
            by_key,
            by_keys,
            lite: lite.is_some(),
            st: chat::Obj::new(),
            admin: loopback(&ip),
            who,
            profiled: false,
            ip,
            pic: None,
            profile: None,
        };
        self.members.insert(id, m);
        self.welcome(id, resume, again.is_some(), lite.as_ref());
    }

    fn host_header(&self, conn: u64) -> String {
        self.conns.get(&conn).map(|c| c.host.clone()).unwrap_or_default()
    }

    /// A seamless reconnect's member as it was; its old socket leaves quietly.
    #[allow(clippy::type_complexity)]
    fn resumed(
        &mut self,
        id: u32,
    ) -> (
        u32,
        Option<String>,
        Option<Value>,
        Option<Value>,
        bool,
        Option<(bool, bool)>,
        Option<jam::JamLock>,
    ) {
        let old = self.members.remove(&id);
        if let Some(o) = &old {
            let _ = o.tx.send(Out::Close);
        }
        match old {
            Some(o) => {
                let voice = o.voice.clone();
                let clip = voice.is_some() && o.clip;
                let mic = if voice.is_some() { o.mic } else { None };
                (id, voice, o.click, o.play, clip, mic, o.jam_lock)
            }
            None => (id, None, None, None, false, None, None),
        }
    }

    /// A joiner's own older socket gives way (quietly).
    fn drop_member(&mut self, id: u32) {
        if let Some(m) = self.members.remove(&id) {
            self.forget(id);
            let _ = m.tx.send(Out::Close);
        }
    }

    fn welcome(&mut self, id: u32, resume: Option<String>, resumed: bool, lite: Option<&HashMap<String, f64>>) {
        let Some(me) = self.members.get(&id) else { return };
        let who = me.who();
        let channels = self.texts();
        let open = self.open.then_some(true);
        if let Some(lite) = lite {
            let after: Vec<(String, Vec<Value>)> = channels
                .iter()
                .map(|c| {
                    let since = lite.get(c).copied().unwrap_or(0.0);
                    let mut v: Vec<Value> = self
                        .hist(c)
                        .iter()
                        .filter(|m| {
                            m.get("deleted").is_none() && m.get("ts").and_then(Value::as_f64).is_some_and(|t| t > since)
                        })
                        .cloned()
                        .collect();
                    if v.len() > LITE_SEND {
                        v.drain(..v.len() - LITE_SEND);
                    }
                    (c.clone(), v)
                })
                .collect();
            let latest: chat::Obj = channels
                .iter()
                .filter_map(|c| {
                    self.hist(c)
                        .iter()
                        .rev()
                        .find(|m| m.get("deleted").is_none())
                        .and_then(|m| m.get("ts"))
                        .map(|t| (c.clone(), t.clone()))
                })
                .collect();
            let (history, mine) = history_for(after, &who);
            let mut w = json!({"t": "welcome", "v": 2, "id": id, "lite": true, "channels": channels, "voiceChannels": self.voice_channels,
                "history": history_obj(history), "mine": mine, "latest": latest});
            self.add_look(&mut w);
            if let Some(o) = open {
                w["open"] = o.into();
            }
            self.send(id, &w);
            self.send_reads(id);
            self.push_roster(None);
            return;
        }
        let last: Vec<(String, Vec<Value>)> = channels
            .iter()
            .map(|c| {
                let h: Vec<Value> = self
                    .hist(c)
                    .iter()
                    .filter(|m| m.get("deleted").is_none())
                    .cloned()
                    .collect();
                (c.clone(), h[h.len().saturating_sub(SEND)..].to_vec())
            })
            .collect();
        let (history, mine) = history_for(last, &who);
        let pics: chat::Obj = self
            .members
            .values()
            .filter_map(|m| m.pic.as_ref().map(|p| (m.id.to_string(), p.clone().into())))
            .collect();
        let profiles: chat::Obj = self
            .members
            .values()
            .filter_map(|m| m.profile.as_ref().map(|p| (m.id.to_string(), p.clone())))
            .collect();
        let mut w = json!({"t": "welcome", "v": 2, "id": id, "channels": channels, "topics": topics_of(&channels, Some(&Value::Object(self.topics.clone()))),
            "voiceChannels": self.voice_channels, "history": history_obj(history), "mine": mine, "pics": pics, "profiles": profiles,
            "board": self.board, "emoji": self.emoji, "jams": jam::jam_list(&self.jams)});
        if let Some(r) = resume {
            w["resume"] = r.into();
        }
        if resumed {
            w["resumed"] = true.into();
        }
        if let Some(k) = &self.members.get(&id).and_then(|m| m.jam_key.clone()) {
            w["jamKey"] = k.clone().into();
        }
        self.add_look(&mut w);
        if !self.ee.is_empty() {
            w["ee"] = json!(self.ee);
        }
        if let Some(o) = open {
            w["open"] = o.into();
        }
        if self.babytalk != 0 {
            w["babytalk"] = true.into();
            w["babySeed"] = self.babytalk.into();
        }
        self.send(id, &w);
        self.push_roster(None);
        self.send_reads(id);
        let (events, mine) = events_for(Some(&Value::Array(self.events.clone())), &who);
        self.send(id, &json!({"t": "events", "events": events, "mine": mine}));
    }

    /// The display name and picture, each left out while unset (an app from before them sees no change).
    fn add_look(&self, w: &mut Value) {
        for (k, v) in [("roomName", &self.title), ("roomPic", &self.icon)] {
            if !v.is_empty() {
                w[k] = v.as_str().into();
            }
        }
    }

    /// {t:'admin', do:'roomname'|'roompic'}: validated, stored, everyone told both.
    fn set_look(&mut self, id: u32, me: &str, msg: &Value) {
        let renaming = str_of(msg.get("do")) == "roomname";
        let change = if renaming {
            room_name_change(msg)
        } else {
            room_pic_change(msg)
        };
        let value = match change {
            Ok(v) => v,
            Err(e) => return self.notice(id, &e, None),
        };
        if let Some(e) = self.limit("roomLook", id, LIM_LOOK, None) {
            return self.notice(id, e, None);
        }
        let slot = if renaming { &mut self.title } else { &mut self.icon };
        if *slot == value {
            return;
        }
        slot.clone_from(&value);
        let mut w = json!({"t": "roomLook"});
        for (k, v) in [("name", &self.title), ("pic", &self.icon)] {
            if !v.is_empty() {
                w[k] = v.as_str().into();
            }
        }
        self.all(&w);
        if renaming {
            let text = if value.is_empty() {
                format!("{me} removed the room's name.")
            } else {
                format!("{me} renamed the room to {value}.")
            };
            self.all(&json!({"t": "notice", "text": text}));
        }
    }

    fn send_reads(&self, id: u32) {
        let Some(who) = self.members.get(&id).and_then(|m| m.who.clone()) else {
            return;
        };
        if let Some(r) = self.reads.get(&who).filter(|r| !r.is_empty()) {
            self.send(id, &json!({"t": "read", "reads": r}));
        }
    }

    // ---------- messages from joined members
    fn message(&mut self, id: u32, msg: &Value) {
        match str_of(msg.get("t")) {
            "time" => {
                if let Some(c) = msg.get("c").and_then(Value::as_f64)
                    && self.ration("time", &id.to_string(), LIM_TIME).is_none()
                {
                    self.send(id, &json!({"t": "time", "c": c, "s": now_ms() as f64}));
                }
            }
            "signal" => self.signal(id, msg),
            "typing" => self.typing(id, msg),
            "ring" => self.ring(id, msg),
            "click" | "play" => self.together(id, msg),
            "mic" => self.mic(id, msg),
            "clip" => self.clip(id, msg),
            "status" => self.status(id, msg),
            "rename" => self.rename(id, msg),
            "sounds" => self.sounds(id, msg),
            "dm" => self.dm(id, msg),
            "sound" => self.sound(id, msg),
            "voice" => self.voice(id, msg),
            "avatar" => self.avatar(id, msg),
            "profile" => self.profile(id, msg),
            "board" => self.board_msg(id, msg),
            "emoji" => self.emoji_msg(id, msg),
            "event" => self.event(id, msg),
            "chat" => self.chat(id, msg),
            "forward" => self.forward(id, msg),
            "react" | "edit" | "delete" | "pin" | "vote" => self.change(id, msg),
            "pins" => self.pins(id, msg),
            "search" => self.search(id, msg),
            "read" => self.read(id, msg),
            "admin" => self.admin(id, msg),
            "jam" => self.jam(id, msg),
            "grant" => self.notice(id, HOSTED_ACCESS, None),
            "gifs" => self.send(
                id,
                &json!({"t": "gifs", "q": str_of(msg.get("q")), "error": "GIF search works in rooms on the room server. Pasted GIF links still show."}),
            ),
            "preview" => {
                let url: String = str_of(msg.get("url")).chars().take(500).collect();
                self.send(id, &json!({"t": "preview", "url": url, "error": "Link previews work in rooms on the room server."}));
            }
            _ => {}
        }
    }

    fn me(&self, id: u32) -> Option<&Member> {
        self.members.get(&id)
    }
    fn who_of(&self, id: u32) -> Option<Who> {
        self.me(id).map(Member::who)
    }

    fn signal(&mut self, id: u32, msg: &Value) {
        if self.limit("signal", id, LIM_SIGNAL, Some(&id.to_string())).is_some() {
            return;
        }
        // relayed to any member, as host.ts does (the receiving app only takes a call from a member of its voice channel)
        let Some(to) = int_of(msg.get("to")).and_then(|t| u32::try_from(t).ok()) else {
            return;
        };
        if self.me(id).is_none() || self.me(to).is_none() {
            return;
        }
        let Some(data) = msg.get("data") else { return };
        // opaque: the relay never reads `data`, so a signal from a newer app still gets through (not the proto's Signal)
        let relay = json!({"t": "signal", "from": id, "data": data});
        if let Some(m) = self.me(to) {
            m.text(serde_json::to_string(&relay).ok());
        }
    }

    fn typing(&mut self, id: u32, msg: &Value) {
        let c = str_of(msg.get("channel"));
        if !self.chats(c).iter().any(|x| x == c) || self.ration("typing", &id.to_string(), LIM_TYPING).is_some() {
            return;
        }
        for m in self.members.keys().filter(|m| **m != id) {
            self.send(*m, &json!({"t": "typing", "id": id, "channel": c}));
        }
    }

    fn ring(&mut self, id: u32, msg: &Value) {
        let Some(me) = self.me(id) else { return };
        let to = int_of(msg.get("to"))
            .and_then(|t| u32::try_from(t).ok())
            .and_then(|t| self.me(t))
            .map(|m| (m.id, m.voice.clone()));
        let my_voice = me.voice.clone();
        match ring_of(
            msg,
            id,
            my_voice.as_deref(),
            to.as_ref().map(|(i, v)| (*i, v.as_deref())),
        ) {
            Ring::Ignore => {}
            Ring::Error(e) => self.notice(id, e, None),
            Ring::Send { channel } => {
                let Some((to, _)) = to else { return };
                let ip = self.me(id).map(|m| m.ip.clone()).unwrap_or_default();
                if let Some(e) = self
                    .ration("rings", &ip, LIM_RINGS)
                    .or_else(|| self.ration("ring", &format!("{ip}>{to}"), LIM_RING))
                {
                    return self.notice(id, e, None);
                }
                self.send(to, &json!({"t": "ring", "from": id, "channel": channel}));
            }
        }
    }

    fn together(&mut self, id: u32, msg: &Value) {
        let Some(me) = self.me(id) else { return };
        let Some(voice) = me.voice.clone() else { return };
        let ip = me.ip.clone();
        let Some(mut out) = together_of(msg, now_ms()) else {
            return;
        };
        if let Some(e) = self.ration("together", &ip, LIM_TOGETHER) {
            return self.notice(id, e, None);
        }
        let t = str_of(out.get("t")).to_string();
        if let Some(song) = out.get("song").and_then(Value::as_str)
            && is_jam_voice(&voice)
            && song != &voice[4..]
        {
            return; // a jam voice plays only its own song
        }
        out.insert("id".into(), id.into());
        let relay = Value::Object(out.clone());
        let keep = if t == "click" {
            Some("click")
        } else if is_jam_voice(&voice) {
            Some("play")
        } else {
            None
        };
        let has_state = out.get("bpm").is_some() || out.get("song").is_some();
        let ids: Vec<u32> = self
            .members
            .values()
            .filter(|m| m.voice.as_deref() == Some(&voice))
            .map(|m| m.id)
            .collect();
        for m in ids {
            if let (Some(k), Some(mm)) = (keep, self.members.get_mut(&m)) {
                let v = has_state.then(|| relay.clone());
                if k == "click" { mm.click = v } else { mm.play = v }
            }
            self.send(m, &relay);
        }
    }

    fn mic(&mut self, id: u32, msg: &Value) {
        let Some(mic) = mic_of(msg) else { return };
        let Some(me) = self.me(id) else { return };
        let same = me.mic.unwrap_or((false, false)) == mic;
        if me.voice.is_none() || same {
            return;
        }
        if let Some(e) = self.limit("state", id, LIM_STATE, None) {
            return self.notice(id, e, None);
        }
        if let Some(m) = self.members.get_mut(&id) {
            m.mic = Some(mic);
        }
        self.push_roster(None);
    }

    fn clip(&mut self, id: u32, msg: &Value) {
        let Some(on) = msg.get("on").and_then(Value::as_bool) else {
            return;
        };
        let Some(me) = self.me(id) else { return };
        let Some(voice) = me.voice.clone() else { return };
        if me.clip == on {
            return;
        }
        let name = me.name.clone();
        if let Some(e) = self.limit("state", id, LIM_STATE, None) {
            return self.notice(id, e, None);
        }
        if let Some(m) = self.members.get_mut(&id) {
            m.clip = on;
        }
        self.push_roster(None);
        if on {
            for m in self
                .members
                .values()
                .filter(|m| m.id != id && m.voice.as_deref() == Some(&voice))
            {
                self.notice(m.id, &clip_notice(&name), None);
            }
        }
    }

    fn status(&mut self, id: u32, msg: &Value) {
        let st = status_of(msg);
        let Some(me) = self.me(id) else { return };
        if st == me.st {
            return;
        }
        if let Some(e) = self.limit("state", id, LIM_STATE, None) {
            return self.notice(id, e, None);
        }
        if let Some(m) = self.members.get_mut(&id) {
            m.st = st;
        }
        self.push_roster(None);
    }

    fn rename(&mut self, id: u32, msg: &Value) {
        let name = name_from(msg.get("name"));
        let Some(me) = self.who_of(id) else { return };
        let named: Vec<Named> = self
            .members
            .values()
            .map(|m| Named {
                id: m.id,
                name: m.name.clone(),
            })
            .collect();
        let ip = self.me(id).map(|m| m.ip.clone()).unwrap_or_default();
        let error =
            rename_error(&me, &name, &named).or_else(|| self.ration("rename", &ip, LIM_RENAME).map(str::to_string));
        if let Some(e) = error {
            return self.notice(id, &e, None);
        }
        let old = me.name;
        if let Some(m) = self.members.get_mut(&id) {
            m.name.clone_from(&name);
        }
        self.push_roster(None);
        let ids: Vec<u32> = self.members.keys().copied().collect();
        for m in ids {
            self.notice(m, &format!("{old} is now {name}."), None);
        }
    }

    /// MyInstants search is the one thing that waits on the network: the host answers it from `sounds_answer`.
    fn sounds(&mut self, id: u32, msg: &Value) {
        let q = plain(msg.get("q"), 50).to_lowercase();
        let ip = self.me(id).map(|m| m.ip.clone()).unwrap_or_default();
        let exempt = self.me(id).is_some_and(|m| m.admin && loopback(&m.ip));
        let error = if exempt {
            None
        } else {
            self.ration("search:sounds", &ip, LIM_SOUNDS)
                .or_else(|| self.ration("roomSearch", "sounds", LIM_ROOM_SEARCH))
        };
        match error {
            Some(e) => self.send(id, &json!({"t": "sounds", "q": q, "error": e})),
            None => self.pending_sounds.push((id, q)),
        }
    }

    /// Searches `sounds` queued for the server to run (it fetches, then calls `sounds_answer`).
    pub fn take_sounds(&mut self) -> Vec<(u32, String)> {
        std::mem::take(&mut self.pending_sounds)
    }

    pub fn sounds_answer(&mut self, id: u32, q: &str, found: Result<Vec<Value>, String>) {
        let v = match found {
            Ok(results) => json!({"t": "sounds", "q": q, "results": results}),
            Err(error) => json!({"t": "sounds", "q": q, "error": error}),
        };
        self.send(id, &v);
    }

    fn dm(&mut self, id: u32, msg: &Value) {
        let Some(me) = self.who_of(id) else { return };
        let to_id = int_of(msg.get("to"))
            .and_then(|t| u32::try_from(t).ok())
            .filter(|t| self.members.contains_key(t));
        let nonce = nonce_of(msg);
        let n = nonce.as_deref();
        let Some(to) = to_id else {
            return self.notice(id, "They aren't in the room anymore.", n);
        };
        let ip = self.me(id).map(|m| m.ip.clone()).unwrap_or_default();
        let entry = if let Some(src) = msg.get("src").filter(|s| truthy(s)) {
            if let Some(e) = self.ration("dm", &ip, LIM_MESSAGE) {
                return self.notice(id, e, n);
            }
            match forward_entry(self.source(src).as_ref(), &me, To::Member(to)) {
                Ok(e) => Some(e),
                Err(e) => return self.notice(id, &e, n),
            }
        } else {
            let e = dm_entry(msg, &me, to);
            if e.is_some()
                && let Some(err) = self.ration("dm", &ip, LIM_MESSAGE)
            {
                return self.notice(id, err, n);
            }
            e
        };
        let Some(entry) = entry else { return };
        for m in [to, id] {
            let mut v = json!({"t": "dm", "msg": entry});
            if m == id
                && let Some(n) = n
            {
                v["nonce"] = n.into();
            }
            self.send(m, &v);
        }
    }

    /// The stored message a forward copies: only from a channel that exists.
    fn source(&self, src: &Value) -> Option<Value> {
        let c = src.get("channel")?.as_str()?;
        if !self.chats(c).iter().any(|x| x == c) {
            return None;
        }
        let id = int_of(src.get("id"))?;
        self.hist(c).iter().find(|m| int_of(m.get("id")) == Some(id)).cloned()
    }

    fn sound(&mut self, id: u32, msg: &Value) {
        let Some(me) = self.me(id) else { return };
        let Some(voice) = me.voice.clone() else { return };
        let Some(sound) = self
            .board
            .iter()
            .find(|s| s.get("url") == msg.get("url") && msg.get("url").is_some())
            .cloned()
        else {
            return;
        };
        let ip = me.ip.clone();
        if let Some(e) = self.ration("sound", &ip, LIM_SOUND) {
            return self.notice(id, e, None);
        }
        let ids: Vec<u32> = self
            .members
            .values()
            .filter(|m| m.voice.as_deref() == Some(&voice))
            .map(|m| m.id)
            .collect();
        for m in ids {
            self.send(
                m,
                &json!({"t": "sound", "from": id, "name": sound.get("name"), "url": sound.get("url")}),
            );
        }
    }

    fn voice(&mut self, id: u32, msg: &Value) {
        let c = str_of(msg.get("channel"));
        let song: Vec<String> = if is_jam_voice(c) && self.chats(c).iter().any(|x| x == c) {
            vec![c[4..].to_string()]
        } else {
            vec![]
        };
        let Some(voice) = voice_of(msg, &self.voice_channels, &song) else {
            return;
        };
        if let Some(e) = self.limit("state", id, LIM_STATE, None) {
            return self.notice(id, e, None);
        }
        let Some(me) = self.me(id) else { return };
        let was = me.voice.clone();
        let there: Vec<&Member> = voice.as_ref().map_or(vec![], |v| {
            self.members
                .values()
                .filter(|m| m.id != id && m.voice.as_ref() == Some(v))
                .collect()
        });
        let click = there.iter().find_map(|m| m.click.clone()).or_else(|| {
            if voice.is_some() && there.is_empty() {
                click_back(msg.get("click"), now_ms(), id).map(Value::Object)
            } else {
                None
            }
        });
        let play = if voice.as_deref().is_some_and(is_jam_voice) {
            there
                .iter()
                .find_map(|m| m.play.clone())
                .or_else(|| if was == voice { me.play.clone() } else { None })
        } else {
            None
        };
        if let Some(m) = self.members.get_mut(&id) {
            m.voice.clone_from(&voice);
            m.click.clone_from(&click);
            m.play.clone_from(&play);
            if voice.is_none() {
                m.clip = false;
                m.mic = None;
            }
        }
        self.send(id, &click.unwrap_or_else(|| json!({"t": "click"})));
        if let Some(p) = play {
            self.send(id, &p);
        }
        let moved = voice
            .as_ref()
            .and(self.me(id))
            .and_then(|m| m.who.clone())
            .filter(|w| w.starts_with("a:"))
            .and_then(|w| {
                self.members
                    .values()
                    .find(|m| m.id != id && m.who.as_deref() == Some(&w) && m.voice.is_some())
                    .map(|m| m.id)
            });
        if let Some(o) = moved {
            if let Some(m) = self.members.get_mut(&o) {
                m.voice = None;
                m.click = None;
                m.play = None;
                m.clip = false;
                m.mic = None;
            }
            self.send(o, &json!({"t": "moved"}));
        }
        self.push_roster(if voice.is_some() { moved } else { Some(id) });
        if let Some(song) = voice
            .as_deref()
            .filter(|v| is_jam_voice(v) && was.as_deref() != Some(*v))
            .and_then(|v| v.strip_prefix("jam:"))
        {
            self.jam_voiced(id, song);
        }
    }

    fn avatar(&mut self, id: u32, msg: &Value) {
        let Some(pic) = avatar_of(msg.get("pic")) else { return };
        if self.limit("avatar", id, LIM_AVATAR, None).is_some() {
            return;
        }
        if let Some(m) = self.members.get_mut(&id) {
            m.pic.clone_from(&pic);
        }
        self.all(&json!({"t": "avatar", "id": id, "pic": pic}));
    }

    fn profile(&mut self, id: u32, msg: &Value) {
        let Some(profile) = profile_of(msg.get("profile")) else {
            return;
        };
        let profiled = self.me(id).is_some_and(|m| m.profiled);
        if self.limit("profile", id, LIM_PROFILE, None).is_some() && profiled {
            return;
        }
        if let Some(m) = self.members.get_mut(&id) {
            m.profiled = true;
            m.profile = Some(profile.clone());
        }
        self.all(&json!({"t": "profile", "id": id, "profile": profile}));
    }

    fn board_msg(&mut self, id: u32, msg: &Value) {
        let change = match self.limit("board", id, LIM_BOARD, None) {
            Some(e) => Err(e.to_string()),
            None => board_change(&self.board, msg),
        };
        match change {
            Err(e) => self.notice(id, &e, None),
            Ok(b) => {
                self.board = b;
                self.all(&json!({"t": "board", "sounds": self.board}));
            }
        }
    }

    fn emoji_msg(&mut self, id: u32, msg: &Value) {
        let admin = self.me(id).is_some_and(|m| m.admin);
        let change = match self.limit("emoji", id, LIM_EMOJI, None) {
            Some(e) => Err(e.to_string()),
            None => emoji_change(&self.emoji, msg, admin),
        };
        match change {
            Err(e) => self.notice(id, &e, None),
            Ok(l) => {
                self.emoji = l;
                self.all(&json!({"t": "emoji", "emoji": self.emoji}));
            }
        }
    }

    fn event(&mut self, id: u32, msg: &Value) {
        let Some(me) = self.who_of(id) else { return };
        let change = match self.limit("event", id, LIM_EVENT, None) {
            Some(e) => Err(e.to_string()),
            None => event_change(
                Some(&Value::Array(self.events.clone())),
                msg,
                &me,
                &EventOpts {
                    admin: me.admin,
                    voices: &self.voice_channels,
                },
                now_ms(),
            ),
        };
        match change {
            Err(e) => self.notice(id, &e, None),
            Ok(l) => {
                self.events = l;
                self.send_events_all();
            }
        }
    }

    /// Everyone's scheduled jams, each their own mine.
    fn send_events_all(&self) {
        let ev = Value::Array(self.events.clone());
        let ids: Vec<u32> = self.members.keys().copied().collect();
        for m in ids {
            if let Some(who) = self.who_of(m) {
                let (events, mine) = events_for(Some(&ev), &who);
                self.send(m, &json!({"t": "events", "events": events, "mine": mine}));
            }
        }
    }

    // ---------- chat
    fn save_chat(&mut self, mut entry: chat::Obj) -> Value {
        entry.insert("id".into(), self.next_msg.into());
        self.next_msg += 1;
        let channel = str_of(entry.get("channel")).to_string();
        let entry = Value::Object(entry);
        let h = self.hist_mut(&channel);
        h.push(entry.clone());
        let n = h.len();
        let mut kept = Vec::with_capacity(n.min(KEEP + 1));
        let mut trimmed = vec![];
        for (i, m) in std::mem::take(h).into_iter().enumerate() {
            if i + KEEP >= n || m.get("pinned").is_some_and(truthy) {
                kept.push(m);
            } else {
                trimmed.push(m);
            }
        }
        // the newest PIC_KEEP pictures' previews kept
        let mut pics = 0;
        for m in kept.iter_mut().rev() {
            if m.get("image").is_some_and(truthy) {
                pics += 1;
                if pics > PIC_KEEP
                    && let Some(o) = m.as_object_mut()
                {
                    o.remove("image");
                    o.remove("w");
                    o.remove("h");
                }
            }
        }
        *self.hist_mut(&channel) = kept;
        self.free_riffs(&trimmed);
        entry
    }

    /// A new chat message, stored then sent to everyone; the sender alone gets its nonce.
    pub(crate) fn post(&mut self, entry: chat::Obj, from: Option<u32>, nonce: Option<&str>, fx: &[Value]) {
        let e = self.save_chat(entry);
        let mut out = json!({"t": "chat", "msg": shown(&e)});
        if !fx.is_empty() {
            out["fx"] = fx.to_vec().into();
        }
        let mut mine = out.clone();
        if let Some(n) = nonce {
            mine["nonce"] = n.into();
        }
        let ids: Vec<u32> = self.members.keys().copied().collect();
        for m in ids {
            self.send(m, if Some(m) == from { &mine } else { &out });
        }
    }

    fn chat(&mut self, id: u32, msg: &Value) {
        let Some(me) = self.who_of(id) else { return };
        if !is_chat(msg, &self.chats_of(msg)) {
            return;
        }
        let nonce = nonce_of(msg);
        if let Some(e) = self.limit("chat", id, LIM_MESSAGE, None) {
            return self.notice(id, e, nonce.as_deref());
        }
        let baby = self.baby();
        let entry = chat_entry(msg, &me, baby.as_ref());
        let fx = text::magic_fx(msg.get("text"), &self.magic);
        self.post(entry, Some(id), nonce.as_deref(), &fx);
    }

    fn forward(&mut self, id: u32, msg: &Value) {
        let Some(me) = self.who_of(id) else { return };
        let c = str_of(msg.get("channel")).to_string();
        if !self.chats(&c).contains(&c) {
            return self.notice(id, "That channel is gone.", None);
        }
        if let Some(e) = self.limit("chat", id, LIM_MESSAGE, None) {
            return self.notice(id, e, None);
        }
        let src = msg.get("src").and_then(|s| self.source(s));
        match forward_entry(src.as_ref(), &me, To::Channel(&c)) {
            Ok(e) => self.post(e, None, None, &[]),
            Err(e) => self.notice(id, &e, None),
        }
    }

    fn change(&mut self, id: u32, msg: &Value) {
        let Some(me) = self.who_of(id) else { return };
        if !is_message_change(msg, &self.chats_of(msg)) {
            return;
        }
        if let Some(e) = self.limit("change", id, LIM_CHANGE, None) {
            return self.notice(id, e, None);
        }
        let custom: Vec<String> = if str_of(msg.get("emoji")).starts_with(':') {
            self.emoji
                .iter()
                .filter_map(|e| e.get("name").and_then(Value::as_str).map(str::to_string))
                .collect()
        } else {
            vec![]
        };
        let channel = str_of(msg.get("channel")).to_string();
        let mid = int_of(msg.get("id"));
        let stored = self.hist(&channel).iter().find(|m| int_of(m.get("id")) == mid).cloned();
        let pins = self
            .hist(&channel)
            .iter()
            .filter(|m| m.get("pinned").is_some_and(truthy))
            .count();
        let baby = if str_of(msg.get("t")) == "edit" {
            self.baby()
        } else {
            None
        };
        match message_change(stored.as_ref(), msg, &me, &|| pins, &custom, baby.as_ref()) {
            Changed::Error(e) => self.notice(id, &e, None),
            Changed::Entry { entry, freed, .. } => {
                if let Some(i) = self.hist(&channel).iter().position(|m| int_of(m.get("id")) == mid) {
                    self.hist_mut(&channel)[i] = entry.clone();
                }
                self.all(&json!({"t": "update", "msg": shown(&entry)}));
                self.free_blobs(&freed);
            }
        }
    }

    fn pins(&mut self, id: u32, msg: &Value) {
        let c = str_of(msg.get("channel"));
        if !self.chats(c).iter().any(|x| x == c) {
            return;
        }
        if let Some(e) = self.limit("change", id, LIM_CHANGE, None) {
            return self.notice(id, e, None);
        }
        let msgs: Vec<Value> = self
            .hist(c)
            .iter()
            .filter(|m| m.get("pinned").is_some_and(truthy))
            .map(|m| {
                let mut m = shown(m);
                if let Some(o) = m.as_object_mut() {
                    for k in ["image", "w", "h"] {
                        o.remove(k);
                    }
                }
                m
            })
            .collect();
        self.send(id, &json!({"t": "pins", "channel": c, "msgs": msgs}));
    }

    fn search(&mut self, id: u32, msg: &Value) {
        let Some(spec) = text::search_spec(msg) else { return };
        let ip = self.me(id).map(|m| m.ip.clone()).unwrap_or_default();
        let exempt = self.me(id).is_some_and(|m| m.admin && loopback(&m.ip));
        let q = str_of(spec.get("q")).to_string();
        if !exempt && let Some(e) = self.ration("search:chat", &ip, LIM_SEARCH) {
            return self.send(id, &json!({"t": "search", "q": q, "error": e}));
        }
        let mut hits: Vec<&Value> = self
            .history
            .iter()
            .flat_map(|(_, m)| m.iter())
            .filter(|e| text::search_match(&spec, e))
            .collect();
        hits.sort_by(|a, b| {
            b.get("ts")
                .and_then(Value::as_f64)
                .partial_cmp(&a.get("ts").and_then(Value::as_f64))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let results: Vec<Value> = hits.into_iter().take(text::SEARCH_MAX).map(text::search_hit).collect();
        self.send(id, &json!({"t": "search", "q": q, "results": results}));
    }

    fn read(&mut self, id: u32, msg: &Value) {
        let Some(me) = self.me(id) else { return };
        let Some(who) = me.who.clone() else { return };
        if self.limit("change", id, LIM_CHANGE, None).is_some() {
            return;
        }
        let channels = self.texts();
        let live: Vec<String> = self.history.iter().map(|(c, _)| c.clone()).collect();
        let songs = self.song_ids();
        let ok = |c: &str| {
            channels.iter().any(|x| x == c)
                || (is_jam_voice(c) && songs.iter().any(|s| s == &c[4..]) && live.iter().any(|x| x == c))
        };
        let got = newer_reads(self.reads.get(&who), reads_of(msg.get("reads"), &ok, now_ms()));
        if got.is_empty() {
            return;
        }
        let entry = self.reads.entry(who.clone()).or_default();
        for (c, ts) in &got {
            entry.insert(c.clone(), *ts);
        }
        let got: chat::Obj = got.into_iter().map(|(c, t)| (c, t.into())).collect();
        for m in self
            .members
            .values()
            .filter(|m| m.id != id && m.who.as_deref() == Some(&who))
        {
            self.send(m.id, &json!({"t": "read", "reads": got}));
        }
    }

    // ---------- admin
    fn admin(&mut self, id: u32, msg: &Value) {
        let Some(me) = self.who_of(id) else { return };
        let d = str_of(msg.get("do")).to_string();
        let known = [
            "kick",
            "ban",
            "unban",
            "admin",
            "unadmin",
            "newchannel",
            "deletechannel",
            "deleteroom",
            "topic",
            "newvoice",
            "deletevoice",
            "renamechannel",
            "renamevoice",
            "disconnect",
            "open",
            "ee",
            "magic",
            "babytalk",
            "roomname",
            "roompic",
        ];
        if !known.contains(&d.as_str()) {
            // the server's own: access, invites, revoke, revokeall, password, claim
            if !me.admin {
                return self.notice(id, "Only room admins can do that.", None);
            }
            let text = match d.as_str() {
                "access" | "invites" | "revoke" | "revokeall" => HOSTED_ACCESS,
                "password" => "Change a hosted room's password in the host's app.",
                "claim" => "The host is the admin here.",
                _ => "Unknown command.",
            };
            return self.notice(id, text, None);
        }
        let them = int_of(msg.get("id"))
            .and_then(|t| u32::try_from(t).ok())
            .and_then(|t| self.me(t))
            .map(|m| Target {
                id: m.id,
                admin: m.admin,
            });
        let same_ip = || {
            let t = them.as_ref().and_then(|t| self.me(t.id));
            t.zip(self.me(id)).is_some_and(|(t, m)| t.ip == m.ip)
        };
        let error = admin_error(&me, msg, them.as_ref()).or_else(|| {
            (d == "ban" && same_ip()).then(|| "They share your internet connection: kick them instead.".to_string())
        });
        if let Some(e) = error {
            return self.notice(id, &e, None);
        }
        let all_notice = |s: &Self, t: String| s.all(&json!({"t": "notice", "text": t}));
        match d.as_str() {
            "kick" | "ban" => {
                let Some(t) = them.map(|t| t.id) else { return };
                if d == "ban"
                    && let Some(ip) = self.me(t).map(|m| m.ip.clone())
                {
                    self.bans.insert(ip);
                }
                let name = self.me(t).map(|m| m.name.clone()).unwrap_or_default();
                self.remove(t, &format!("{} removed you from the room.", me.name));
                self.push_roster(Some(t));
                all_notice(
                    self,
                    format!("{} {} {name}.", me.name, if d == "ban" { "banned" } else { "removed" }),
                );
            }
            "renamechannel" | "renamevoice" => self.rename_channel(id, &me, msg),
            "disconnect" => {
                let Some(t) = them.map(|t| t.id) else { return };
                self.disconnect(id, &me, t);
            }
            "unban" => {
                self.bans.clear();
                self.notice(id, "Everyone banned can join again.", None);
            }
            "admin" | "unadmin" => {
                let Some(t) = them.map(|t| t.id) else { return };
                let on = d == "admin";
                if let Some(m) = self.members.get_mut(&t) {
                    m.admin = on;
                }
                self.push_roster(None);
                let name = self.me(t).map(|m| m.name.clone()).unwrap_or_default();
                all_notice(
                    self,
                    format!(
                        "{name} {}.",
                        if on { "is now an admin" } else { "is no longer an admin" }
                    ),
                );
            }
            "newchannel" | "deletechannel" => self.text_channel(id, &me, msg),
            "newvoice" | "deletevoice" => self.voice_channel(id, &me, msg),
            "roomname" | "roompic" => self.set_look(id, &me.name, msg),
            "deleteroom" => {
                if let Some(why) = self.destroy(id, &format!("{} deleted the room.", me.name)) {
                    self.notice(id, &why, None);
                }
            }
            "topic" => {
                let channels = self.texts();
                match topic_change(&channels, &self.topics, msg) {
                    Err(e) => self.notice(id, &e, None),
                    Ok(c) => {
                        self.topics = c.topics;
                        self.all(&json!({"t": "channels", "channels": channels, "topics": self.topics}));
                        all_notice(
                            self,
                            format!(
                                "{} {} the topic of #{}.",
                                me.name,
                                if c.text.is_empty() { "cleared" } else { "set" },
                                c.name
                            ),
                        );
                    }
                }
            }
            "open" => {
                let open = msg.get("open").and_then(Value::as_bool) == Some(true);
                self.open = open;
                self.all(&json!({"t": "open", "open": open}));
                all_notice(self, open_notice(&me.name, open));
            }
            "ee" => {
                let r = match self.limit("ee", id, LIM_EE, None) {
                    Some(e) => Err(e.to_string()),
                    None => text::ee_change(&self.ee, msg),
                };
                match r {
                    Err(e) => self.notice(id, &e, None),
                    Ok((list, t)) => {
                        self.ee = list;
                        self.all(&json!({"t": "ee", "ee": self.ee}));
                        self.notice(id, &t, None);
                    }
                }
            }
            "magic" => {
                if str_of(msg.get("op")) == "get" {
                    return self.send(id, &json!({"t": "magic", "magic": text::magic_of(Some(&self.magic))}));
                }
                let r = match self.limit("magic", id, LIM_MAGIC, None) {
                    Some(e) => Err(e.to_string()),
                    None => text::magic_change(&text::magic_of(Some(&self.magic)), msg),
                };
                match r {
                    Err(e) => self.notice(id, &e, None),
                    Ok(m) => {
                        self.magic = m.clone();
                        for a in self.members.values().filter(|m| m.admin) {
                            self.send(a.id, &json!({"t": "magic", "magic": m}));
                        }
                    }
                }
            }
            "babytalk" => {
                if let Some(e) = self.limit("babytalk", id, LIM_BABYTALK, None) {
                    return self.notice(id, e, None);
                }
                let seed = if msg.get("on").and_then(Value::as_bool) == Some(true) {
                    text::baby_seed()
                } else {
                    0
                };
                self.babytalk = seed;
                let mut v = json!({"t": "babytalk", "on": seed != 0});
                if seed != 0 {
                    v["seed"] = seed.into();
                }
                self.all(&v);
                all_notice(self, text::baby_notice(&me.name, seed != 0));
            }
            _ => {}
        }
    }

    /// Out now: told why, its socket closed, its resume forgotten.
    fn remove(&mut self, id: u32, why: &str) {
        if let Some(m) = self.members.remove(&id) {
            m.text(wire(&json!({"t": "error", "msg": why})));
            let _ = m.tx.send(Out::Close);
            self.resumes.retain(|(i, _)| *i != id);
            self.forget(id);
        }
    }

    fn text_channel(&mut self, id: u32, me: &Who, msg: &Value) {
        let channels = self.texts();
        let c = match channel_change(&channels, msg) {
            Err(e) => return self.notice(id, &e, None),
            Ok(c) => c,
        };
        let gone = (str_of(msg.get("do")) == "deletechannel").then(|| c.name.clone());
        if let Some(g) = &gone
            && let Some(i) = self.history.iter().position(|(k, _)| k == g)
        {
            let (_, msgs) = self.history.remove(i);
            self.free_riffs(&msgs);
        }
        let songs: Vec<(String, Vec<Value>)> = self.history.iter().filter(|(k, _)| is_jam_voice(k)).cloned().collect();
        let mut next: Vec<(String, Vec<Value>)> = c
            .channels
            .iter()
            .map(|ch| (ch.clone(), self.hist(ch).to_vec()))
            .collect();
        next.extend(songs);
        self.history = next;
        if let Some(g) = &gone {
            self.topics.remove(g);
        }
        self.all(&json!({"t": "channels", "channels": c.channels, "topics": self.topics}));
        self.all(&json!({"t": "notice", "text": format!("{} {} #{}.", me.name, if gone.is_some() { "deleted" } else { "added" }, c.name)}));
    }

    fn voice_channel(&mut self, id: u32, me: &Who, msg: &Value) {
        let c = match channel_change(&self.voice_channels, msg) {
            Err(e) => return self.notice(id, &e, None),
            Ok(c) => c,
        };
        self.voice_channels.clone_from(&c.channels);
        for m in self
            .members
            .values_mut()
            .filter(|m| m.voice.as_deref() == Some(&c.name))
        {
            out_of_voice(m);
        }
        self.all(&json!({"t": "voiceChannels", "voiceChannels": c.channels}));
        let del = str_of(msg.get("do")) == "deletevoice";
        if del {
            self.push_roster(None);
        }
        self.all(&json!({"t": "notice", "text": format!("{} {} 🔊 {}.", me.name, if del { "deleted" } else { "added" }, c.name)}));
    }

    /// The Danger zone: everything the room keeps goes, and everyone is out. Only the host's own app may.
    fn destroy(&mut self, id: u32, why: &str) -> Option<String> {
        let m = self.me(id)?;
        if !(m.admin && loopback(&m.ip)) {
            return Some("Only the host can delete a hosted room.".into());
        }
        self.erase();
        let v = json!({"t": "error", "msg": why, "code": "deleted"});
        for m in self.members.values() {
            m.text(wire(&v));
            let _ = m.tx.send(Out::Close);
        }
        self.members.clear();
        None
    }

    /// Everything the room keeps goes; it starts again from nothing (its password is the host's setting).
    fn erase(&mut self) {
        self.tickets.clear();
        self.landed.clear();
        self.landed_order.clear();
        self.history = CHANNELS.iter().map(|c| ((*c).to_string(), vec![])).collect();
        self.jams.clear();
        self.voice_channels = VOICE_CHANNELS.iter().map(|c| (*c).to_string()).collect();
        self.topics.clear();
        self.board.clear();
        self.emoji.clear();
        self.title.clear();
        self.icon.clear();
        self.events.clear();
        self.ee.clear();
        self.magic = text::magic_of(None);
        self.babytalk = 0;
        self.open = false;
        self.reads.clear();
        self.bans.clear();
        self.jam_dir_gone = true;
        self.jam_gen += 1;
        self.resumes.clear();
        self.fails.clear();
        self.writes.clear();
    }

    // ---------- jam room
    fn jam(&mut self, id: u32, msg: &Value) {
        self.jam_message(id, msg);
    }
}

fn out_of_voice(m: &mut Member) {
    m.voice = None;
    m.click = None;
    m.play = None;
    m.clip = false;
    m.mic = None;
}

fn history_obj(h: Vec<(String, Vec<Value>)>) -> Value {
    Value::Object(h.into_iter().map(|(c, m)| (c, Value::Array(m))).collect())
}

mod admin;
mod jamroom;
pub use jamroom::{HttpEvent, TicketAnswer};

impl Room {
    /// Quitting: sockets closed.
    pub fn shutdown(&mut self) {
        for c in self.conns.values() {
            let _ = c.tx.send(Out::Kill);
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
