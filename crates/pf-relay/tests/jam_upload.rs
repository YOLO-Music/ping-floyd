//! Riff uploads over the relay's HTTP port: a used ticket gets its blob again, an upload under way says so, a bad one is refused (#1078).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use pf_relay::{Options, Relay};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};
use tokio_tungstenite::{connect_async, tungstenite::Message};

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn next_t(ws: &mut Ws, t: &str) -> Value {
    tokio::time::timeout(Duration::from_secs(3), async {
        while let Some(Ok(Message::Text(s))) = ws.next().await {
            if let Ok(v) = serde_json::from_str::<Value>(s.as_str())
                && v["t"] == t
            {
                return v;
            }
        }
        panic!("socket closed before {t}");
    })
    .await
    .unwrap_or_else(|_| panic!("no {t}"))
}

async fn send(ws: &mut Ws, v: Value) {
    ws.send(Message::text(v.to_string())).await.unwrap();
}

async fn ticket(ws: &mut Ws, req: u32) -> String {
    send(
        ws,
        json!({"t": "jam", "do": "riff", "req": req, "channel": "general", "size": 2000, "length": 2.5, "peaks": [0.25, 0.75]}),
    )
    .await;
    next_t(ws, "jamTicket").await["ticket"].as_str().unwrap().to_string()
}

fn mp3() -> Vec<u8> {
    let mut b = vec![7u8; 2000];
    b[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0x64]); // an MPEG frame header: riffs are mp3
    b
}

/// A POST's head, announcing `len` bytes; the body is written after.
async fn open_post(port: u16, ticket: &str, len: usize) -> TcpStream {
    let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let head =
        format!("POST /room/x/jam/{ticket} HTTP/1.1\r\nHost: x\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n");
    s.write_all(head.as_bytes()).await.unwrap();
    s
}

async fn answer(mut s: TcpStream) -> (u16, Value) {
    let mut raw = Vec::new();
    // a refusal may close before the whole body is read: a reset after the answer is fine
    let _ = tokio::time::timeout(Duration::from_secs(3), s.read_to_end(&mut raw)).await;
    let text = String::from_utf8_lossy(&raw).to_string();
    let status = text.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap();
    let body = text.split_once("\r\n\r\n").map_or("", |(_, b)| b);
    (status, serde_json::from_str(body).unwrap_or(Value::Null))
}

async fn post(port: u16, ticket: &str, body: &[u8]) -> (u16, Value) {
    let mut s = open_post(port, ticket, body.len()).await;
    let _ = s.write_all(body).await; // a refusal may close before the body is read
    answer(s).await
}

