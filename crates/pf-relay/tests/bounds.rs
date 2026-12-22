//! What one address or one member can make the room host hold: messages waiting in and out, connections, odd stored
//! entries, uploads, and a disk that stops taking saves (#1448).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::many_single_char_names)]
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use pf_relay::{
    Options, Relay,
    room::{BACKLOG_MAX, Config, LineRx, Out, Room, line},
};
use serde_json::{Value, json};
use tokio_tungstenite::{connect_async, tungstenite::Message};

fn room(loaded: Option<Value>) -> Room {
    Room::new(
        &Config {
            password: "pw".into(),
            data_file: std::env::temp_dir().join("pf-bounds-unused").join("chat.json"),
        },
        loaded,
    )
}

fn conn(r: &mut Room, n: u64, ip: &str) -> LineRx {
    let (tx, rx) = line();
    r.open_conn(n, ip.into(), "h:1".into(), tx);
    rx
}

fn drain(rx: &mut LineRx) -> Vec<Value> {
    let mut v = vec![];
    while let Some(o) = rx.try_recv() {
        if let Out::Text(t) = o {
            v.push(serde_json::from_str(&t).unwrap());
        }
    }
    v
}

fn say(r: &mut Room, n: u64, v: &Value) {
    r.frame(n, &v.to_string());
}

/// Joins as `name`; its welcome.
fn join(r: &mut Room, n: u64, rx: &mut LineRx, name: &str, resume: Option<&Value>) -> Option<Value> {
    let mut m = json!({"t": "join", "name": name, "password": "pw"});
    if let Some(w) = resume {
        m["resume"] = json!({"id": w["id"], "secret": w["resume"]});
    }
    say(r, n, &m);
    drain(rx).into_iter().find(|m| m["t"] == "welcome")
}

#[test]
fn a_stored_message_nobody_can_read_keeps_nobody_out() {
    let m = |id: u64, reply: Value| json!({"id": id, "channel": "general", "from": 1, "name": "ann", "text": "hi", "ts": 1_800_000_000_000_u64, "reply": reply});
    let far = json!({"id": 5_000_000_000_u64, "name": "x", "text": "y"});
    let fine = json!({"id": 1, "name": "x", "text": "y"});
    let mut r = room(Some(json!({"general": [m(1, far.clone()), m(2, fine)], "random": []})));
    let mut a = conn(&mut r, 1, "10.0.0.1");
    let w = join(&mut r, 1, &mut a, "ann", None).expect("the room opens");
    let h = w["history"]["general"].as_array().unwrap();
    assert_eq!((h.len(), &h[0]["id"]), (1, &json!(2)));
    // and no new one is stored: the message stays, without what it answered
    say(
        &mut r,
        1,
        &json!({"t": "chat", "channel": "general", "text": "new", "reply": far}),
    );
    let got = drain(&mut a).into_iter().find(|m| m["t"] == "chat").unwrap();
    assert_eq!(
        (&got["msg"]["text"], &got["msg"]["reply"]),
        (&json!("new"), &Value::Null)
    );
}

#[test]
fn only_what_is_kept_is_saved() {
    let mut r = room(None);
    let _s = conn(&mut r, 1, "10.0.0.9");
    r.dirty = false;
    say(&mut r, 1, &json!({}));
    assert!(!r.dirty, "a stranger's frame saves nothing");
    r.close_conn(1);
    let mut a = conn(&mut r, 2, "10.0.0.1");
    join(&mut r, 2, &mut a, "ann", None).unwrap();
    assert!(r.dirty, "a join is kept (the room's 90 days)");
    let mut saves = |v: Value| {
        r.dirty = false;
        say(&mut r, 2, &v);
        r.dirty
    };
    assert!(!saves(json!({"t": "typing", "channel": "general"})));
    assert!(!saves(json!({"t": "voice", "joined": true, "channel": "lounge"})));
    assert!(saves(json!({"t": "chat", "channel": "general", "text": "hi"})));
    assert!(saves(
        json!({"t": "react", "channel": "general", "id": 1, "emoji": "👍"})
    ));
}

#[test]
fn a_line_said_in_a_songs_chat_by_joining_its_voice_is_saved() {
    let mut r = room(None);
    let mut a = conn(&mut r, 1, "127.0.0.1");
    join(&mut r, 1, &mut a, "ann", None).unwrap();
    say(&mut r, 1, &json!({"t": "jam", "do": "new", "name": "S"}));
    let jams = drain(&mut a).into_iter().find(|m| m["t"] == "jams").unwrap();
    r.dirty = false;
    let ch = format!("jam:{}", jams["jams"][0]["id"].as_str().unwrap());
    say(&mut r, 1, &json!({"t": "voice", "joined": true, "channel": ch}));
    assert!(r.dirty);
}

