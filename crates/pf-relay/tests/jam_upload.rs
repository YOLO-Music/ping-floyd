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
    s.write_all(body).await.unwrap();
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
    let mut a = connect_async(format!("ws://127.0.0.1:{port}/room/x")).await.unwrap().0;
    send(&mut a, json!({"t": "join", "name": "alice", "password": "pw"})).await;
    next_t(&mut a, "welcome").await;

    // not audio: refused, and since nothing landed the ticket is spent (a retry asks a new one)
    let t_bad = ticket(&mut a, 1).await;
    let (s, v) = post(port, &t_bad, &[7u8; 2000]).await;
    assert_eq!((s, v["error"].as_str()), (415, Some("That file isn't mp3 audio.")));
    let (s, v) = post(port, &t_bad, &mp3()).await;
    assert_eq!(
        (s, v["error"].as_str()),
        (403, Some("That upload ticket was used, or is unknown."))
    );

    // an upload still under way: a retry meanwhile is told so, then gets the blob once it lands
    let t = ticket(&mut a, 2).await;
    let mut slow = open_post(port, &t, 2000).await;
    slow.write_all(&mp3()[..1000]).await.unwrap();
    let (s, v) = loop {
        let (s, v) = post(port, &t, &mp3()).await;
        if s != 403 {
            break (s, v); // 403 only until the room has seen the first request
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    assert_eq!(
        (s, v["error"].as_str()),
        (409, Some("That upload is still on its way."))
    );
    slow.write_all(&mp3()[1000..]).await.unwrap();
    let (s, v) = answer(slow).await;
    assert_eq!(s, 200);
    let blob = v["blob"].as_str().unwrap().to_string();
    assert_eq!(next_t(&mut a, "chat").await["msg"]["riff"]["blob"], blob.as_str());

    // a retry whose answer was lost: the same blob, not a second riff
    let (s, v) = post(port, &t, &mp3()).await;
    assert_eq!((s, v["blob"].as_str()), (200, Some(blob.as_str())));
    send(&mut a, json!({"t": "chat", "channel": "general", "text": "after"})).await;
    assert_eq!(next_t(&mut a, "chat").await["msg"]["text"], "after");

    // junk tickets: unknown, and too long to be one
    let (s, _) = post(port, "nope", b"x").await;
    assert_eq!(s, 403);
    let (s, _) = post(port, &"x".repeat(41), b"x").await;
    assert_eq!(s, 404);

    // an upload cut off mid-way frees its ticket's retry slot: it isn't "still on its way" forever
    let t = ticket(&mut a, 3).await;
    let mut cut = open_post(port, &t, 2000).await;
    cut.write_all(&mp3()[..500]).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    drop(cut);
    let (s, v) = loop {
        let (s, v) = post(port, &t, &mp3()).await;
        if s != 409 {
            break (s, v);
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    assert_eq!(
        (s, v["error"].as_str()),
        (403, Some("That upload ticket was used, or is unknown."))
    );
    r.close().await;
}
