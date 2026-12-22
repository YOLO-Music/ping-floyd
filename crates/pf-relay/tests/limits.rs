//! Rows 346 and 347 on the room host, as the room server (worker.ts) does them: a room nobody joins for 90 days is
//! deleted; each address has a daily write budget, keyed on lockoutKey (a global IPv6 address by its /64). The room is
//! driven directly with its own clock.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use std::sync::atomic::{AtomicU64, Ordering};

use pf_relay::{
    room::{ADDR_WRITES, Config, Out, ROOM_IDLE_MS, Room, WRITES_FULL},
    rules::chat::lockout_key,
};
use serde_json::{Value, json};
use tokio::sync::mpsc;

const DAY: u64 = 86_400_000;

// one clock per test (they run in parallel), each a static the room's fn reads
macro_rules! clock {
    ($name:ident) => {
        static $name: AtomicU64 = AtomicU64::new(1_800_000_000_000);
    };
}

fn room(clock: fn() -> u64) -> Room {
    let mut r = Room::new(
        &Config {
            password: "pw".into(),
            data_file: std::env::temp_dir().join("pf-limits-unused").join("chat.json"),
        },
        None,
    );
    r.clock = clock;
    r
}

type Rx = mpsc::UnboundedReceiver<Out>;

fn conn(r: &mut Room, n: u64, ip: &str) -> Rx {
    let (tx, rx) = mpsc::unbounded_channel();
    r.open_conn(n, ip.into(), "h:1".into(), tx);
    rx
}

fn drain(rx: &mut Rx) -> Vec<Value> {
    let mut v = vec![];
    while let Ok(o) = rx.try_recv() {
        if let Out::Text(t) = o {
            v.push(serde_json::from_str(&t).unwrap());
        }
    }
    v
}

fn closed(rx: &mut Rx) -> bool {
    let mut c = false;
    while let Ok(o) = rx.try_recv() {
        c |= matches!(o, Out::Close | Out::Kill);
    }
    c
}

fn join(r: &mut Room, n: u64, name: &str, pw: &str) {
    r.frame(n, &json!({"t": "join", "name": name, "password": pw}).to_string());
}

fn chat(r: &mut Room, n: u64, text: &str) {
    r.frame(n, &json!({"t": "chat", "channel": "general", "text": text}).to_string());
}

fn general(r: &Room) -> Value {
    serde_json::from_str::<Value>(&r.snapshot()).unwrap()["general"].clone()
}

#[test]
fn a_room_nobody_joins_for_90_days_is_deleted() {
    clock!(T);
    let now = || T.load(Ordering::Relaxed);
    let mut r = room(now);
    let mut a = conn(&mut r, 1, "10.0.0.1");
    join(&mut r, 1, "ann", "pw");
    chat(&mut r, 1, "remember me");
    r.close_conn(1);
    drop(a.try_recv());
    let mut lurker = conn(&mut r, 2, "198.51.100.7"); // never joins
    T.fetch_add(ROOM_IDLE_MS - 1, Ordering::Relaxed);
    r.sweep();
    assert_eq!(general(&r)[0]["text"], "remember me", "a day short: kept");
    T.fetch_add(1, Ordering::Relaxed);
    r.sweep();
    assert_eq!(general(&r), json!([]), "90 days: deleted");
    assert!(closed(&mut lurker), "a stranger's socket goes with it");
    assert!(r.take_jam_dir_gone(), "its songs' audio too");
    // the next join starts a new room, and its 90 days
    let mut b = conn(&mut r, 3, "10.0.0.2");
    join(&mut r, 3, "bob", "pw");
    assert!(drain(&mut b).iter().any(|m| m["t"] == "welcome"));
}

#[test]
fn a_member_here_keeps_the_room_and_a_join_restarts_its_90_days() {
    clock!(T);
    let now = || T.load(Ordering::Relaxed);
    let mut r = room(now);
    let _a = conn(&mut r, 1, "10.0.0.1");
    join(&mut r, 1, "ann", "pw");
    chat(&mut r, 1, "still here");
    T.fetch_add(ROOM_IDLE_MS + DAY, Ordering::Relaxed);
    r.sweep();
    assert_eq!(general(&r)[0]["text"], "still here", "a member is in it");
    r.close_conn(1);
    T.fetch_add(ROOM_IDLE_MS - DAY, Ordering::Relaxed);
    r.sweep();
    assert_eq!(
        general(&r)[0]["text"],
        "still here",
        "its 90 days ran again from the sweep that found her"
    );
    let _b = conn(&mut r, 2, "10.0.0.2");
    join(&mut r, 2, "bob", "pw");
    r.close_conn(2);
    T.fetch_add(ROOM_IDLE_MS - 1, Ordering::Relaxed);
    r.sweep();
    assert_eq!(general(&r)[0]["text"], "still here", "bob's join restarted them");
}

