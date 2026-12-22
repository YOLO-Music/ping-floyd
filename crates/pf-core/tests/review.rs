//! The review fixes of #921, one fake-socket test each.
#![allow(clippy::needless_pass_by_value)] // json! arguments, built at the call
#![allow(clippy::unwrap_used)] // test helpers

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use pf_core::testing::{FakeNet, FakeSocket, ServerEnd, TestClock};
use pf_core::{Command, Core, Delivery, Event, Identity, JoinRequest, Phase, RoomUrl, spawn, spawn_with};
use serde_json::{Value, json};

const NOW: u64 = 1_700_000_000_000; // TestClock's now_ms

fn start() -> (Core, FakeNet) {
    let (socket, net) = FakeSocket::new();
    let (core, task) = spawn(socket, TestClock::default());
    tokio::spawn(task);
    (core, net)
}

fn join_req(lite: bool, retry: bool) -> JoinRequest {
    JoinRequest {
        url: RoomUrl("ws://x/room/jam".into()),
        name: "alice".into(),
        password: "pw".into(),
        lite: lite.then(|| [("general".to_owned(), 5)].into()),
        retry,
        ..JoinRequest::default()
    }
}

fn join(core: &Core) {
    core.commands
        .send(Command::Join(Box::new(join_req(false, false))))
        .unwrap();
}

fn welcome(id: u32, secret: &str, resumed: bool, history: Value) -> String {
    json!({"t":"welcome","v":2,"id":id,"resume":secret,"resumed":resumed,"channels":["general"],"topics":{},
        "voiceChannels":["lounge"],"history":{"general":history},
        "mine":[],"pics":{},"profiles":{},"board":[],"emoji":[],"jams":[]})
    .to_string()
}

fn member(id: u32, name: &str, voice: &Value) -> Value {
    json!({"id":id,"name":name,"voice":voice,"admin":false})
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
    join(core);
    let mut s = net.accept().await.unwrap();
    next_json(&mut s).await;
    s.to_client.send(welcome(5, "s1", false, json!([]))).unwrap();
    s.to_client
        .send(
            json!({"t":"members","members":[member(2, "bob", &json!(false)), member(5, "alice", &json!(false))]})
                .to_string(),
        )
        .unwrap();
    core.people.wait_for(|p| p.members.len() == 2).await.unwrap();
    s
}

/// The socket drops and comes back with a resumed welcome carrying `history`; returns the new server end after its join.
async fn blip(net: &mut FakeNet, old: ServerEnd, history: Value) -> (ServerEnd, Value) {
    drop(old);
    let mut s = net.accept().await.unwrap();
    let j = next_json(&mut s).await;
    s.to_client.send(welcome(5, "s2", true, history)).unwrap();
    (s, j)
}

fn say(core: &Core, text: &str, reply: Option<pf_proto::Reply>) {
    core.commands
        .send(Command::SendChat {
            channel: "general".into(),
            text: text.into(),
            reply,
        })
        .unwrap();
}

fn rows(core: &Core) -> Vec<(String, String, Delivery)> {
    core.chat.borrow().channels[0]
        .messages
        .iter()
        .map(|m| (m.key.clone(), m.text.clone(), m.delivery))
        .collect()
}

#[tokio::test(start_paused = true)]
async fn f1_a_message_never_echoed_is_not_sent_after_10_s() {
    let (mut core, mut net) = start();
    let _s = joined(&mut core, &mut net).await;
    say(&core, "hi", None);
    core.chat
        .wait_for(|c| c.channels[0].messages.iter().any(|m| m.delivery == Delivery::Pending))
        .await
        .unwrap();
    core.chat
        .wait_for(|c| c.channels[0].messages.iter().any(|m| m.delivery == Delivery::Failed))
        .await
        .unwrap();
}

