//! Connections in and out: their frames, rations and idle sweeps.

use serde_json::{Value, json};

use super::{
    ADDR_WRITES, Conn, DAY_MS, FREE, IDLE_MS, Line, ROOM_IDLE_MS, Room, WAITING_MAX, WRITES, WRITES_FULL, hash,
    loopback,
};
use crate::rules::{chat::*, str_of};
use subtle::ConstantTimeEq;

/// What a member says that nothing keeps, so no save follows. Anything not listed here is saved after.
const UNSAVED: [&str; 19] = [
    "voice", "mic", "clip", "status", "signal", "ring", "sound", "sounds", "time", "click", "play", "typing", "dm",
    "pins", "search", "songNews", "jamDrag", "gifs", "preview",
];

impl Room {
    // ---------- sockets
    pub fn open_conn(&mut self, conn: u64, ip: String, host: String, tx: Line) {
        // a stranger can't hold thousands of sockets open without a password
        if !loopback(&ip) && self.conns.values().filter(|c| c.ip == ip && !c.joined).count() >= WAITING_MAX {
            tx.kill();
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

    /// This socket is a member's.
    pub fn is_in(&self, conn: u64) -> bool {
        self.conns.get(&conn).is_some_and(|c| c.member.is_some())
    }

    /// How many are in the room.
    pub(crate) fn people(&self) -> usize {
        self.members.len()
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
                c.tx.kill();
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
    pub(super) fn expire_idle(&mut self) {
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
            c.tx.close();
        }
        self.erase();
    }

    /// An address's write budget today (worker.ts spend): `cost` more, or why not.
    pub(super) fn spend(&mut self, ip: &str, cost: u32) -> Option<&'static str> {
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

    pub(super) fn forget(&mut self, id: u32) {
        let key = id.to_string();
        for kind in ["time", "signal", "typing", "open", "news", "jamDrag"] {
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
            c.tx.text("pong".into());
            return;
        }
        let Ok(msg) = serde_json::from_str::<Value>(raw) else {
            return;
        };
        if !msg.is_object() {
            return;
        }
        match self.conns.get(&conn).and_then(|c| c.member) {
            None => {
                self.join(conn, &msg);
                self.dirty |= self.is_in(conn); // its last join is saved
            }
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
                let t = str_of(msg.get("t"));
                let get = matches!((t, str_of(msg.get("do"))), ("sticker", "get") | ("jam", "open"));
                // a line it leaves in a song's chat marks itself (save_chat)
                self.dirty |= !(get || UNSAVED.contains(&t));
            }
        }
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

    pub(super) fn resume_ok(&self, asked: Option<&Value>) -> Option<u32> {
        let (id, secret) = resume_of(asked)?;
        let (_, h) = self.resumes.iter().find(|(i, _)| *i == id)?;
        bool::from(hash(&secret).ct_eq(h)).then_some(id)
    }
}