#[tokio::test]
async fn a_used_ticket_gets_its_blob_again_and_a_bad_one_is_refused() {
    let data = std::env::temp_dir().join(format!("pf-relay-test-{}-upload", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    let r = Relay::start(Options {
        port: 0,
        host: Some("127.0.0.1".parse().unwrap()),
        password: "pw".into(),
        data_file: data.join("chat.json"),
    })
    .await
    .unwrap();
    let port = r.addr.port();
    let mut alice = connect_async(format!("ws://127.0.0.1:{port}/room/x")).await.unwrap().0;
    send(&mut alice, json!({"t": "join", "name": "alice", "password": "pw"})).await;
    next_t(&mut alice, "welcome").await;

    // not audio: refused, and since nothing landed the ticket is spent (a retry asks a new one)
    let t_bad = ticket(&mut alice, 1).await;
    let (status, body) = post(port, &t_bad, &[7u8; 2000]).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (415, Some("That file isn't mp3 audio."))
    );
    let (status, body) = post(port, &t_bad, &mp3()).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (403, Some("That upload ticket was used, or is unknown."))
    );

    // an upload still under way: a retry meanwhile is told so, then gets the blob once it lands
    let ticket_id = ticket(&mut alice, 2).await;
    let mut slow = open_post(port, &ticket_id, 2000).await;
    slow.write_all(&mp3()[..1000]).await.unwrap();
    let mut tries = 0;
    let (status, body) = loop {
        tries += 1;
        assert!(tries < 500, "the ticket never settled");
        let (status, body) = post(port, &ticket_id, &mp3()).await;
        if status != 403 {
            break (status, body); // 403 only until the room has seen the first request
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    assert_eq!(
        (status, body["error"].as_str()),
        (409, Some("That upload is still on its way."))
    );
    slow.write_all(&mp3()[1000..]).await.unwrap();
    let (status, body) = answer(slow).await;
    assert_eq!(status, 200);
    let blob = body["blob"].as_str().unwrap().to_string();
    assert_eq!(next_t(&mut alice, "chat").await["msg"]["riff"]["blob"], blob.as_str());

    // a retry whose answer was lost: the same blob, not a second riff
    let (status, body) = post(port, &ticket_id, &mp3()).await;
    assert_eq!((status, body["blob"].as_str()), (200, Some(blob.as_str())));
    send(&mut alice, json!({"t": "chat", "channel": "general", "text": "after"})).await;
    assert_eq!(next_t(&mut alice, "chat").await["msg"]["text"], "after");

    // junk tickets: unknown, and too long to be one
    let (status, _) = post(port, "nope", b"x").await;
    assert_eq!(status, 403);
    let (status, _) = post(port, &"x".repeat(41), b"x").await;
    assert_eq!(status, 404);

    // an upload cut off mid-way frees its ticket's retry slot: it isn't "still on its way" forever
    let ticket_id = ticket(&mut alice, 3).await;
    let mut cut = open_post(port, &ticket_id, 2000).await;
    cut.write_all(&mp3()[..500]).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    drop(cut);
    let mut tries = 0;
    let (status, body) = loop {
        tries += 1;
        assert!(tries < 500, "the ticket never settled");
        let (status, body) = post(port, &ticket_id, &mp3()).await;
        if status != 409 {
            break (status, body);
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    assert_eq!(
        (status, body["error"].as_str()),
        (403, Some("That upload ticket was used, or is unknown."))
    );

    // the room deleted meanwhile (its folder goes, and the part in it): said as it is, as the Worker does
    let ticket_id = ticket(&mut alice, 4).await;
    let mut late = open_post(port, &ticket_id, 2000).await;
    late.write_all(&mp3()[..1000]).await.unwrap();
    let under_way = || {
        let files = std::fs::read_dir(data.join("jam")).into_iter().flatten().flatten();
        files
            .into_iter()
            .any(|f| f.path().extension().is_some_and(|e| e == "part"))
    };
    let mut tries = 0;
    while !under_way() {
        tries += 1;
        assert!(tries < 300, "the upload never started");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    send(&mut alice, json!({"t": "admin", "do": "deleteroom"})).await;
    while under_way() {
        tries += 1;
        assert!(tries < 600, "the room was never deleted");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    late.write_all(&mp3()[1000..]).await.unwrap();
    let (status, body) = answer(late).await;
    assert_eq!((status, body["error"].as_str()), (410, Some("The room was deleted.")));
    r.close().await;
}

/// A retry after the host restarted (#1589): the take's ticket is kept with it, so the same blob, not a second riff.
#[tokio::test]
async fn a_landed_ticket_outlives_a_restart_of_the_host() {
    let data = std::env::temp_dir().join(format!("pf-relay-test-{}-relanded", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    let opts = || Options {
        port: 0,
        host: Some("127.0.0.1".parse().unwrap()),
        password: "pw".into(),
        data_file: data.join("chat.json"),
    };
    let r = Relay::start(opts()).await.unwrap();
    let mut alice = connect_async(format!("ws://127.0.0.1:{}/room/x", r.addr.port()))
        .await
        .unwrap()
        .0;
    send(&mut alice, json!({"t": "join", "name": "alice", "password": "pw"})).await;
    next_t(&mut alice, "welcome").await;
    let t = ticket(&mut alice, 1).await;
    let (status, body) = post(r.addr.port(), &t, &mp3()).await;
    assert_eq!(status, 200);
    let blob = body["blob"].clone();
    drop(alice);
    r.close().await;

    let r = Relay::start(opts()).await.unwrap();
    let (status, body) = post(r.addr.port(), &t, &mp3()).await;
    assert_eq!((status, &body["blob"]), (200, &blob));
    r.close().await;
    let _ = std::fs::remove_dir_all(&data);
}

/// A crash between an upload's end and the save leaves its audio with nothing naming it (#1589): gone at the next start.
/// Only that: not a file the upload code didn't mark, not saved audio, and nothing while the history can't be read.
#[tokio::test]
async fn audio_no_save_names_is_removed_at_the_next_start() {
    let data = std::env::temp_dir().join(format!("pf-relay-test-{}-orphan", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    let opts = || Options {
        port: 0,
        host: Some("127.0.0.1".parse().unwrap()),
        password: "pw".into(),
        data_file: data.join("chat.json"),
    };
    let upload = async || {
        let r = Relay::start(opts()).await.unwrap();
        let mut alice = connect_async(format!("ws://127.0.0.1:{}/room/x", r.addr.port()))
            .await
            .unwrap()
            .0;
        send(&mut alice, json!({"t": "join", "name": "alice", "password": "pw"})).await;
        next_t(&mut alice, "welcome").await;
        let t = ticket(&mut alice, 1).await;
        let (status, body) = post(r.addr.port(), &t, &mp3()).await;
        assert_eq!(status, 200);
        drop(alice);
        r.close().await;
        data.join("jam").join(body["blob"].as_str().unwrap())
    };
    let restart = async || Relay::start(opts()).await.unwrap().close().await;

    let saved = upload().await;
    let before = std::fs::read(data.join("chat.db")).unwrap();
    let lost = upload().await;
    // the second upload's save never happened
    std::fs::write(data.join("chat.db"), &before).unwrap();
    for x in ["chat.db-wal", "chat.db-shm"] {
        let _ = std::fs::remove_file(data.join(x));
    }
    let foreign = data.join("jam").join("0f8fad5b-d9cb-469f-a165-70867728950e");
    std::fs::write(&foreign, b"not one of ours").unwrap();
    restart().await;
    assert!(!lost.exists(), "left by the crash");
    assert!(saved.exists() && foreign.exists());

    let kept = upload().await;
    std::fs::write(data.join("chat.db"), "damaged".repeat(100)).unwrap();
    for x in ["chat.db-wal", "chat.db-shm"] {
        let _ = std::fs::remove_file(data.join(x));
    }
    restart().await;
    restart().await;
    assert!(
        saved.exists() && kept.exists() && foreign.exists(),
        "the history put aside still names them"
    );
    let _ = std::fs::remove_dir_all(&data);
}