#[test]
fn a_deleted_room_keeps_no_stickers() {
    let pic = format!("data:image/gif;base64,R0lGODlhAQABA{}", "A".repeat(71));
    let mut r = room(Some(
        json!({"general": [], "random": [], "!stickers": [{"name": "old_pic", "pic": pic}]}),
    ));
    let mut a = conn(&mut r, 1, "127.0.0.1");
    let w = join(&mut r, 1, &mut a, "host", None).unwrap();
    assert_eq!(w["stickers"], json!(["old_pic"]));
    say(&mut r, 1, &json!({"t": "admin", "do": "deleteroom"}));
    let mut b = conn(&mut r, 2, "127.0.0.1");
    let w = join(&mut r, 2, &mut b, "host", None).unwrap();
    assert_eq!(w["stickers"].as_array().map_or(0, Vec::len), 0);
}

#[test]
fn a_reconnect_takes_nobodys_name() {
    let mut r = room(None);
    let mut a = conn(&mut r, 1, "10.0.0.1");
    join(&mut r, 1, &mut a, "ann", None).unwrap();
    let mut b = conn(&mut r, 2, "10.0.0.2");
    let bob = join(&mut r, 2, &mut b, "bob", None).unwrap();
    let mut c = conn(&mut r, 3, "10.0.0.2");
    assert!(join(&mut r, 3, &mut c, "Ann", Some(&bob)).is_none(), "ann is here");
    // the name it has here: straight back, though its old socket still lingers
    let mut d = conn(&mut r, 4, "10.0.0.3");
    let back = join(&mut r, 4, &mut d, "bob", Some(&bob)).unwrap();
    assert_eq!((&back["id"], &back["resumed"]), (&bob["id"], &json!(true)));
}

/// Ann's laptop shows another room and keeps a lite socket here under her name; her desktop's connection blips.
#[test]
fn a_reconnect_passes_by_the_same_persons_other_computer() {
    for still_here in [true, false] {
        let mut r = room(None);
        let mut a = conn(&mut r, 1, "10.0.0.1");
        let ann = join(&mut r, 1, &mut a, "ann", None).unwrap();
        if !still_here {
            r.close_conn(1); // everyone's sockets went; the laptop is back first
        }
        let mut l = conn(&mut r, 2, "10.0.0.2");
        say(
            &mut r,
            2,
            &json!({"t": "join", "name": "ann", "password": "pw", "lite": {"since": {}}}),
        );
        assert!(drain(&mut l).iter().any(|m| m["lite"] == true));
        let mut d = conn(&mut r, 3, "10.0.0.3");
        let back = join(&mut r, 3, &mut d, "ann", Some(&ann)).expect("not refused");
        assert_eq!((&back["id"], &back["resumed"]), (&ann["id"], &json!(true)));
        let left = std::iter::from_fn(|| l.try_recv()).any(|o| matches!(o, Out::Close | Out::Kill));
        assert!(!left, "the laptop stays");
    }
}

#[test]
fn a_member_who_reads_nothing_is_let_go() {
    let mut r = room(None);
    let mut a = conn(&mut r, 1, "10.0.0.1");
    join(&mut r, 1, &mut a, "ann", None).unwrap();
    let (tx, mut rx) = line();
    r.open_conn(2, "10.0.0.2".into(), "h:1".into(), tx);
    say(&mut r, 2, &json!({"t": "join", "name": "bob", "password": "pw"}));
    // big pictures from one member, none of them read by the other
    let pic = format!("data:image/gif;base64,R0lGODlh{}", "A".repeat(200_000));
    let mut n = 0;
    let killed = loop {
        n += 1;
        assert!(n < 1000, "never let go");
        say(
            &mut r,
            1,
            &json!({"t": "dm", "to": 2, "text": "x".repeat(2000), "image": pic}),
        );
        say(&mut r, 1, &json!({"t": "signal", "to": 2, "data": {"sdp": pic}}));
        drain(&mut a);
        let dead = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(async { tokio::time::timeout(Duration::from_millis(1), rx.dead()).await.is_ok() });
        if dead {
            break true;
        }
    };
    assert!(killed);
    let mut held = 0;
    while let Some(o) = rx.try_recv() {
        if let Out::Text(t) = o {
            held += t.len();
        }
    }
    assert!(held > BACKLOG_MAX && held < BACKLOG_MAX + 1_000_000, "{held}");
}

