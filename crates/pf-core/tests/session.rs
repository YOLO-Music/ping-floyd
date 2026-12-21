//! The session against fakes: join, welcome, chat, resume, ghosts, reconnect backoff and the lockout answers.
#![allow(clippy::unwrap_used)] // test helpers

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use pf_core::testing::{FakeNet, FakeSocket, ServerEnd, TestClock};
use pf_core::{Command, Core, Delivery, Event, Identity, JoinRequest, Phase, RoomUrl, spawn, spawn_with};
use serde_json::{Value, json};

fn start() -> (Core, FakeNet, TestClock) {
    let (socket, net) = FakeSocket::new();
    let clock = TestClock::default();
    let (core, task) = spawn(socket, clock.clone());
    tokio::spawn(task);
    (core, net, clock)
}

fn join(core: &Core, lite: bool) {
    let req = JoinRequest {
        url: RoomUrl("ws://x/room/jam".into()),
        name: "alice".into(),
        password: "pw".into(),
        lite: lite.then(|| [("general".to_owned(), 5)].into()),
        ..JoinRequest::default()
    };
    core.commands.send(Command::Join(Box::new(req))).unwrap();
}

fn welcome(id: u32, secret: &str, resumed: bool) -> String {
    json!({"t":"welcome","v":2,"id":id,"resume":secret,"resumed":resumed,"channels":["general"],"topics":{"general":"hi"},
        "voiceChannels":["lounge"],"history":{"general":[
            {"id":1,"channel":"general","from":2,"name":"bob","text":"old","ts":1000},
            {"id":2,"channel":"general","deleted":true}]},
        "mine":[],"pics":{},"profiles":{},"board":[],"emoji":[],"jams":[]})
    .to_string()
}

fn members(list: &[(u32, &str, Value)]) -> String {
    let m: Vec<Value> = list
        .iter()
        .map(|(id, n, v)| json!({"id":id,"name":n,"voice":v,"admin":false}))
        .collect();
    json!({"t":"members","members":m}).to_string()
}

async fn next_json(s: &mut ServerEnd) -> Value {
    loop {
        let t = s.from_client.recv().await.unwrap();
        // the room clock's round trips (`{"t":"time"}`) go out after each welcome: not what these look for
        if t != "ping" && !t.contains(r#""t":"time""#) {
            return serde_json::from_str(&t).unwrap();
        }
    }
}

async fn joined(core: &mut Core, net: &mut FakeNet) -> ServerEnd {
    join(core, false);
    let mut s = net.accept().await.unwrap();
    assert_eq!(next_json(&mut s).await["t"], "join");
    s.to_client.send(welcome(5, "s1", false)).unwrap();
    s.to_client
        .send(members(&[(2, "bob", json!(false)), (5, "alice", json!(false))]))
        .unwrap();
    core.people.wait_for(|p| p.members.len() == 2).await.unwrap();
    s
}

#[tokio::test(start_paused = true)]
async fn join_welcome_roster_and_history() {
    let (mut core, mut net, _) = start();
    join(&core, false);
    let mut s = net.accept().await.unwrap();
    assert_eq!(s.url, "ws://x/room/jam");
    let j = next_json(&mut s).await;
    assert_eq!(
        (j["t"].clone(), j["v"].clone(), j["name"].clone(), j["password"].clone()),
        ("join".into(), 2.into(), "alice".into(), "pw".into())
    );
    assert!(j.get("resume").is_none() && j.get("lite").is_none());
    s.to_client.send(welcome(5, "s1", false)).unwrap();
    s.to_client
        .send(members(&[(2, "bob", json!("lounge")), (5, "alice", json!(false))]))
        .unwrap();
    let chat = core.chat.wait_for(|c| !c.channels.is_empty()).await.unwrap().clone();
    assert_eq!(chat.channels[0].topic, "hi");
    // the tombstone in the history is dropped; bob's message is theirs, not ours
    assert_eq!(chat.channels[0].messages.len(), 1);
    assert!(!chat.channels[0].messages[0].mine);
    let people = core.people.wait_for(|p| p.members.len() == 2).await.unwrap().clone();
    assert!(people.members[1].is_me);
    assert_eq!(people.members[0].voice, pf_proto::Voice::In("lounge".into()));
    let room = core.room.borrow().clone();
    assert_eq!(
        (room.phase, room.me, room.voice_channels),
        (Phase::Joined, Some(pf_proto::MemberId(5)), vec!["lounge".to_owned()])
    );
}

