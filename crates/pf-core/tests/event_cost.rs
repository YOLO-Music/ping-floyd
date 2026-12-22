//! What one event costs the session in a full room and in a normal one (#1574). Not a check: run it by hand in release,
//! `cargo test --release -p pf-core --test event_cost -- --ignored --nocapture`.
#![allow(clippy::unwrap_used, clippy::print_stdout)] // a measurement

use std::time::{Duration, Instant};

use pf_core::testing::{FakeSocket, ServerEnd, TestClock};
use pf_core::{Command, Core, JoinRequest, RoomUrl, spawn};
use serde_json::{Value, json};

const ROUNDS: u32 = 500;

fn picture(chars: usize) -> String {
    format!("data:image/jpeg;base64,{}", "A".repeat(chars))
}

/// A full welcome: `channels` × `messages`, the first `pictures` of each with a ~75 KB preview.
fn welcome(channels: u32, messages: u32, pictures: u32) -> String {
    let names: Vec<String> = (0..channels).map(|c| format!("channel{c}")).collect();
    let history: serde_json::Map<String, Value> = (names.iter().enumerate())
        .map(|(c, name)| {
            let rows: Vec<Value> = (0..messages)
                .map(|i| {
                    let id = c as u32 * messages + i + 1;
                    let mut m = json!({"id": id, "channel": name, "from": 2, "name": "bob", "ts": 1000 + u64::from(id),
                        "text": "an ordinary chat message, about this long, nothing else in it"});
                    if i < pictures {
                        m["image"] = picture(75_000).into();
                    }
                    m
                })
                .collect();
            (name.clone(), rows.into())
        })
        .collect();
    let pics: serde_json::Map<String, Value> = (2..10).map(|i| (i.to_string(), picture(20_000).into())).collect();
    json!({"t": "welcome", "v": 2, "id": 1, "resume": "s", "resumed": false, "channels": names, "topics": {},
        "voiceChannels": ["lounge"], "history": history, "mine": [], "pics": pics, "profiles": {}, "board": [],
        "emoji": [], "jams": []})
    .to_string()
}

fn members(muted: bool) -> String {
    let list: Vec<Value> = (1..10)
        .map(|i| json!({"id": i, "name": format!("m{i}"), "voice": false, "admin": false, "muted": i == 2 && muted}))
        .collect();
    json!({"t": "members", "members": list}).to_string()
}

async fn room(channels: u32, messages: u32, pictures: u32) -> (Core, ServerEnd) {
    let (socket, mut net) = FakeSocket::new();
    let (mut core, task) = spawn(socket, TestClock::default());
    tokio::spawn(task);
    let req = JoinRequest {
        url: RoomUrl("ws://x/room/a".into()),
        name: "m1".into(),
        ..JoinRequest::default()
    };
    core.commands.send(Command::Join(Box::new(req))).unwrap();
    let s = net.accept().await.unwrap();
    s.to_client.send(welcome(channels, messages, pictures)).unwrap();
    s.to_client.send(members(false)).unwrap();
    core.people.wait_for(|p| p.members.len() == 9).await.unwrap();
    core.chat.mark_unchanged();
    core.people.mark_unchanged();
    (core, s)
}

fn each(since: Instant, n: u32) -> Duration {
    since.elapsed() / n
}

async fn measure(label: &str, channels: u32, messages: u32, pictures: u32) {
    let (mut core, s) = room(channels, messages, pictures).await;

    // nothing on screen changes: a typing note of our own going out
    core.room.mark_unchanged();
    let t = Instant::now();
    for _ in 0..ROUNDS {
        let channel = "channel0".into();
        core.commands.send(Command::Typing { channel }).unwrap();
    }
    let mic = Command::SetMic {
        muted: true,
        deafened: false,
    };
    core.commands.send(mic).unwrap();
    core.room.wait_for(|r| r.call.muted).await.unwrap();
    let nothing = each(t, ROUNDS + 1);

    // only the roster changes
    let t = Instant::now();
    for i in 0..ROUNDS {
        s.to_client.send(members(i % 2 == 0)).unwrap();
        core.people.changed().await.unwrap();
    }
    let people = each(t, ROUNDS);

    // the chat changes: one reaction, on and off
    let t = Instant::now();
    for i in 0..ROUNDS {
        let who: Vec<&str> = if i % 2 == 0 { vec!["bob"] } else { Vec::new() };
        let update = json!({"t": "update", "msg": {"id": messages, "channel": "channel0", "from": 2, "name": "bob",
            "ts": 1000 + u64::from(messages), "text": "edited", "reactions": {"+1": who}}});
        s.to_client.send(update.to_string()).unwrap();
        core.chat.changed().await.unwrap();
    }
    let chat = each(t, ROUNDS);

    println!("{label}: nothing changes {nothing:?}, roster changes {people:?}, chat changes {chat:?} per event");
}

#[tokio::test]
#[ignore = "a measurement, run by hand in release"]
async fn one_events_cost() {
    measure("20 full channels, 400 pictures", 20, 200, 20).await;
    measure("normal room (2 channels, 200 messages, 10 pictures)", 2, 100, 5).await;
}