#[tokio::test(start_paused = true)]
async fn f1_after_a_drop_a_lost_message_is_not_sent_and_a_stored_one_is_not_doubled() {
    let (mut core, mut net) = start();
    let mut s = joined(&mut core, &mut net).await;
    say(&core, "lost", None);
    say(&core, "stored", None);
    next_json(&mut s).await;
    next_json(&mut s).await;
    // the room stored "stored" (its echo was lost in the drop), never saw "lost"
    let stored = json!([{"id":7,"channel":"general","from":5,"name":"alice","text":"stored","ts":NOW + 5}]);
    let (_s, _) = blip(&mut net, s, stored).await;
    core.room.wait_for(|r| r.phase == Phase::Joined).await.unwrap();
    let r = core
        .chat
        .wait_for(|c| c.channels[0].messages.iter().any(|m| m.delivery == Delivery::Failed))
        .await
        .unwrap()
        .channels[0]
        .messages
        .clone();
    assert_eq!(
        r.iter().map(|m| (m.text.as_str(), m.delivery)).collect::<Vec<_>>(),
        [("stored", Delivery::Sent), ("lost", Delivery::Failed)]
    );
}

#[tokio::test(start_paused = true)]
async fn f2_retry_and_send_while_reconnecting_keep_the_text_and_retry_keeps_its_reply() {
    let (mut core, mut net) = start();
    let mut s = joined(&mut core, &mut net).await;
    let reply = pf_proto::Reply {
        id: pf_proto::MsgId(1),
        name: "bob".into(),
        text: "old".into(),
    };
    say(&core, "re: bob", Some(reply));
    let sent = next_json(&mut s).await;
    s.to_client
        .send(json!({"t":"notice","text":"Slow down.","nonce":sent["nonce"]}).to_string())
        .unwrap();
    let key = core
        .chat
        .wait_for(|c| c.channels[0].messages.iter().any(|m| m.delivery == Delivery::Failed))
        .await
        .unwrap()
        .channels[0]
        .messages[0]
        .key
        .clone();
    drop(s);
    net.fail_next(1);
    core.room
        .wait_for(|r| matches!(r.phase, Phase::Reconnecting { .. }))
        .await
        .unwrap();
    core.commands
        .send(Command::Retry {
            channel: "general".into(),
            key,
        })
        .unwrap();
    say(&core, "typed while away", None);
    let r = core
        .chat
        .wait_for(|c| c.channels[0].messages.len() == 2)
        .await
        .unwrap()
        .channels[0]
        .messages
        .clone();
    assert!(
        r.iter().all(|m| m.delivery == Delivery::Failed),
        "both kept as Not sent"
    );
    // back: Retry sends the reply too
    let mut s = net.accept().await.unwrap();
    next_json(&mut s).await;
    s.to_client.send(welcome(5, "s2", true, json!([]))).unwrap();
    core.room.wait_for(|r| r.phase == Phase::Joined).await.unwrap();
    let key = rows(&core)[0].0.clone();
    core.commands
        .send(Command::Retry {
            channel: "general".into(),
            key,
        })
        .unwrap();
    let mut again = next_json(&mut s).await;
    while again["t"] != "chat" {
        again = next_json(&mut s).await;
    }
    assert_eq!(
        (again["text"].clone(), again["reply"]["name"].clone()),
        ("re: bob".into(), "bob".into())
    );
}

#[tokio::test(start_paused = true)]
async fn f3_status_is_sent_again_after_every_welcome() {
    let (mut core, mut net) = start();
    let mut s = joined(&mut core, &mut net).await;
    let status = Command::SetStatus {
        status: Some("brb".into()),
        emoji: None,
        presence: Some(pf_proto::Presence::Invisible),
        activity: None,
    };
    core.commands.send(status).unwrap();
    let want = json!({"t":"status","status":"brb","presence":"invisible"});
    assert_eq!(next_json(&mut s).await, want);
    let (mut s, _) = blip(&mut net, s, json!([])).await;
    assert_eq!(next_json(&mut s).await["t"], "voice");
    assert_eq!(next_json(&mut s).await, want);
    // and after a new id too
    drop(s);
    let mut s = net.accept().await.unwrap();
    next_json(&mut s).await;
    s.to_client.send(welcome(9, "s9", false, json!([]))).unwrap();
    assert_eq!(next_json(&mut s).await["t"], "voice");
    assert_eq!(next_json(&mut s).await, want);
}

#[derive(Clone, Default)]
struct Counting(Arc<AtomicU32>);

