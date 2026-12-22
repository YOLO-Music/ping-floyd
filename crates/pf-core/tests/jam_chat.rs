//! A song's chat (#1167): the room's `jam:<id>` channel comes with `jamChat` when the song opens, lives apart from the
//! room's channels, counts unread, takes live messages and edits, and goes with the song.
#![allow(clippy::unwrap_used)]

use pf_core::testing::{FakeSocket, MemReads, ServerEnd, TestClock};
use pf_core::{Command, Core, Delivery, JoinRequest, NoIdentity, ReadStore as _, RoomUrl, spawn, spawn_with_reads};
use pf_proto::Ms;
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

/// The next `songNews` the app sends; fails rather than waits for ever.
async fn next_song_news(s: &mut ServerEnd) -> serde_json::Value {
    let found = async {
        loop {
            let sent = s.from_client.recv().await.unwrap();
            let sent: serde_json::Value = serde_json::from_str(&sent).unwrap_or_default();
            if sent["t"] == "songNews" {
                break sent;
            }
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(30), found)
        .await
        .unwrap()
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

/// #631: after a join, the songs' chats said since we last read them are asked for, and count like a channel's.
#[tokio::test(start_paused = true)]
async fn a_songs_messages_from_before_the_join_are_counted() {
    let (mut core, mut s) = joined().await;
    let jam = json!({"id":"s1","name":"Song","bpm":120,"beats":4,"by":"bob","ts":1,"changed":1,"trackCount":0});
    s.to_client
        .send(json!({"t":"jamChat","channel":"jam:s1","msgs":[msg(1, 2, "old")],"mine":[]}).to_string())
        .unwrap();
    core.chat.wait_for(|c| !c.songs.is_empty()).await.unwrap();
    core.commands
        .send(Command::MarkRead {
            channel: "jam:s1".into(),
        })
        .unwrap();
    core.chat.wait_for(|c| c.songs[0].unread == 0).await.unwrap();
    // the next welcome
    let again = json!({"t":"welcome","v":2,"id":5,"channels":["general"],"topics":{},"voiceChannels":[],
        "history":{"general":[]},"pics":{},"profiles":{},"board":[],"emoji":[],"jams":[jam]});
    s.to_client.send(again.to_string()).unwrap();
    let asked = next_song_news(&mut s).await;
    assert_eq!(asked, json!({"t":"songNews","reads":{"jam:s1":5001},"since":5001}));
    s.to_client
        .send(json!({"t":"songNews","history":{"jam:s1":[msg(2, 2, "@alice listen")]},"mine":[]}).to_string())
        .unwrap();
    let c = core
        .chat
        .wait_for(|c| c.songs.first().is_some_and(|s| s.unread == 1))
        .await
        .unwrap()
        .clone();
    assert_eq!(c.songs[0].mentions, 1);
}

/// A background room (a lite join) asks too, for the rail: it doesn't know the room's songs.
#[tokio::test(start_paused = true)]
async fn a_lite_join_asks_for_the_song_chats_too() {
    let url = RoomUrl("ws://x/room/jam".into());
    let mem = MemReads::default();
    mem.save(&url, &[("general".to_owned(), Ms(7000))].into());
    let (socket, mut net) = FakeSocket::new();
    let (mut core, task) = spawn_with_reads(socket, TestClock::default(), NoIdentity, mem);
    tokio::spawn(task);
    let req = JoinRequest {
        url,
        name: "alice".into(),
        lite: Some(std::collections::BTreeMap::new()),
        ..JoinRequest::default()
    };
    core.commands.send(Command::Join(Box::new(req))).unwrap();
    let mut s = net.accept().await.unwrap();
    let welcome = json!({"t":"welcome","v":2,"id":5,"lite":true,"channels":["general"],"voiceChannels":[],
        "history":{"general":[]},"mine":[],"latest":{}});
    s.to_client.send(welcome.to_string()).unwrap();
    let asked = next_song_news(&mut s).await;
    assert_eq!(asked, json!({"t":"songNews","reads":{},"since":7000}));
    let mut newer = msg(3, 2, "@alice again");
    newer["ts"] = json!(8000);
    s.to_client
        .send(json!({"t":"songNews","history":{"jam:s1":[newer]},"mine":[]}).to_string())
        .unwrap();
    let c = core
        .chat
        .wait_for(|c| c.songs.first().is_some_and(|s| s.unread == 1))
        .await
        .unwrap();
    assert_eq!(c.songs[0].mentions, 1);
}

/// A song's chat says "Not sent" as a channel does: when nothing answers, and when the socket goes; one the room did
/// take is shown once.
#[tokio::test(start_paused = true)]
async fn a_song_message_that_never_arrived_is_not_sent() {
    let (mut core, s) = joined().await;
    let opened =
        |msgs: serde_json::Value| json!({"t":"jamChat","channel":"jam:s1","msgs":msgs,"mine":[70]}).to_string();
    s.to_client.send(opened(json!([]))).unwrap();
    core.chat.wait_for(|c| !c.songs.is_empty()).await.unwrap();
    let say = |text: &str| Command::SendChat {
        channel: "jam:s1".into(),
        text: text.into(),
        reply: None,
    };
    core.commands.send(say("hello")).unwrap();
    let failed = |c: &pf_core::ChatVm| c.songs[0].messages.iter().any(|m| m.delivery == Delivery::Failed);
    let sent = tokio::time::Instant::now();
    core.chat.wait_for(failed).await.unwrap();
    assert_eq!(sent.elapsed().as_secs(), 10);
    // the room had it after all, and says so when the song is opened again
    let mut had = msg(70, 5, "hello");
    had["ts"] = json!(1_700_000_000_500u64);
    s.to_client.send(opened(json!([had]))).unwrap();
    let c = core.chat.wait_for(|c| !failed(c)).await.unwrap().clone();
    assert_eq!(c.songs[0].messages.len(), 1);
}

/// #1589: the typing line, polls and Mark unread cover a song's chat as they do a channel's.
#[tokio::test(start_paused = true)]
async fn a_songs_chat_has_the_typing_line_closing_polls_and_mark_unread() {
    let (mut core, s) = joined().await;
    let members = json!([{"id":2,"name":"bob","voice":false,"admin":false}]);
    s.to_client
        .send(json!({"t":"members","members":members}).to_string())
        .unwrap();
    let mut poll = msg(2, 2, "vote");
    // closed long ago by the test clock
    poll["poll"] = json!({"question":"?","options":["a","b"],"votes":{},"ends":9000});
    let chat = json!({"t":"jamChat","channel":"jam:s1","msgs":[msg(1, 2, "take one"), poll],"mine":[]});
    s.to_client.send(chat.to_string()).unwrap();
    let c = core.chat.wait_for(|c| !c.songs.is_empty()).await.unwrap().clone();
    assert!(
        c.songs[0].messages[1].poll.as_ref().unwrap().closed,
        "its time has passed"
    );

    let typing = json!({"t":"typing","id":2,"channel":"jam:s1"});
    s.to_client.send(typing.to_string()).unwrap();
    // a channel list from the room says nothing of the songs' chats
    let channels = json!({"t":"channels","channels":["general","new"],"topics":{}});
    s.to_client.send(channels.to_string()).unwrap();
    let c = core.chat.wait_for(|c| c.channels.len() == 2).await.unwrap().clone();
    assert_eq!(c.songs[0].typing, ["bob"]);

    core.commands
        .send(Command::MarkRead {
            channel: "jam:s1".into(),
        })
        .unwrap();
    core.chat.wait_for(|c| c.songs[0].unread == 0).await.unwrap();
    core.commands
        .send(Command::MarkUnread {
            channel: "jam:s1".into(),
            id: pf_proto::MsgId(2),
        })
        .unwrap();
    let marked = tokio::time::timeout(
        std::time::Duration::from_secs(1),
        core.chat.wait_for(|c| c.songs[0].unread == 1),
    );
    assert!(marked.await.is_ok(), "marked unread");
}
