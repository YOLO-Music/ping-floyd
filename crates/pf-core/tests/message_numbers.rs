//! A room gives the newest numbers out again once their rows are gone (a deleted channel's or song's chat; #1608): what a number was says nothing about who wrote
//! the message that holds it now.
#![allow(clippy::unwrap_used)]

use pf_core::testing::{FakeNet, FakeSocket, ServerEnd, TestClock};
use pf_core::{Command, Core, JoinRequest, RoomUrl, spawn};
use serde_json::{Value, json};

/// A message numbered 7 (or `id`): from 5 it is ours, from 1 ours under an earlier member id, from 2 bob's.
fn msg(id: u32, channel: &str, from: u32) -> Value {
    let name = if from == 2 { "bob" } else { "alice" };
    json!({"id":id,"channel":channel,"from":from,"name":name,"text":format!("from {from}"),"ts":1000 * id + from})
}

fn welcome(resumed: bool, history: &Value, mine: &[u32]) -> String {
    json!({"t":"welcome","v":2,"id":5,"resume":"s","resumed":resumed,"channels":["general","side"],"topics":{},
        "voiceChannels":[],"history":history,"mine":mine,"pics":{},"profiles":{},"board":[],"emoji":[],
        "jams":[{"id":"s1","name":"Song","bpm":120,"beats":4,"by":"bob","ts":1,"changed":1,"trackCount":0}]})
    .to_string()
}

async fn joined(history: Value, mine: &[u32]) -> (Core, FakeNet, ServerEnd) {
    let (socket, mut net) = FakeSocket::new();
    let (mut core, task) = spawn(socket, TestClock::default());
    tokio::spawn(task);
    let req = JoinRequest {
        url: RoomUrl("ws://x/room/jam".into()),
        name: "alice".into(),
        ..JoinRequest::default()
    };
    core.commands.send(Command::Join(Box::new(req))).unwrap();
    let s = net.accept().await.unwrap();
    s.to_client.send(welcome(false, &history, mine)).unwrap();
    core.chat.wait_for(|c| !c.channels.is_empty()).await.unwrap();
    (core, net, s)
}

fn send(s: &ServerEnd, frame: &Value) {
    s.to_client.send(frame.to_string()).unwrap();
}

/// Waits for message 7 with `text` in `channel`: (yours, the channel's unread).
async fn seven(core: &mut Core, channel: &str, text: &str) -> (bool, u32) {
    let found = |c: &pf_core::ChatVm| {
        let ch = c.channels.iter().chain(&c.songs).find(|x| x.name == channel)?;
        let m = ch.messages.iter().find(|m| m.text == text)?;
        Some((m.mine, ch.unread))
    };
    let wait = core.chat.wait_for(|c| found(c).is_some());
    let c = tokio::time::timeout(std::time::Duration::from_secs(30), wait).await;
    found(&c.unwrap().unwrap()).unwrap()
}

/// We send message 7 in `channel`, `gone` takes it away, and bob's next message gets its number.
async fn reused_after(channel: &str, gone: &[Value]) {
    let (mut core, _net, s) = joined(json!({}), &[]).await;
    send(&s, &json!({"t":"chat","msg":msg(7, channel, 5)}));
    assert_eq!(seven(&mut core, channel, "from 5").await, (true, 0));
    for frame in gone {
        send(&s, frame);
    }
    send(&s, &json!({"t":"chat","msg":msg(7, "general", 2)}));
    assert_eq!(
        seven(&mut core, "general", "from 2").await,
        (false, 1),
        "after {gone:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_deleted_messages_number_is_not_yours() {
    reused_after(
        "general",
        &[json!({"t":"update","msg":{"id":7,"channel":"general","deleted":true}})],
    )
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_deleted_channels_numbers_are_not_yours() {
    reused_after("side", &[json!({"t":"channels","channels":["general"],"topics":{}})]).await;
}

#[tokio::test(start_paused = true)]
async fn a_deleted_songs_chat_numbers_are_not_yours() {
    reused_after("jam:s1", &[json!({"t":"jams","jams":[]})]).await;
}

#[tokio::test(start_paused = true)]
async fn a_number_reused_while_we_were_away_is_not_yours_and_an_earlier_ids_message_stays_yours() {
    // 6: sent under an earlier member id, as the room's `mine` says
    let history = json!({"general":[msg(6, "general", 1), msg(7, "general", 5)]});
    let (mut core, mut net, s) = joined(history, &[6, 7]).await;
    drop(s);
    let s = net.accept().await.unwrap();
    let history = json!({"general":[msg(6, "general", 1), msg(7, "general", 2)]});
    s.to_client.send(welcome(true, &history, &[6])).unwrap();
    assert!(!seven(&mut core, "general", "from 2").await.0);
    assert!(seven(&mut core, "general", "from 1").await.0);
}

#[tokio::test(start_paused = true)]
async fn an_opened_songs_chat_takes_the_rooms_word_on_whose_is_whose() {
    let (mut core, _net, s) = joined(json!({"general":[msg(7, "general", 5)]}), &[7]).await;
    // 7 deleted and reused in the song's chat, unseen; 6 is ours from an earlier id
    let msgs = [msg(6, "jam:s1", 1), msg(7, "jam:s1", 2)];
    send(&s, &json!({"t":"jamChat","channel":"jam:s1","msgs":msgs,"mine":[6]}));
    assert!(!seven(&mut core, "jam:s1", "from 2").await.0);
    assert!(seven(&mut core, "jam:s1", "from 1").await.0);
}