#[test]
fn uploads_under_way_count_against_the_room_and_the_member() {
    let mut r = room(None);
    let mut a = conn(&mut r, 1, "127.0.0.1");
    join(&mut r, 1, &mut a, "ann", None).unwrap();
    let ticket = |r: &mut Room, a: &mut LineRx| {
        say(
            r,
            1,
            &json!({"t": "jam", "do": "riff", "req": 1, "channel": "general", "size": 2000, "length": 2.5, "peaks": [0.5]}),
        );
        drain(a).into_iter().find(|m| m["t"] == "jamTicket").unwrap()
    };
    let start = |r: &mut Room, t: &str| {
        let (reply, answer) = tokio::sync::oneshot::channel();
        r.http_event(pf_relay::room::HttpEvent::Ticket {
            ticket: t.into(),
            reply,
        });
        answer
    };
    let mut going = vec![];
    let mut last = String::new();
    for _ in 0..4 {
        last = ticket(&mut r, &mut a)["ticket"].as_str().unwrap().to_string();
        going.push(start(&mut r, &last));
    }
    assert!(
        ticket(&mut r, &mut a)["error"]
            .as_str()
            .unwrap()
            .contains("4 uploads going")
    );
    r.http_event(pf_relay::room::HttpEvent::Failed { ticket: last });
    assert!(
        ticket(&mut r, &mut a)["ticket"].is_string(),
        "one ended: room for another"
    );
}

#[test]
fn uploads_announced_together_never_pass_the_rooms_size() {
    let mut r = room(None);
    let mut a = conn(&mut r, 1, "127.0.0.1");
    join(&mut r, 1, &mut a, "ann", None).unwrap();
    say(&mut r, 1, &json!({"t": "jam", "do": "new", "name": "S"}));
    let song = drain(&mut a).into_iter().find(|m| m["t"] == "jams").unwrap()["jams"][0]["id"].clone();
    let up = json!({"t": "jam", "do": "upload", "song": song, "ext": "mp3", "size": 50 * 1_048_576, "start": 0, "in": 0, "length": 48_000, "req": 1});
    for _ in 0..4 {
        say(&mut r, 1, &up);
        assert!(
            drain(&mut a).iter().any(|m| m["ticket"].is_string()),
            "200 MB in all: the room's size"
        );
    }
    let mut b = conn(&mut r, 2, "10.0.0.2");
    join(&mut r, 2, &mut b, "bob", None).unwrap();
    say(&mut r, 2, &up);
    let no = drain(&mut b).into_iter().find(|m| m["t"] == "jamTicket").unwrap();
    assert!(no["error"].as_str().unwrap().contains("uploads going"), "{no}");
}

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