#[test]
fn a_stored_room_past_its_90_days_opens_empty() {
    let old = json!({"general": [{"id": 1, "from": 1, "text": "old"}], "random": [], "!lastJoin": 5});
    let r = Room::new(
        &Config {
            password: "pw".into(),
            data_file: std::env::temp_dir().join("pf-limits-unused").join("chat.json"),
        },
        Some(old),
    );
    assert_eq!(general(&r), json!([]));
    assert!(r.dirty, "saved empty at once");
    // one from before `!lastJoin` starts its 90 days now
    let before = json!({"general": [{"id": 1, "from": 1, "text": "kept"}], "random": []});
    let r = Room::new(
        &Config {
            password: "pw".into(),
            data_file: std::env::temp_dir().join("pf-limits-unused").join("chat.json"),
        },
        Some(before),
    );
    assert_eq!(general(&r)[0]["text"], "kept");
}

/// A ban follows the person (#495), as the room server's: their `who` from any address, kept across a restart. Nobody
/// else is refused, and a file from before still loads.
#[test]
fn a_ban_follows_the_person() {
    clock!(T);
    let now = || T.load(Ordering::Relaxed);
    let said = |r: &mut Room, n: u64, ip: &str, key: Option<&str>, more: Value| {
        let mut rx = conn(r, n, ip);
        let mut m = json!({"t": "join", "name": format!("p{n}"), "password": "pw", "ownerKey": key});
        m.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        r.frame(n, &m.to_string());
        (drain(&mut rx).into_iter())
            .find(|m| m["t"] == "welcome" || m["t"] == "error")
            .unwrap()
    };
    let banned = |v: &Value| v["msg"] == "You are banned from this room.";
    let (bob, cat) = (Some("bob-owner-key-0123456789"), Some("cat-owner-key-0123456789"));
    let none = || json!({});
    let mut r = room(now);
    said(&mut r, 1, "127.0.0.1", Some("ann-owner-key-0123456789"), none());
    let phone = said(&mut r, 2, "10.0.0.6", bob, none());
    r.close_conn(2);
    let resume = json!({"resume": {"id": phone["id"], "secret": phone["resume"]}});
    let ban = |r: &mut Room, id: &Value| r.frame(1, &json!({"t": "admin", "do": "ban", "id": id}).to_string());
    let his = said(&mut r, 3, "10.0.0.2", bob, none());
    ban(&mut r, &his["id"]);
    let old = said(&mut r, 4, "10.0.0.4", None, none());
    ban(&mut r, &old["id"]); // no key: by address only

    let saved = serde_json::from_str::<Value>(&r.snapshot()).unwrap();
    let mut again = Room::new(
        &Config {
            password: "pw".into(),
            data_file: std::env::temp_dir().join("pf-limits-unused").join("chat.json"),
        },
        Some(saved),
    );
    again.clock = now;
    said(&mut again, 1, "127.0.0.1", Some("ann-owner-key-0123456789"), none());
    for r in [&mut r, &mut again] {
        r.frame(1, &json!({"t": "admin", "do": "open", "open": true}).to_string());
        assert!(banned(&said(r, 10, "10.0.0.2", cat, none())), "the address, as before");
        for more in [
            none(),
            json!({"lite": {}}),
            resume.clone(),
            json!({"who": "g:0123456789abcdef"}),
        ] {
            assert!(banned(&said(r, 11, "10.0.0.6", bob, more.clone())), "{more}");
        }
        assert_eq!(
            said(r, 12, "10.0.0.6", cat, none())["t"],
            "welcome",
            "someone else there"
        );
        assert_eq!(said(r, 13, "10.0.0.7", None, none())["t"], "welcome", "no key");
        r.frame(1, &json!({"t": "admin", "do": "unban"}).to_string());
        assert_eq!(said(r, 14, "10.0.0.8", bob, none())["t"], "welcome");
    }
    let before = json!({"general": [], "random": [], "!bans": ["10.0.0.9"]});
    let mut r = Room::new(
        &Config {
            password: "pw".into(),
            data_file: std::env::temp_dir().join("pf-limits-unused").join("chat.json"),
        },
        Some(before),
    );
    r.clock = now;
    assert!(banned(&said(&mut r, 1, "10.0.0.9", bob, none())));
    assert_eq!(said(&mut r, 2, "10.0.0.2", bob, none())["t"], "welcome");
}

