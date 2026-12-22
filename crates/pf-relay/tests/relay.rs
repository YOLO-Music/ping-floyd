//! The relay over real sockets (127.0.0.1): size cap, origin check, lockout, history across a restart, a corrupt file.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use pf_relay::{Options, Relay};
use serde_json::{Value, json};
use tokio_tungstenite::{connect_async, tungstenite::Message};

fn dir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("pf-relay-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

async fn start(data: &std::path::Path) -> Relay {
    Relay::start(Options {
        port: 0,
        host: Some("127.0.0.1".parse().unwrap()),
        password: "pw".into(),
        data_file: data.to_path_buf(),
    })
    .await
    .unwrap()
}

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn open(r: &Relay) -> Ws {
    connect_async(format!("ws://127.0.0.1:{}/room/x", r.addr.port()))
        .await
        .unwrap()
        .0
}

async fn next_t(ws: &mut Ws, t: &str) -> Option<Value> {
    tokio::time::timeout(Duration::from_secs(3), async {
        while let Some(Ok(m)) = ws.next().await {
            if let Message::Text(s) = m
                && let Ok(v) = serde_json::from_str::<Value>(s.as_str())
                && v["t"] == t
            {
                return Some(v);
            }
        }
        None
    })
    .await
    .unwrap_or(None)
}

async fn join(ws: &mut Ws, name: &str, pw: &str) {
    ws.send(Message::text(
        json!({"t": "join", "name": name, "password": pw}).to_string(),
    ))
    .await
    .unwrap();
}

#[tokio::test]
async fn an_oversized_message_ends_that_socket_only() {
    let data = dir("big").join("chat.json");
    let r = start(&data).await;
    let mut a = open(&r).await;
    join(&mut a, "alice", "pw").await;
    assert!(next_t(&mut a, "welcome").await.is_some());
    let mut big = open(&r).await;
    let _ = big.send(Message::text("x".repeat(400 * 1024))).await;
    // the big socket is gone; alice still chats
    assert!(
        tokio::time::timeout(Duration::from_secs(3), async {
            while big.next().await.is_some_and(|m| m.is_ok()) {}
        })
        .await
        .is_ok()
    );
    a.send(Message::text(
        json!({"t": "chat", "channel": "general", "text": "hi"}).to_string(),
    ))
    .await
    .unwrap();
    assert!(next_t(&mut a, "chat").await.is_some());
    r.close().await;
}

#[tokio::test]
async fn five_wrong_passwords_lock_the_address_out() {
    let r = start(&dir("lock").join("chat.json")).await;
    for _ in 0..5 {
        let mut w = open(&r).await;
        join(&mut w, "m", "nope").await;
        assert_eq!(next_t(&mut w, "error").await.unwrap()["msg"], "Wrong password");
    }
    let mut w = open(&r).await;
    join(&mut w, "m", "pw").await; // even the right one, for a minute
    assert!(
        next_t(&mut w, "error").await.unwrap()["msg"]
            .as_str()
            .unwrap()
            .starts_with("Too many wrong passwords")
    );
    r.close().await;
}

#[tokio::test]
async fn a_website_origin_is_refused() {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let r = start(&dir("origin").join("chat.json")).await;
    let mut req = format!("ws://127.0.0.1:{}/", r.addr.port())
        .into_client_request()
        .unwrap();
    req.headers_mut()
        .insert("Origin", "https://evil.example".parse().unwrap());
    assert!(connect_async(req).await.is_err());
    let mut ok = format!("ws://127.0.0.1:{}/", r.addr.port())
        .into_client_request()
        .unwrap();
    ok.headers_mut().insert("Origin", "file://".parse().unwrap());
    assert!(connect_async(ok).await.is_ok());
    r.close().await;
}

#[tokio::test]
async fn a_blank_password_refuses_to_host() {
    let e = Relay::start(Options {
        port: 0,
        host: Some("127.0.0.1".parse().unwrap()),
        password: String::new(),
        data_file: dir("blank").join("chat.json"),
    })
    .await;
    assert!(e.is_err());
}

#[tokio::test]
async fn a_rooms_name_and_picture_survive_a_restart() {
    let data = dir("look").join("chat.json");
    let pic = "data:image/gif;base64,R0lGODlh";
    let r = start(&data).await;
    let mut a = open(&r).await;
    join(&mut a, "alice", "pw").await;
    let w = next_t(&mut a, "welcome").await.unwrap();
    assert!(w.get("roomName").is_none() && w.get("roomPic").is_none());
    for m in [
        json!({"t": "admin", "do": "roomname", "name": "The Band"}),
        json!({"t": "admin", "do": "roompic", "pic": pic}),
    ] {
        a.send(Message::text(m.to_string())).await.unwrap();
        assert!(next_t(&mut a, "roomLook").await.is_some());
    }
    r.close().await;
    let r = start(&data).await;
    let mut a = open(&r).await;
    join(&mut a, "alice", "pw").await;
    let w = next_t(&mut a, "welcome").await.unwrap();
    assert_eq!(
        (w["roomName"].as_str(), w["roomPic"].as_str()),
        (Some("The Band"), Some(pic))
    );
}

#[tokio::test]
async fn history_survives_a_restart_and_a_corrupt_file_is_kept_aside() {
    let data = dir("hist").join("chat.json");
    let r = start(&data).await;
    let mut a = open(&r).await;
    join(&mut a, "alice", "pw").await;
    next_t(&mut a, "welcome").await.unwrap();
    a.send(Message::text(
        json!({"t": "chat", "channel": "general", "text": "remember me"}).to_string(),
    ))
    .await
    .unwrap();
    next_t(&mut a, "chat").await.unwrap();
    r.close().await; // flush(): on disk
    let db = rusqlite::Connection::open(data.with_extension("db")).unwrap(); // host.ts's tables: a row a message
    let (ch, msg): (String, String) = db
        .query_row("SELECT channel, msg FROM chat", [], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap();
    assert!(ch == "general" && msg.contains("remember me"));
    drop(db);
    let r = start(&data).await;
    let mut b = open(&r).await;
    join(&mut b, "bob", "pw").await;
    let w = next_t(&mut b, "welcome").await.unwrap();
    assert_eq!(w["history"]["general"][0]["text"], "remember me");
    r.close().await;
    std::fs::write(
        data.with_extension("db"),
        "not a database, not a database, not a database",
    )
    .unwrap();
    let r = start(&data).await; // starts empty; the broken file is kept as .bad-<ms>
    let kept = std::fs::read_dir(data.parent().unwrap())
        .unwrap()
        .filter_map(Result::ok)
        .any(|e| e.file_name().to_string_lossy().contains(".bad-"));
    assert!(kept);
    r.close().await;
}

#[tokio::test]
async fn a_chat_json_from_before_is_imported_once_and_a_corrupt_chat_db_kept_aside() {
    let data = dir("legacy").join("chat.json");
    std::fs::create_dir_all(data.parent().unwrap()).unwrap();
    std::fs::write(&data, json!({"general": [{"id": 1, "channel": "general", "from": 7, "name": "ann", "text": "old news", "ts": 1}], "!bans": []}).to_string()).unwrap();
    let r = start(&data).await;
    let mut a = open(&r).await;
    join(&mut a, "alice", "pw").await;
    assert_eq!(
        next_t(&mut a, "welcome").await.unwrap()["history"]["general"][0]["text"],
        "old news"
    );
    r.close().await;
    assert!(!data.exists() && data.with_extension("json.imported").exists());
    let r = start(&data).await; // now from chat.db
    let mut b = open(&r).await;
    join(&mut b, "bob", "pw").await;
    assert_eq!(
        next_t(&mut b, "welcome").await.unwrap()["history"]["general"][0]["text"],
        "old news"
    );
    r.close().await;
    std::fs::write(
        data.with_extension("db"),
        "this is not a database, not at all, nope nope nope",
    )
    .unwrap();
    let r = start(&data).await;
    let kept = std::fs::read_dir(data.parent().unwrap())
        .unwrap()
        .filter_map(Result::ok)
        .any(|e| e.file_name().to_string_lossy().starts_with("chat.db.bad-"));
    assert!(kept);
    r.close().await;
}

#[tokio::test]
async fn a_chat_db_that_cannot_be_opened_refuses_to_host() {
    let data = dir("unopenable").join("chat.json");
    std::fs::create_dir_all(data.with_file_name("chat.db")).unwrap(); // a folder where the database should be
    let e = Relay::start(Options {
        port: 0,
        host: Some("127.0.0.1".parse().unwrap()),
        password: "pw".into(),
        data_file: data,
    })
    .await;
    assert!(matches!(e, Err(pf_relay::StartError::Busy(_))));
}

/// Row 346 across a restart: a chat.db whose last join is over 90 days old opens as an empty room, saved over by the
/// normal save (the file stays chat.db; nothing is set aside as .bad-, which only a corrupt one is).
#[tokio::test]
async fn a_room_nobody_joined_for_90_days_starts_empty() {
    let data = dir("idle").join("chat.json");
    let r = start(&data).await;
    let mut a = open(&r).await;
    join(&mut a, "alice", "pw").await;
    next_t(&mut a, "welcome").await.unwrap();
    a.send(Message::text(
        json!({"t": "chat", "channel": "general", "text": "old news"}).to_string(),
    ))
    .await
    .unwrap();
    next_t(&mut a, "chat").await.unwrap();
    r.close().await;
    let db = rusqlite::Connection::open(data.with_extension("db")).unwrap();
    let last: String = db
        .query_row("SELECT value FROM meta WHERE key = '!lastJoin'", [], |r| r.get(0))
        .unwrap();
    let ago = last.parse::<u64>().unwrap() - pf_relay::room::ROOM_IDLE_MS - 1;
    db.execute("UPDATE meta SET value = ? WHERE key = '!lastJoin'", [ago.to_string()])
        .unwrap();
    drop(db);
    let r = start(&data).await;
    let mut b = open(&r).await;
    join(&mut b, "bob", "pw").await;
    let w = next_t(&mut b, "welcome").await.unwrap();
    assert_eq!(w["history"]["general"], json!([]));
    r.close().await;
    let db = rusqlite::Connection::open(data.with_extension("db")).unwrap();
    let rows: i64 = db.query_row("SELECT count(*) FROM chat", [], |r| r.get(0)).unwrap();
    assert_eq!(rows, 0, "the deleted chat is gone from disk too");
    let set_aside = std::fs::read_dir(data.parent().unwrap())
        .unwrap()
        .filter_map(Result::ok)
        .any(|e| e.file_name().to_string_lossy().contains(".bad-"));
    assert!(!set_aside);
}

#[tokio::test]
async fn a_songs_system_lines_survive_a_restart_and_no_one_can_send_one() {
    let data = dir("system-lines").join("chat.json");
    let r = start(&data).await;
    let mut a = open(&r).await;
    join(&mut a, "alice", "pw").await;
    let send = |v: Value| Message::text(v.to_string());
    a.send(send(
        json!({"t": "chat", "channel": "general", "text": "hi", "system": "take"}),
    ))
    .await
    .unwrap();
    let said = next_t(&mut a, "chat").await.unwrap();
    assert_eq!(said["msg"].get("system"), None);
    a.send(send(json!({"t": "jam", "do": "new", "name": "Riff"})))
        .await
        .unwrap();
    let line = next_t(&mut a, "system").await.unwrap()["msg"].clone();
    assert_eq!(
        (&line["system"], &line["text"]),
        (&json!("song"), &json!("alice made this song"))
    );
    drop(a);
    r.close().await;
    let r = start(&data).await;
    let mut a = open(&r).await;
    join(&mut a, "alice", "pw").await;
    let song = line["channel"].as_str().unwrap().strip_prefix("jam:").unwrap();
    a.send(send(json!({"t": "jam", "do": "open", "song": song})))
        .await
        .unwrap();
    let chat = next_t(&mut a, "jamChat").await.unwrap();
    assert_eq!((&chat["msgs"], &chat["system"]), (&json!([]), &json!([line])));
}

/// The app asks before quitting only when someone is in the room it hosts.
#[tokio::test]
async fn the_host_knows_how_many_are_in_the_room() {
    let r = start(&dir("people").join("chat.json")).await;
    assert_eq!(r.people(), 0);
    let mut a = open(&r).await;
    join(&mut a, "alice", "pw").await;
    assert!(next_t(&mut a, "welcome").await.is_some());
    assert_eq!(r.people(), 1);
    r.close().await;
}

/// #1608: the newest messages' channel deleted, then a restart: their numbers are not given out again. A stored
/// `!nextMsg` that is junk or too low falls back to one past the highest stored message.
#[tokio::test]
async fn a_message_number_is_never_given_out_twice_across_a_restart() {
    let data = dir("numbers").join("chat.json");
    let send = |v: Value| Message::text(v.to_string());
    let say = |c: &str| send(json!({"t": "chat", "channel": c, "text": "hi"}));
    let id = |v: Value| v["msg"]["id"].as_i64().unwrap();
    let r = start(&data).await;
    let mut a = open(&r).await;
    join(&mut a, "alice", "pw").await;
    next_t(&mut a, "welcome").await.unwrap();
    a.send(say("general")).await.unwrap();
    next_t(&mut a, "chat").await.unwrap();
    a.send(send(json!({"t": "admin", "do": "newchannel", "name": "doomed"})))
        .await
        .unwrap();
    a.send(say("doomed")).await.unwrap();
    let newest = id(next_t(&mut a, "chat").await.unwrap());
    a.send(send(json!({"t": "admin", "do": "deletechannel", "name": "doomed"})))
        .await
        .unwrap();
    next_t(&mut a, "channels").await.unwrap();
    r.close().await;

    let mut last = newest;
    for stored in [None, Some("1"), Some("\"junk\""), Some("9223372036854775807")] {
        if let Some(v) = stored {
            let db = rusqlite::Connection::open(data.with_extension("db")).unwrap();
            let n = db
                .execute("UPDATE meta SET value = ? WHERE key = '!nextMsg'", [v])
                .unwrap();
            assert_eq!(n, 1);
        }
        let r = start(&data).await;
        let mut a = open(&r).await;
        join(&mut a, "alice", "pw").await;
        next_t(&mut a, "welcome").await.unwrap();
        a.send(say("general")).await.unwrap();
        let got = id(next_t(&mut a, "chat").await.unwrap());
        assert_eq!(got, last + 1, "stored {stored:?}");
        last = got;
        r.close().await;
    }
}