impl Identity for Counting {
    fn fresh(&self, _url: RoomUrl) -> impl Future<Output = Option<String>> + Send + use<> {
        std::future::ready(Some(format!("tok{}", self.0.fetch_add(1, Ordering::SeqCst) + 1)))
    }
}

#[tokio::test(start_paused = true)]
async fn f4_every_connect_asks_for_a_fresh_identity() {
    let (socket, mut net) = FakeSocket::new();
    let (mut core, task) = spawn_with(socket, TestClock::default(), Counting::default());
    tokio::spawn(task);
    join(&core);
    let mut s = net.accept().await.unwrap();
    assert_eq!(next_json(&mut s).await["identity"], "tok1");
    s.to_client.send(welcome(5, "s1", false, json!([]))).unwrap();
    core.room.wait_for(|r| r.phase == Phase::Joined).await.unwrap();
    let (_s, j) = blip(&mut net, s, json!([])).await;
    assert_eq!(j["identity"], "tok2", "not the first token again");
}

#[tokio::test(start_paused = true)]
async fn f5_a_rename_survives_a_reconnect() {
    let (mut core, mut net) = start();
    let mut s = joined(&mut core, &mut net).await;
    core.commands.send(Command::Rename("al".into())).unwrap();
    next_json(&mut s).await;
    s.to_client
        .send(json!({"t":"members","members":[member(5, "al", &json!(false))]}).to_string())
        .unwrap();
    core.people.wait_for(|p| p.members.len() == 1).await.unwrap();
    let (_s, j) = blip(&mut net, s, json!([])).await;
    assert_eq!(j["name"], "al");
}

#[tokio::test(start_paused = true)]
async fn f7_what_was_deleted_while_away_is_gone_after_the_welcome() {
    let (mut core, mut net) = start();
    join(&core);
    let mut s = net.accept().await.unwrap();
    next_json(&mut s).await;
    let two = json!([{"id":1,"channel":"general","from":2,"name":"bob","text":"a","ts":1},{"id":2,"channel":"general","from":2,"name":"bob","text":"b","ts":2}]);
    s.to_client.send(welcome(5, "s1", false, two)).unwrap();
    core.chat
        .wait_for(|c| c.channels.first().is_some_and(|c| c.messages.len() == 2))
        .await
        .unwrap();
    let only_b = json!([{"id":2,"channel":"general","from":2,"name":"bob","text":"b","ts":2}]);
    let (_s, _) = blip(&mut net, s, only_b).await;
    core.chat.wait_for(|c| c.channels[0].messages.len() == 1).await.unwrap();
    assert_eq!(rows(&core)[0].1, "b");
}

#[tokio::test(start_paused = true)]
async fn f8_lite_carries_on_across_a_reconnect_and_retries_a_failed_first_connect() {
    let (mut core, mut net) = start();
    net.fail_next(1);
    core.commands
        .send(Command::Join(Box::new(join_req(true, false))))
        .unwrap();
    core.room
        .wait_for(|r| matches!(r.phase, Phase::Reconnecting { attempt: 1 }))
        .await
        .unwrap();
    let mut s = net.accept().await.unwrap();
    next_json(&mut s).await;
    let lite = |id: u32, msgs: Value| {
        json!({"t":"welcome","v":2,"id":id,"lite":true,"channels":["general"],"voiceChannels":[],"history":{"general":msgs},"mine":[],"latest":{}}).to_string()
    };
    s.to_client
        .send(lite(
            7,
            json!([{"id":3,"channel":"general","from":2,"name":"bob","text":"one","ts":9000}]),
        ))
        .unwrap();
    core.chat
        .wait_for(|c| c.channels.first().is_some_and(|c| c.messages.len() == 1))
        .await
        .unwrap();
    drop(s);
    let mut s = net.accept().await.unwrap();
    let j = next_json(&mut s).await;
    assert_eq!(j["lite"]["since"]["general"], 9000, "since moved forward");
    s.to_client
        .send(lite(
            8,
            json!([{"id":4,"channel":"general","from":2,"name":"bob","text":"two","ts":9500}]),
        ))
        .unwrap();
    core.chat.wait_for(|c| c.channels[0].messages.len() == 2).await.unwrap();
    while let Ok(e) = core.events.try_recv() {
        assert!(!matches!(e, Event::SessionReset), "a lite reconnect is a continuation");
    }
}

