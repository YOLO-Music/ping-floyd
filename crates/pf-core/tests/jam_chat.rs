//! A song's chat (#1167): the room's `jam:<id>` channel comes with `jamChat` when the song opens, lives apart from the
//! room's channels, counts unread, takes live messages and edits, and goes with the song.
#![allow(clippy::unwrap_used)]

use pf_core::testing::{FakeSocket, ServerEnd, TestClock};
use pf_core::{Command, Core, JoinRequest, RoomUrl, spawn};
use serde_json::json;

async fn joined() -> (Core, ServerEnd) {
    let (socket, mut net) = FakeSocket::new();
    let (core, task) = spawn(socket, TestClock::default());
    tokio::spawn(task);
    let req = JoinRequest {
        url: RoomUrl("ws://x/room/jam".into()),
        name: "alice".into(),
        ..JoinRequest::default()
    };
    core.commands.send(Command::Join(Box::new(req))).unwrap();
    let s = net.accept().await.unwrap();
    let welcome = json!({"t":"welcome","v":2,"id":5,"channels":["general"],"topics":{},"voiceChannels":[],
        "history":{"general":[]},"pics":{},"profiles":{},"board":[],"emoji":[],"jams":[]});
    s.to_client.send(welcome.to_string()).unwrap();
    let mut core = core;
    core.chat.wait_for(|c| !c.channels.is_empty()).await.unwrap();
    (core, s)
}

fn msg(id: u32, from: u32, text: &str) -> serde_json::Value {
    json!({"id":id,"channel":"jam:s1","from":from,"name":if from == 5 {"alice"} else {"bob"},"text":text,"ts":5000 + id})
}

#[tokio::test(start_paused = true)]
async fn a_songs_chat_is_kept_apart_counts_unread_and_goes_with_the_song() {
    let (mut core, s) = joined().await;
    let jam =
        |id: &str| json!({"id":id,"name":"Song","bpm":120,"beats":4,"by":"bob","ts":1,"changed":1,"trackCount":0});
    s.to_client
        .send(json!({"t":"jams","jams":[jam("s1")]}).to_string())
        .unwrap();
    // the history comes when the song opens
    s.to_client
        .send(json!({"t":"jamChat","channel":"jam:s1","msgs":[msg(1, 2, "nice take")],"mine":[]}).to_string())
        .unwrap();
    let c = core
        .chat
        .wait_for(|c| c.songs.iter().any(|s| s.messages.len() == 1))
        .await
        .unwrap()
        .clone();
    assert_eq!(c.channels.len(), 1, "never among the room's channels");
    assert_eq!(c.songs[0].name, "jam:s1");
    assert_eq!(c.songs[0].unread, 1);
    // a live message and an edit of it
    s.to_client
        .send(json!({"t":"chat","msg":msg(2, 2, "again")}).to_string())
        .unwrap();
    let c = core
        .chat
        .wait_for(|c| c.songs[0].messages.len() == 2)
        .await
        .unwrap()
        .clone();
    assert_eq!(c.songs[0].unread, 2);
    let mut edited = msg(2, 2, "again!");
    edited["edited"] = json!(true);
    s.to_client
        .send(json!({"t":"update","msg":edited}).to_string())
        .unwrap();
    core.chat
        .wait_for(|c| c.songs[0].messages[1].text == "again!")
        .await
        .unwrap();
    // reading it clears the count
    core.commands
        .send(Command::MarkRead {
            channel: "jam:s1".into(),
        })
        .unwrap();
    core.chat.wait_for(|c| c.songs[0].unread == 0).await.unwrap();
    // `rationed` keeps what we have
    s.to_client
        .send(json!({"t":"jamChat","channel":"jam:s1","rationed":true}).to_string())
        .unwrap();
    // a song that is gone takes its chat with it
    s.to_client.send(json!({"t":"jams","jams":[]}).to_string()).unwrap();
    let c = core.chat.wait_for(|c| c.songs.is_empty()).await.unwrap().clone();
    assert_eq!(c.channels.len(), 1);
}