/// `ADDR_WRITES` a UTC day per address: a join is one, a wrong password ten; then a write gets the notice (a read
/// nothing, a jam upload its ticket's error), a non-writing message still works, and at 00:00 UTC it all works again.
#[test]
fn the_daily_write_cap() {
    clock!(T);
    let now = || T.load(Ordering::Relaxed);
    T.store(1_800_000_000_000 / DAY * DAY + 1000, Ordering::Relaxed); // just after 00:00 UTC
    let mut r = room(now);
    let mut a = conn(&mut r, 1, "10.0.0.1");
    join(&mut r, 1, "ann", "pw"); // 1
    let mut bad = conn(&mut r, 2, "10.0.0.1");
    join(&mut r, 2, "mallory", "nope"); // 11
    assert!(drain(&mut bad).iter().any(|m| m["msg"] == "Wrong password"));
    for _ in 0..ADDR_WRITES - 12 {
        r.frame(1, &json!({"t": "read", "reads": {}}).to_string());
    }
    chat(&mut r, 1, "the last one"); // ADDR_WRITES
    drain(&mut a);
    chat(&mut r, 1, "one too many");
    let got = drain(&mut a);
    assert!(
        got.iter().any(|m| m["t"] == "notice" && m["text"] == WRITES_FULL),
        "{got:?}"
    );
    assert!(!got.iter().any(|m| m["t"] == "chat"));
    assert_eq!(general(&r).as_array().unwrap().len(), 1);
    r.frame(1, &json!({"t": "read", "reads": {}}).to_string());
    r.frame(1, &json!({"t": "jam", "do": "upload", "req": 7}).to_string());
    r.frame(
        1,
        &json!({"t": "chat", "channel": "general", "text": "x", "nonce": "n1"}).to_string(),
    );
    let got = drain(&mut a);
    assert_eq!(got.len(), 2, "a read says nothing: {got:?}");
    assert_eq!(got[0], json!({"t": "jamTicket", "req": 7, "error": WRITES_FULL}));
    assert_eq!(got[1]["nonce"], "n1");
    r.frame(1, &json!({"t": "time", "c": 1.0}).to_string()); // writes nothing: still answered
    assert!(drain(&mut a).iter().any(|m| m["t"] == "time"));
    // a new join from there is refused too
    let mut late = conn(&mut r, 3, "10.0.0.1");
    join(&mut r, 3, "late", "pw");
    assert!(drain(&mut late).iter().any(|m| m["msg"] == WRITES_FULL));
    // another address has its own budget
    let mut b = conn(&mut r, 4, "10.0.0.2");
    join(&mut r, 4, "bob", "pw");
    chat(&mut r, 4, "mine");
    assert!(drain(&mut b).iter().any(|m| m["t"] == "chat"));
    // a new UTC day
    T.fetch_add(DAY, Ordering::Relaxed);
    r.sweep();
    chat(&mut r, 1, "tomorrow");
    assert!(drain(&mut a).iter().any(|m| m["t"] == "chat"));
}

/// The host's own app (its loopback admin) is exempt, as from every limit; a loopback member made non-admin isn't.
#[test]
fn the_hosts_own_app_is_exempt_from_the_cap() {
    clock!(T);
    let now = || T.load(Ordering::Relaxed);
    let mut r = room(now);
    let mut a = conn(&mut r, 1, "127.0.0.1");
    join(&mut r, 1, "host", "pw");
    let mut b = conn(&mut r, 2, "127.0.0.1");
    join(&mut r, 2, "bob", "pw");
    let id = drain(&mut b).iter().find(|m| m["t"] == "welcome").unwrap()["id"].clone();
    r.frame(1, &json!({"t": "admin", "do": "unadmin", "id": id}).to_string());
    for _ in 0..ADDR_WRITES {
        r.frame(1, &json!({"t": "read", "reads": {}}).to_string());
        r.frame(2, &json!({"t": "read", "reads": {}}).to_string());
    }
    drain(&mut a);
    drain(&mut b);
    chat(&mut r, 1, "host");
    assert!(drain(&mut a).iter().any(|m| m["t"] == "chat"));
    chat(&mut r, 2, "bob");
    assert!(drain(&mut b).iter().any(|m| m["text"] == WRITES_FULL));
}

/// lockoutKey: a global IPv6 address counts by its /64 (one home line), so two addresses in it share one budget;
/// IPv4 (also as `::ffff:`), a ULA (Tailscale) and loopback count per address.
#[test]
fn ipv6_counts_by_its_64() {
    let k = |s: &str| lockout_key(s.parse().unwrap());
    let (one, two) = (k("2001:db8:1:2::5"), k("2001:db8:1:2:ffff:ffff:ffff:1"));
    assert_eq!(one, "2001:db8:1:2::/64");
    assert_eq!(one, two);
    assert_ne!(one, k("2001:db8:1:3::5"));
    assert_eq!(k("::ffff:203.0.113.9"), "203.0.113.9");
    assert_ne!(k("fd7a:115c:a1e0::1"), k("fd7a:115c:a1e0::2"));
    assert_eq!(k("::1"), "::1");

    clock!(T);
    let now = || T.load(Ordering::Relaxed);
    let mut r = room(now);
    let mut a = conn(&mut r, 1, &one);
    join(&mut r, 1, "ann", "pw");
    for _ in 0..ADDR_WRITES - 1 {
        r.frame(1, &json!({"t": "read", "reads": {}}).to_string());
    }
    let mut b = conn(&mut r, 2, &two);
    join(&mut r, 2, "bob", "pw");
    assert!(
        drain(&mut b).iter().any(|m| m["msg"] == WRITES_FULL),
        "the same /64: one budget"
    );
    drain(&mut a);
}