#[tokio::test(start_paused = true)]
async fn f9_a_new_id_puts_us_back_in_voice_muted_as_before() {
    let (mut core, mut net) = start();
    let mut s = joined(&mut core, &mut net).await;
    core.commands.send(Command::SetVoice(Some("lounge".into()))).unwrap();
    core.commands
        .send(Command::SetMic {
            muted: true,
            deafened: true,
        })
        .unwrap();
    next_json(&mut s).await;
    next_json(&mut s).await;
    drop(s);
    let mut s = net.accept().await.unwrap();
    next_json(&mut s).await;
    s.to_client.send(welcome(9, "s9", false, json!([]))).unwrap(); // not resumed
    assert_eq!(
        next_json(&mut s).await,
        json!({"t":"voice","joined":true,"channel":"lounge"})
    );
    assert_eq!(next_json(&mut s).await, json!({"t":"mic","muted":true,"deafened":true}));
}

#[tokio::test(start_paused = true)]
async fn f10_a_ghost_stays_in_the_call_until_back_in_voice_and_names_match_in_any_case() {
    let (mut core, mut net) = start();
    join(&core);
    let mut s = net.accept().await.unwrap();
    next_json(&mut s).await;
    s.to_client.send(welcome(5, "s1", false, json!([]))).unwrap();
    let roster = |bob: &Value| {
        json!({"t":"members","members":[member(2, "bob", bob), member(5, "alice", &json!(false))]}).to_string()
    };
    s.to_client.send(roster(&json!("lounge"))).unwrap();
    core.people.wait_for(|p| p.members.len() == 2).await.unwrap();
    let (s, _) = blip(&mut net, s, json!([])).await;
    // the room restarted: bob is back, but not in voice yet
    s.to_client.send(roster(&json!(false))).unwrap();
    let p = core
        .people
        .wait_for(|p| p.members.len() == 2 && p.members.iter().any(|m| m.name == "bob"))
        .await
        .unwrap()
        .clone();
    let bob = p.members.iter().find(|m| m.name == "bob").unwrap();
    assert_eq!(
        bob.voice,
        pf_proto::Voice::In("lounge".into()),
        "still shown in the call"
    );
    // back in voice: the ghost is let go and the roster's own state shows
    s.to_client.send(roster(&json!("lounge"))).unwrap();
    core.people
        .wait_for(|p| p.members.iter().all(|m| !m.ghost))
        .await
        .unwrap();
    // a ghost whose name is back under another id, in other case, goes at once
    let (mut core, mut net) = start();
    let s = joined(&mut core, &mut net).await;
    s.to_client.send("{\"t\":\"ping\"}".into()).ok();
    let (s, _) = blip(&mut net, s, json!([])).await;
    s.to_client
        .send(
            json!({"t":"members","members":[member(5, "alice", &json!(false)), member(8, "BOB", &json!(false))]})
                .to_string(),
        )
        .unwrap();
    let p = core.people.wait_for(|p| p.members.len() == 2).await.unwrap().clone();
    assert!(p.members.iter().all(|m| !m.ghost));
}