fn dir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("pf-bounds-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

async fn start(data: std::path::PathBuf) -> Relay {
    Relay::start(Options {
        port: 0,
        host: Some("127.0.0.1".parse().unwrap()),
        password: "pw".into(),
        data_file: data,
    })
    .await
    .unwrap()
}

async fn open(r: &Relay) -> Ws {
    connect_async(format!("ws://127.0.0.1:{}/room/x", r.addr.port()))
        .await
        .unwrap()
        .0
}

/// What it hears until it is closed (or 3 s).
async fn heard(ws: &mut Ws) -> (Vec<String>, bool) {
    let mut v = vec![];
    let closed = tokio::time::timeout(Duration::from_secs(3), async {
        while let Some(Ok(m)) = ws.next().await {
            if let Message::Text(t) = m {
                v.push(t.as_str().to_string());
            }
        }
    })
    .await
    .is_ok();
    (v, closed)
}

#[tokio::test]
async fn a_stranger_gets_one_small_message_to_get_in_with() {
    let r = start(dir("join").join("chat.json")).await;
    let mut a = open(&r).await;
    a.send(Message::text("ping")).await.unwrap();
    a.send(Message::text(json!({"t": "hello"}).to_string())).await.unwrap();
    assert_eq!(heard(&mut a).await, (vec!["pong".to_string()], true));
    let mut b = open(&r).await;
    b.send(Message::text(
        json!({"t": "join", "name": "b", "password": "pw", "x": "y".repeat(20_000)}).to_string(),
    ))
    .await
    .unwrap();
    assert_eq!(heard(&mut b).await, (vec![], true), "too big for a join");
    let mut c = open(&r).await;
    c.send(Message::text(
        json!({"t": "join", "name": "c", "password": "no"}).to_string(),
    ))
    .await
    .unwrap();
    let (got, closed) = heard(&mut c).await;
    assert!(closed && got[0].contains("Wrong password"), "why, then closed: {got:?}");
    r.close().await;
}

/// A chat.db that is gone, emptied or cut short must never cost the recordings, whatever the room then remembers.
#[tokio::test]
async fn a_lost_history_never_costs_the_audio() {
    for lost in ["gone", "gone, log left", "emptied", "emptied, log left"] {
        let d = dir("lost");
        let jam = d.join("jam");
        std::fs::create_dir_all(&jam).unwrap();
        let old = |name: &str| {
            let f = std::fs::File::create(jam.join(name)).unwrap();
            f.set_modified(std::time::SystemTime::now() - Duration::from_hours(24 * 30))
                .unwrap();
        };
        old("0f8fad5b-d9cb-469f-a165-70867728950e");
        old("7c9e6679-7425-40de-944b-e07fc1f90ae7.part"); // an upload the last run never finished
        if lost.starts_with("emptied") {
            std::fs::write(d.join("chat.db"), "").unwrap();
        }
        if lost.ends_with("log left") {
            std::fs::write(d.join("chat.db-wal"), "the log").unwrap();
        }
        for _ in 0..2 {
            start(d.join("chat.json")).await.close().await;
            let left: Vec<_> = std::fs::read_dir(&jam)
                .unwrap()
                .map(|f| f.unwrap().file_name())
                .collect();
            assert_eq!(left, ["0f8fad5b-d9cb-469f-a165-70867728950e"], "{lost}");
        }
        let logs = std::fs::read_dir(&d).unwrap().flatten().filter(|f| {
            std::fs::read(f.path()).is_ok_and(|b| b == b"the log") && f.file_name().to_string_lossy().contains(".bad-")
        });
        assert_eq!(logs.count(), usize::from(lost.ends_with("log left")), "{lost}");
    }
}

#[tokio::test]
async fn a_failed_save_is_told_tried_again_and_cleared() {
    let d = dir("save");
    let r = start(d.join("chat.json")).await;
    let mut failed = r.save_failed();
    assert!(!*failed.borrow_and_update());
    // the database can't be opened: a folder is in its place
    for x in ["chat.db", "chat.db-wal", "chat.db-shm"] {
        let _ = std::fs::remove_file(d.join(x));
    }
    std::fs::create_dir(d.join("chat.db")).unwrap();
    let mut a = open(&r).await;
    a.send(Message::text(
        json!({"t": "join", "name": "a", "password": "pw"}).to_string(),
    ))
    .await
    .unwrap();
    a.send(Message::text(
        json!({"t": "chat", "channel": "general", "text": "keep me"}).to_string(),
    ))
    .await
    .unwrap();
    let wait = Duration::from_secs(20);
    tokio::time::timeout(wait, failed.wait_for(|f| *f))
        .await
        .expect("told")
        .unwrap();
    std::fs::remove_dir(d.join("chat.db")).unwrap();
    // nobody says anything more: it is tried again all the same
    tokio::time::timeout(wait, failed.wait_for(|f| !*f))
        .await
        .expect("cleared")
        .unwrap();
    let c = rusqlite::Connection::open(d.join("chat.db")).unwrap();
    let n: i64 = c
        .query_row("SELECT COUNT(*) FROM chat WHERE msg LIKE '%keep me%'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 1);
    r.close().await;
}

/// A restarted host still knows the reconnect secrets (kept as hashes, as the room server keeps them), and never gives an
/// id out twice: the laptop, back first, doesn't get the desktop's (#1589).
#[test]
fn a_reconnect_outlives_a_restart_of_the_host() {
    let mut r = room(None);
    let mut a = conn(&mut r, 1, "10.0.0.1");
    let ann = join(&mut r, 1, &mut a, "ann", None).unwrap();
    let saved = r.snapshot();
    assert!(
        !saved.contains(ann["resume"].as_str().unwrap()),
        "only the hash is kept"
    );

    let mut r = room(Some(serde_json::from_str(&saved).unwrap()));
    let mut l = conn(&mut r, 1, "10.0.0.2");
    say(
        &mut r,
        1,
        &json!({"t": "join", "name": "ann", "password": "pw", "lite": {"since": {}}}),
    );
    let laptop = drain(&mut l).into_iter().find(|m| m["t"] == "welcome").unwrap();
    assert_ne!(laptop["id"], ann["id"], "an id is never given out twice");
    let mut d = conn(&mut r, 2, "10.0.0.3");
    let wrong = json!({"id": ann["id"], "resume": "00000000-0000-0000-0000-000000000000"});
    assert!(
        join(&mut r, 2, &mut d, "ann", Some(&wrong)).is_none(),
        "another secret is nobody"
    );
    let mut d = conn(&mut r, 3, "10.0.0.3");
    let back = join(&mut r, 3, &mut d, "ann", Some(&ann)).expect("not refused their own name");
    assert_eq!((&back["id"], &back["resumed"]), (&ann["id"], &json!(true)));
}
