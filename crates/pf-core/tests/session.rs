//! The session against fakes: join, welcome, chat, resume, ghosts, reconnect backoff and the lockout answers.
#![allow(clippy::unwrap_used)] // test helpers

use std::time::Duration;

use pf_core::testing::{FakeNet, FakeSocket, ServerEnd, TestClock};
use pf_core::{Command, Core, Delivery, Event, JoinRequest, Phase, RoomUrl, spawn};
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
        if t != "ping" {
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
        clock.sleeps()[..3],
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
        .send(json!({"t":"error","msg":"Wrong password.","code":"privateServer"}).to_string())
        .unwrap();
    let r = core
        .room
        .wait_for(|r| matches!(r.phase, Phase::Failed(_)))
        .await
        .unwrap()
        .clone();
    let Phase::Failed(p) = r.phase else { unreachable!() };
    assert_eq!(
        (p.message.as_str(), p.code),
        ("Wrong password.", Some(pf_proto::ErrorCode::PrivateServer))
    );
    drop(s);
    tokio::time::sleep(Duration::from_secs(120)).await;
    assert!(clock.sleeps().is_empty() && net.accept_now().is_none(), "no retry");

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

fn join_signed_in(core: &Core) {
    let req = JoinRequest {
        url: RoomUrl("ws://x/room/jam".into()),
        name: "alice".into(),
        password: "pw".into(),
        identity: Some("old".into()),
        signed_in: true,
        ..JoinRequest::default()
    };
    core.commands.send(Command::Join(Box::new(req))).unwrap();
}

fn answer(url: &str, identity: Option<&str>) -> Command {
    Command::Identity {
        url: RoomUrl(url.into()),
        identity: identity.map(Into::into),
    }
}

async fn refused_private(net: &mut FakeNet) -> Value {
    let mut s = net.accept().await.unwrap();
    let join = next_json(&mut s).await;
    s.to_client
        .send(json!({"t":"error","msg":"This server is private.","code":"privateServer"}).to_string())
        .unwrap();
    join
}

#[tokio::test(start_paused = true)]
async fn a_private_server_refusal_asks_once_for_a_fresh_identity_and_joins_with_it() {
    let (mut core, mut net, clock) = start();
    join_signed_in(&core);
    assert_eq!(refused_private(&mut net).await["identity"], "old");
    assert_eq!(
        core.events.recv().await,
        Some(Event::IdentityNeeded(RoomUrl("ws://x/room/jam".into())))
    );
    assert_eq!(core.room.borrow().phase, Phase::Connecting, "not failed while it waits");
    // an answer for another room (a join since, now refused too) is not ours
    core.commands.send(answer("ws://y/room/other", Some("theirs"))).unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(net.accept_now().is_none(), "another room's identity is not used");
    core.commands.send(answer("ws://x/room/jam", Some("fresh"))).unwrap();
    let mut s = net.accept().await.unwrap();
    assert_eq!(next_json(&mut s).await["identity"], "fresh");
    s.to_client.send(welcome(5, "s1", false)).unwrap();
    core.room.wait_for(|r| r.phase == Phase::Joined).await.unwrap();
    assert_eq!(
        clock.sleeps(),
        [Duration::from_secs(5)],
        "the identity wait only; no backoff"
    );

    // refused again with the fresh one: fails, and doesn't ask twice
    join_signed_in(&core);
    refused_private(&mut net).await;
    assert!(matches!(core.events.recv().await, Some(Event::IdentityNeeded(_))));
    core.commands.send(answer("ws://x/room/jam", Some("fresh"))).unwrap();
    refused_private(&mut net).await;
    let r = core
        .room
        .wait_for(|r| matches!(r.phase, Phase::Failed(_)))
        .await
        .unwrap()
        .clone();
    assert!(matches!(r.phase, Phase::Failed(p) if p.message == "This server is private."));
    tokio::time::sleep(Duration::from_secs(120)).await;
    assert!(net.accept_now().is_none() && core.events.try_recv().is_err());
}

#[tokio::test(start_paused = true)]
async fn a_private_server_refusal_fails_when_no_identity_comes() {
    let (mut core, mut net, _clock) = start();
    // no answer within 5 s
    join_signed_in(&core);
    refused_private(&mut net).await;
    assert!(matches!(core.events.recv().await, Some(Event::IdentityNeeded(_))));
    tokio::time::sleep(Duration::from_millis(4900)).await;
    assert_eq!(core.room.borrow().phase, Phase::Connecting);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(matches!(core.room.borrow().phase, Phase::Failed(_)));
    core.commands.send(answer("ws://x/room/jam", Some("late"))).unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(net.accept_now().is_none(), "a late answer is ignored");

    // answered with none
    join_signed_in(&core);
    refused_private(&mut net).await;
    assert!(matches!(core.events.recv().await, Some(Event::IdentityNeeded(_))));
    core.commands.send(answer("ws://x/room/jam", None)).unwrap();
    core.room
        .wait_for(|r| matches!(r.phase, Phase::Failed(_)))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_secs(120)).await;
    assert!(net.accept_now().is_none(), "an empty answer never joins");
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