#[tokio::test(start_paused = true)]
async fn f11_a_connect_that_never_opens_times_out_and_is_tried_again() {
    let (mut core, mut net) = start();
    net.hang_next(1);
    core.commands
        .send(Command::Join(Box::new(join_req(false, true))))
        .unwrap();
    core.room
        .wait_for(|r| matches!(r.phase, Phase::Reconnecting { .. }))
        .await
        .unwrap();
    let mut s = net.accept().await.unwrap();
    next_json(&mut s).await;
    s.to_client.send(welcome(5, "s1", false, json!([]))).unwrap();
    core.room.wait_for(|r| r.phase == Phase::Joined).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn f13_a_pendings_row_key_stays_when_the_rooms_copy_arrives() {
    let (mut core, mut net) = start();
    let mut s = joined(&mut core, &mut net).await;
    say(&core, "hello", None);
    let sent = next_json(&mut s).await;
    let before = rows(&core)[0].0.clone();
    s.to_client
        .send(json!({"t":"chat","msg":{"id":9,"channel":"general","from":5,"name":"alice","text":"hello","ts":NOW},"nonce":sent["nonce"]}).to_string())
        .unwrap();
    core.chat
        .wait_for(|c| c.channels[0].messages[0].delivery == Delivery::Sent)
        .await
        .unwrap();
    assert_eq!(rows(&core)[0].0, before);
}

/// Whoever is signed in now: `None` signed out.
#[derive(Clone, Default)]
struct Whose(Arc<std::sync::Mutex<Option<&'static str>>>);

impl Identity for Whose {
    fn fresh(&self, _url: RoomUrl) -> impl Future<Output = Option<String>> + Send + use<> {
        std::future::ready(self.0.lock().unwrap().map(pf_core::testing::identity))
    }
    fn signed_in(&self) -> bool {
        self.0.lock().unwrap().is_some()
    }
}

#[tokio::test(start_paused = true)]
async fn the_next_person_gets_a_new_id_and_none_of_the_last_ones_direct_messages() {
    for asked in [true, false] {
        let (socket, mut net) = FakeSocket::new();
        let who = Whose::default();
        *who.0.lock().unwrap() = Some("ann");
        let (mut core, task) = spawn_with(socket, TestClock::default(), who.clone());
        tokio::spawn(task);
        join(&core);
        let mut s = net.accept().await.unwrap();
        next_json(&mut s).await;
        s.to_client.send(welcome(5, "s1", false, json!([]))).unwrap();
        core.room.wait_for(|r| r.phase == Phase::Joined).await.unwrap();
        let song = json!({"t":"jamChat","channel":"jam:s1","msgs":[],"mine":[]});
        s.to_client.send(song.to_string()).unwrap();
        core.chat.wait_for(|c| !c.songs.is_empty()).await.unwrap();
        core.commands.send(Command::SetVoice(Some("lounge".into()))).unwrap();
        assert_eq!(next_json(&mut s).await["t"], "voice");
        let dm = json!({"t": "dm", "msg": {"from": 6, "to": 5, "name": "bob", "text": "to ann", "ts": 9}});
        s.to_client.send(dm.to_string()).unwrap();
        core.chat.wait_for(|c| !c.dms.is_empty()).await.unwrap();
        for channel in ["general", "jam:s1"] {
            let (channel, text) = (channel.into(), "ann's, not sent".into());
            let say = Command::SendChat {
                channel,
                text,
                reply: None,
            };
            core.commands.send(say).unwrap();
        }
        let unsent = |c: &pf_core::ChatVm| {
            let all = c.channels.iter().chain(&c.songs).flat_map(|c| &c.messages);
            all.filter(|m| m.text.starts_with("ann's")).count()
        };
        for _ in 0..2 {
            assert_eq!(next_json(&mut s).await["t"], "chat");
        }
        core.chat.wait_for(|c| unsent(c) == 2).await.unwrap();
        *who.0.lock().unwrap() = Some("zoe");
        if asked {
            let key = Some("zoes".to_owned());
            core.commands.send(Command::Reidentify { key }).unwrap();
            assert_eq!(next_json(&mut s).await["joined"], false, "friends hang up on ann");
            assert_eq!(next_json(&mut s).await["t"], "leave");
        } else {
            drop(s); // the line dropped before the app said it
        }
        let mut s = net.accept().await.unwrap();
        let j = next_json(&mut s).await;
        assert_eq!(j["identity"], pf_core::testing::identity("zoe"));
        assert!(j["resume"].is_null(), "not ann's id: {j}");
        if asked {
            assert_eq!(j["key"], "zoes");
        }
        core.chat.wait_for(|c| c.dms.is_empty()).await.unwrap();
        s.to_client.send(welcome(9, "s9", false, json!([]))).unwrap();
        let back = next_json(&mut s).await;
        assert_eq!(
            (&back["t"], &back["joined"]),
            (&json!("voice"), &json!(true)),
            "the call goes on"
        );
        assert_eq!(unsent(&core.chat.borrow()), 0, "zoe never gets ann's to send");
    }
}