#[tokio::test(start_paused = true)]
async fn chat_shows_pending_then_the_rooms_copy_replaces_it() {
    let (mut core, mut net, _) = start();
    let mut s = joined(&mut core, &mut net).await;
    core.commands
        .send(Command::SendChat {
            channel: "general".into(),
            text: "hello".into(),
            reply: None,
        })
        .unwrap();
    let sent = next_json(&mut s).await;
    assert_eq!(
        (sent["t"].clone(), sent["text"].clone()),
        ("chat".into(), "hello".into())
    );
    let m = core
        .chat
        .wait_for(|c| c.channels[0].messages.iter().any(|m| m.delivery == Delivery::Pending))
        .await
        .unwrap()
        .channels[0]
        .messages[1]
        .clone();
    assert!(m.mine && m.id.is_none());
    let echo = json!({"t":"chat","msg":{"id":9,"channel":"general","from":5,"name":"alice","text":"hello","ts":2000},"nonce":sent["nonce"]});
    s.to_client.send(echo.to_string()).unwrap();
    let c = core
        .chat
        .wait_for(|c| c.channels[0].messages.iter().all(|m| m.delivery == Delivery::Sent))
        .await
        .unwrap()
        .clone();
    assert_eq!(c.channels[0].messages.len(), 2, "one copy");
    assert!(c.channels[0].messages[1].mine);
    // a friend's message arrives as it does
    s.to_client
        .send(
            json!({"t":"chat","msg":{"id":10,"channel":"general","from":2,"name":"bob","text":"yo","ts":3000}})
                .to_string(),
        )
        .unwrap();
    core.chat.wait_for(|c| c.channels[0].messages.len() == 3).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_refused_message_is_not_sent_and_retry_sends_it_once() {
    let (mut core, mut net, _) = start();
    let mut s = joined(&mut core, &mut net).await;
    core.commands
        .send(Command::SendChat {
            channel: "general".into(),
            text: "spam".into(),
            reply: None,
        })
        .unwrap();
    let nonce = next_json(&mut s).await["nonce"].clone();
    s.to_client
        .send(json!({"t":"notice","text":"Slow down.","nonce":nonce}).to_string())
        .unwrap();
    let failed = core
        .chat
        .wait_for(|c| c.channels[0].messages.iter().any(|m| m.delivery == Delivery::Failed))
        .await
        .unwrap()
        .channels[0]
        .messages[1]
        .clone();
    assert_eq!(core.events.recv().await, Some(Event::Notice("Slow down.".into())));
    core.commands
        .send(Command::Retry {
            channel: "general".into(),
            key: failed.key,
        })
        .unwrap();
    assert_eq!(next_json(&mut s).await["text"], "spam");
    core.chat
        .wait_for(|c| c.channels[0].messages.iter().all(|m| m.delivery != Delivery::Failed))
        .await
        .unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_dropped_socket_reconnects_with_backoff_and_resume_keeping_state_and_ghosts() {
    let (mut core, mut net, clock) = start();
    let s = joined(&mut core, &mut net).await;
    core.commands.send(Command::SetVoice(Some("lounge".into()))).unwrap();
    core.commands
        .send(Command::SetMic {
            muted: true,
            deafened: false,
        })
        .unwrap();
    drop(s); // the server goes away
    net.fail_next(2); // two tries find it still down: 1 s, 2 s, then 4 s
    core.room
        .wait_for(|r| matches!(r.phase, Phase::Reconnecting { .. }))
        .await
        .unwrap();
    let mut s = net.accept().await.unwrap();
    let j = next_json(&mut s).await;
    assert_eq!(j["resume"], json!({"id":5,"secret":"s1"}));
    assert_eq!(
        backoffs(&clock)[..3],
        [Duration::from_secs(1), Duration::from_secs(2), Duration::from_secs(4)]
    );
    s.to_client.send(welcome(5, "s2", true)).unwrap();
    // the room forgot our voice and mute: sent again
    assert_eq!(
        next_json(&mut s).await,
        json!({"t":"voice","joined":true,"channel":"lounge"})
    );
    assert_eq!(
        next_json(&mut s).await,
        json!({"t":"mic","muted":true,"deafened":false})
    );
    core.room.wait_for(|r| r.phase == Phase::Joined).await.unwrap();
    // history merged, not doubled
    assert_eq!(core.chat.borrow().channels[0].messages.len(), 1);
    // bob isn't back yet: a ghost until they are (or 20 s)
    s.to_client.send(members(&[(5, "alice", json!(false))])).unwrap();
    let p = core
        .people
        .wait_for(|p| p.members.iter().any(|m| m.ghost))
        .await
        .unwrap()
        .clone();
    assert_eq!(
        p.members
            .iter()
            .filter(|m| m.ghost)
            .map(|m| m.name.as_str())
            .collect::<Vec<_>>(),
        ["bob"]
    );
    // a reconnect shows no event; the next welcome's secret is the one used after
    core.people
        .wait_for(|p| p.members.iter().all(|m| !m.ghost))
        .await
        .unwrap();
    drop(s);
    let mut s = net.accept().await.unwrap();
    assert_eq!(next_json(&mut s).await["resume"]["secret"], "s2");
}

#[tokio::test(start_paused = true)]
async fn a_friend_back_under_another_id_or_gone_is_not_a_ghost() {
    let (mut core, mut net, _) = start();
    let s = joined(&mut core, &mut net).await;
    drop(s);
    let mut s = net.accept().await.unwrap();
    next_json(&mut s).await;
    s.to_client.send(welcome(5, "s2", true)).unwrap();
    s.to_client
        .send(members(&[(5, "alice", json!(false)), (8, "bob", json!(false))]))
        .unwrap();
    let p = core.people.wait_for(|p| p.members.len() == 2).await.unwrap().clone();
    assert!(p.members.iter().all(|m| !m.ghost));
}

#[tokio::test(start_paused = true)]
async fn a_friend_who_drops_from_the_call_is_held_and_one_who_leaves_is_not() {
    let (mut core, mut net, _) = start();
    let mut s = joined(&mut core, &mut net).await;
    core.commands.send(Command::SetVoice(Some("lounge".into()))).unwrap();
    next_json(&mut s).await;
    let lounge = || json!("lounge");
    let all = [(5, "alice", lounge()), (8, "bob", lounge())];
    s.to_client.send(members(&all)).unwrap();
    core.people.wait_for(|p| p.members.len() == 2).await.unwrap();
    // bob's socket drops: no `gone`
    s.to_client.send(members(&all[..1])).unwrap();
    let p = core
        .people
        .wait_for(|p| p.members.iter().any(|m| m.ghost))
        .await
        .unwrap()
        .clone();
    assert_eq!(p.members.len(), 2);
    // never back: gone after 20 s (the paused clock runs ahead by itself)
    core.people.wait_for(|p| p.members.len() == 1).await.unwrap();
    s.to_client.send(members(&all)).unwrap();
    core.people.wait_for(|p| p.members.len() == 2).await.unwrap();
    // bob leaves: the room says so, and no ghost stays
    let mut left: serde_json::Value = serde_json::from_str(&members(&all[..1])).unwrap();
    left["gone"] = json!(8);
    s.to_client.send(left.to_string()).unwrap();
    let p = core.people.wait_for(|p| p.members.len() == 1).await.unwrap().clone();
    assert!(!p.members[0].ghost);
}

#[tokio::test(start_paused = true)]
async fn leaving_the_room_or_switching_leaves_voice_first() {
    let (mut core, mut net, _) = start();
    for switch in [false, true] {
        let mut s = joined(&mut core, &mut net).await;
        core.commands.send(Command::SetVoice(Some("lounge".into()))).unwrap();
        next_json(&mut s).await;
        if switch {
            join(&core, false);
        } else {
            core.commands.send(Command::Leave).unwrap();
        }
        assert_eq!(next_json(&mut s).await, json!({"t":"voice","joined":false}));
        if !switch {
            assert_eq!(next_json(&mut s).await, json!({"t":"leave"}));
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_reconnect_hands_the_room_our_running_click() {
    let (mut core, mut net, _) = start();
    let mut s = joined(&mut core, &mut net).await;
    core.commands.send(Command::SetVoice(Some("lounge".into()))).unwrap();
    next_json(&mut s).await;
    s.to_client
        .send(json!({"t":"click","id":2,"bpm":120,"beats":4,"at":1000}).to_string())
        .unwrap();
    s.to_client.send(members(&[(5, "alice", json!("lounge"))])).unwrap();
    core.people.wait_for(|p| p.members.len() == 1).await.unwrap();
    drop(s);
    let mut s = net.accept().await.unwrap();
    next_json(&mut s).await;
    s.to_client.send(welcome(5, "s2", true)).unwrap();
    let mut said = next_json(&mut s).await;
    while said["t"] != "voice" {
        said = next_json(&mut s).await;
    }
    assert_eq!(
        (&said["click"]["bpm"], &said["click"]["id"]),
        (&json!(120.0), &json!(2))
    );
}

#[tokio::test(start_paused = true)]
async fn a_new_id_clears_everything_and_says_so() {
    let (mut core, mut net, _) = start();
    let s = joined(&mut core, &mut net).await;
    drop(s);
    let mut s = net.accept().await.unwrap();
    next_json(&mut s).await;
    s.to_client.send(welcome(9, "s9", false)).unwrap(); // not resumed: a new id
    assert_eq!(core.events.recv().await, Some(Event::SessionReset));
    core.room
        .wait_for(|r| r.me == Some(pf_proto::MemberId(9)))
        .await
        .unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_refused_join_fails_without_retrying_and_a_deleted_room_removes() {
    let (mut core, mut net, clock) = start();
    join(&core, false);
    let mut s = net.accept().await.unwrap();
    next_json(&mut s).await;
    s.to_client
        .send(json!({"t":"error","msg":"Wrong password."}).to_string())
        .unwrap();
    let r = core
        .room
        .wait_for(|r| matches!(r.phase, Phase::Failed(_)))
        .await
        .unwrap()
        .clone();
    let Phase::Failed(p) = r.phase else { unreachable!() };
    assert_eq!((p.message.as_str(), p.code), ("Wrong password.", None));
    drop(s);
    tokio::time::sleep(Duration::from_secs(120)).await;
    assert!(backoffs(&clock).is_empty() && net.accept_now().is_none(), "no retry");

    let s = joined(&mut core, &mut net).await;
    s.to_client
        .send(json!({"t":"error","msg":"This room was deleted.","code":"deleted"}).to_string())
        .unwrap();
    core.room
        .wait_for(|r| matches!(r.phase, Phase::Removed(_)))
        .await
        .unwrap();
    drop(s);
    tokio::time::sleep(Duration::from_secs(120)).await;
    assert!(net.accept_now().is_none(), "a deleted room is never rejoined");
}

#[tokio::test(start_paused = true)]
async fn lite_join_sends_since_and_never_resumes() {
    let (mut core, mut net, _) = start();
    join(&core, true);
    let mut s = net.accept().await.unwrap();
    let j = next_json(&mut s).await;
    assert_eq!(j["lite"], json!({"since":{"general":5}}));
    s.to_client.send(json!({"t":"welcome","v":2,"id":7,"lite":true,"channels":["general"],"voiceChannels":["lounge"],
        "history":{"general":[{"id":3,"channel":"general","from":2,"name":"bob","text":"new","ts":2000}]},"mine":[],"latest":{"general":2000}}).to_string()).unwrap();
    let c = core.chat.wait_for(|c| !c.channels.is_empty()).await.unwrap().clone();
    assert_eq!(c.channels[0].messages[0].text, "new");
    assert!(core.room.borrow().lite);
    drop(s); // a dropped lite socket just joins lite again
    let mut s = net.accept().await.unwrap();
    let j = next_json(&mut s).await;
    assert!(j.get("resume").is_none() && j.get("lite").is_some());
}

#[tokio::test(start_paused = true)]
async fn presence_status_and_rename_go_out_as_the_protocol_says() {
    let (mut core, mut net, _) = start();
    let mut s = joined(&mut core, &mut net).await;
    core.commands
        .send(Command::SetStatus {
            status: Some("jamming".into()),
            emoji: None,
            presence: Some(pf_proto::Presence::Dnd),
            activity: None,
        })
        .unwrap();
    assert_eq!(
        next_json(&mut s).await,
        json!({"t":"status","status":"jamming","presence":"dnd"})
    );
    core.commands.send(Command::Rename("al".into())).unwrap();
    assert_eq!(next_json(&mut s).await, json!({"t":"rename","name":"al"}));
    s.to_client.send(json!({"t":"members","members":[{"id":5,"name":"al","voice":false,"admin":false,"presence":"dnd","status":"jamming","muted":true}]}).to_string()).unwrap();
    let p = core.people.wait_for(|p| p.members.len() == 1).await.unwrap().clone();
    assert_eq!(
        (
            p.members[0].name.as_str(),
            p.members[0].muted,
            p.members[0].presence.clone()
        ),
        ("al", true, Some(pf_proto::Presence::Dnd))
    );
}

/// The reconnect waits (1 s, 2 s, 4 …), not the 10 s send deadline, 15 s connect limit or 20 s ghost timer.
fn backoffs(clock: &TestClock) -> Vec<Duration> {
    clock
        .sleeps()
        .into_iter()
        .filter(|d| *d < Duration::from_secs(8))
        .collect()
}

/// An account whose first fetch was too slow (`None`), then "tok2", "tok3" …
#[derive(Clone, Default)]
struct SlowFirst(Arc<AtomicU32>);

impl Identity for SlowFirst {
    fn fresh(&self, _url: RoomUrl) -> impl Future<Output = Option<String>> + Send + use<> {
        let n = self.0.fetch_add(1, Ordering::SeqCst) + 1;
        std::future::ready((n > 1).then(|| format!("tok{n}")))
    }
}

fn private(s: &ServerEnd) {
    s.to_client
        .send(json!({"t":"error","msg":"This server is private.","code":"privateServer"}).to_string())
        .unwrap();
}

async fn failed_with(core: &mut Core) -> pf_core::Problem {
    let r = core
        .room
        .wait_for(|r| matches!(r.phase, Phase::Failed(_)))
        .await
        .unwrap()
        .clone();
    let Phase::Failed(p) = r.phase else { unreachable!() };
    p
}

#[tokio::test(start_paused = true)]
async fn a_private_server_refusal_retries_once_with_a_fresh_identity() {
    let (socket, mut net) = FakeSocket::new();
    let clock = TestClock::default();
    let (mut core, task) = spawn_with(socket, clock.clone(), SlowFirst::default());
    tokio::spawn(task);
    join(&core, false);
    let mut s = net.accept().await.unwrap();
    assert_eq!(
        next_json(&mut s).await["identity"],
        Value::Null,
        "the first fetch ran out"
    );
    private(&s);
    let mut s = net.accept().await.unwrap();
    assert_eq!(
        next_json(&mut s).await["identity"],
        "tok2",
        "joins again at once with a fresh one"
    );
    s.to_client.send(welcome(5, "s1", false)).unwrap();
    core.room.wait_for(|r| r.phase == Phase::Joined).await.unwrap();
    assert!(backoffs(&clock).is_empty(), "no backoff");

    // refused again with the fresh one: fails with the room's words, no third try
    join(&core, false);
    let mut s = net.accept().await.unwrap();
    next_json(&mut s).await;
    private(&s);
    let mut s = net.accept().await.unwrap();
    next_json(&mut s).await;
    private(&s);
    assert_eq!(failed_with(&mut core).await.message, "This server is private.");
    tokio::time::sleep(Duration::from_secs(120)).await;
    assert!(net.accept_now().is_none(), "retried once only");
}

#[tokio::test(start_paused = true)]
async fn a_private_server_retry_that_cannot_connect_fails_with_the_refusal() {
    let (mut core, mut net, _clock) = start();
    join(&core, false);
    let mut s = net.accept().await.unwrap();
    next_json(&mut s).await;
    net.fail_next(1);
    private(&s);
    let p = failed_with(&mut core).await;
    assert_eq!(
        (p.message.as_str(), p.code),
        ("This server is private.", Some(pf_proto::ErrorCode::PrivateServer)),
        "not \"Could not reach\""
    );
    tokio::time::sleep(Duration::from_secs(120)).await;
    assert!(net.accept_now().is_none());
}

#[tokio::test(start_paused = true)]
async fn a_taken_name_fails_the_join_with_the_rooms_words() {
    let (mut core, mut net, _clock) = start();
    join(&core, false);
    let mut s = net.accept().await.unwrap();
    next_json(&mut s).await;
    s.to_client
        .send(json!({"t":"error","msg":"Someone here is already called alice."}).to_string())
        .unwrap();
    assert_eq!(
        failed_with(&mut core).await.message,
        "Someone here is already called alice.",
        "the join screen shows the room's words"
    );
    tokio::time::sleep(Duration::from_secs(120)).await;
    assert!(net.accept_now().is_none(), "not retried");
}
