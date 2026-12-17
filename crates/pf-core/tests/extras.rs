//! Chat extras against fakes: edits, deletes, reactions, pins, polls, pictures, direct messages, read state, typing.
#![allow(clippy::unwrap_used, clippy::too_many_lines, clippy::needless_pass_by_value)] // test helpers; each test is one story

use std::time::Duration;

use pf_core::testing::{FakeNet, FakeSocket, ServerEnd, TestClock};
use pf_core::{Command, Core, Delivery, JoinRequest, RoomUrl, spawn};
use pf_proto::{MemberId, MsgId};
use serde_json::{Value, json};

fn start() -> (Core, FakeNet) {
    let (socket, net) = FakeSocket::new();
    let (core, task) = spawn(socket, TestClock::default());
    tokio::spawn(task);
    (core, net)
}

fn welcome() -> String {
    json!({"t":"welcome","v":2,"id":5,"resume":"s1","resumed":false,"channels":["general"],"topics":{},
        "voiceChannels":[],"history":{"general":[
            {"id":1,"channel":"general","from":2,"name":"bob","text":"old","ts":1000}]},
        "mine":[],"pics":{},"profiles":{},"board":[],"emoji":[],"jams":[]})
    .to_string()
}

fn roster(ids: &[(u32, &str)]) -> String {
    let m: Vec<Value> = ids
        .iter()
        .map(|(id, n)| json!({"id":id,"name":n,"voice":false,"admin":false}))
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

/// Joined as alice (5) with bob (2) here; `identity` makes the session a signed-in one.
async fn joined(identity: Option<&str>) -> (Core, ServerEnd) {
    let (mut core, mut net) = start();
    let req = JoinRequest {
        url: RoomUrl("ws://x/room/jam".into()),
        name: "alice".into(),
        password: "pw".into(),
        identity: identity.map(str::to_owned),
        ..JoinRequest::default()
    };
    core.commands.send(Command::Join(Box::new(req))).unwrap();
    let mut s = net.accept().await.unwrap();
    assert_eq!(next_json(&mut s).await["t"], "join");
    s.to_client.send(welcome()).unwrap();
    s.to_client.send(roster(&[(2, "bob"), (5, "alice")])).unwrap();
    core.people.wait_for(|p| p.members.len() == 2).await.unwrap();
    core.chat
        .wait_for(|c| !c.channels.is_empty() && !c.channels[0].messages.is_empty())
        .await
        .unwrap();
    (core, s)
}

fn msg(id: u32, from: u32, name: &str, text: &str, ts: u64, extra: Value) -> Value {
    let mut m = json!({"id":id,"channel":"general","from":from,"name":name,"text":text,"ts":ts});
    for (k, v) in extra.as_object().unwrap() {
        m[k] = v.clone();
    }
    m
}

fn update(m: Value) -> String {
    json!({"t":"update","msg":m}).to_string()
}

#[tokio::test(start_paused = true)]
async fn edit_react_pin_and_delete_go_out_and_show_when_the_room_says_so() {
    let (mut core, mut s) = joined(None).await;
    let g = |c: &Core| c.chat.borrow().channels[0].clone();
    let id = MsgId(1);
    let ch = || "general".to_owned();
    core.commands
        .send(Command::Edit {
            channel: ch(),
            id: id.clone(),
            text: "new".into(),
        })
        .unwrap();
    assert_eq!(
        next_json(&mut s).await,
        json!({"t":"edit","channel":"general","id":1,"text":"new"})
    );
    // an empty edit is not sent: the next frame is the reaction
    core.commands
        .send(Command::Edit {
            channel: ch(),
            id: id.clone(),
            text: "  ".into(),
        })
        .unwrap();
    core.commands
        .send(Command::React {
            channel: ch(),
            id: id.clone(),
            emoji: "🎸".into(),
        })
        .unwrap();
    assert_eq!(
        next_json(&mut s).await,
        json!({"t":"react","channel":"general","id":1,"emoji":"🎸"})
    );
    core.commands
        .send(Command::Pin {
            channel: ch(),
            id: id.clone(),
            pinned: true,
        })
        .unwrap();
    assert_eq!(
        next_json(&mut s).await,
        json!({"t":"pin","channel":"general","id":1,"pinned":true})
    );

    // nothing changes until the room's update; then the same row (stable key) shows all of it
    let key = g(&core).messages[0].key.clone();
    let m = msg(
        1,
        2,
        "bob",
        "new",
        1000,
        json!({"edited":true,"pinned":true,"reactions":{"🎸":["alice","bob"],"🔥":["bob"]}}),
    );
    s.to_client.send(update(m)).unwrap();
    let c = core
        .chat
        .wait_for(|c| c.channels[0].messages[0].edited)
        .await
        .unwrap()
        .channels[0]
        .clone();
    let row = &c.messages[0];
    assert_eq!(
        (row.key.as_str(), row.text.as_str(), row.pinned),
        (key.as_str(), "new", true)
    );
    let chips: Vec<(String, usize, bool)> = row
        .reactions
        .iter()
        .map(|r| (r.emoji.clone(), r.who.len(), r.mine))
        .collect();
    assert_eq!(chips, [("🎸".into(), 2, true), ("🔥".into(), 1, false)]);

    // the pin list: asked for, answered, then kept in step
    core.commands.send(Command::Pins { channel: ch() }).unwrap();
    assert_eq!(next_json(&mut s).await, json!({"t":"pins","channel":"general"}));
    s.to_client
        .send(
            json!({"t":"pins","channel":"general","msgs":[msg(1, 2, "bob", "new", 1000, json!({"pinned":true}))]})
                .to_string(),
        )
        .unwrap();
    core.chat.wait_for(|c| c.channels[0].pins.len() == 1).await.unwrap();
    s.to_client
        .send(update(msg(1, 2, "bob", "new", 1000, json!({"edited":true}))))
        .unwrap();
    core.chat.wait_for(|c| c.channels[0].pins.is_empty()).await.unwrap();

    core.commands.send(Command::Delete { channel: ch(), id }).unwrap();
    assert_eq!(
        next_json(&mut s).await,
        json!({"t":"delete","channel":"general","id":1})
    );
    s.to_client
        .send(update(json!({"id":1,"channel":"general","deleted":true})))
        .unwrap();
    core.chat.wait_for(|c| c.channels[0].messages.is_empty()).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_poll_is_sent_with_its_text_voted_in_and_a_vote_taken_back() {
    let (mut core, mut s) = joined(None).await;
    // a bad poll says so and sends nothing
    core.commands
        .send(Command::SendPoll {
            channel: "general".into(),
            question: "Q".into(),
            options: vec!["only".into()],
            hours: None,
        })
        .unwrap();
    core.commands
        .send(Command::SendPoll {
            channel: "general".into(),
            question: "Pizza?".into(),
            options: vec!["yes".into(), "no".into()],
            hours: Some(2.0),
        })
        .unwrap();
    let sent = next_json(&mut s).await;
    assert_eq!(
        sent["poll"],
        json!({"question":"Pizza?","options":["yes","no"],"hours":2.0})
    );
    assert_eq!(sent["text"], "📊 Pizza?\n1. yes\n2. no");
    let pending = core
        .chat
        .wait_for(|c| c.channels[0].messages.len() == 2)
        .await
        .unwrap()
        .channels[0]
        .messages[1]
        .clone();
    assert_eq!(
        (pending.delivery, pending.poll.unwrap().options.len()),
        (Delivery::Pending, 2)
    );

    let stored = |votes: Value| {
        msg(
            7,
            5,
            "alice",
            "📊 Pizza?",
            2000,
            json!({"poll":{"question":"Pizza?","options":["yes","no"],"votes":votes,"ends":9000}}),
        )
    };
    s.to_client
        .send(json!({"t":"chat","msg":stored(json!({"bob":1})),"nonce":sent["nonce"]}).to_string())
        .unwrap();
    let p = core
        .chat
        .wait_for(|c| c.channels[0].messages.iter().all(|m| m.delivery == Delivery::Sent))
        .await
        .unwrap()
        .channels[0]
        .messages[1]
        .poll
        .clone()
        .unwrap();
    assert_eq!(
        (p.my_vote, p.options[1].who.clone(), p.ends.map(|e| e.0)),
        (None, vec!["bob".to_owned()], Some(9000))
    );

    core.commands
        .send(Command::Vote {
            channel: "general".into(),
            id: MsgId(7),
            option: Some(0),
        })
        .unwrap();
    assert_eq!(
        next_json(&mut s).await,
        json!({"t":"vote","channel":"general","id":7,"option":0})
    );
    s.to_client.send(update(stored(json!({"bob":1,"alice":0})))).unwrap();
    let p = core
        .chat
        .wait_for(|c| {
            c.channels[0].messages[1]
                .poll
                .as_ref()
                .is_some_and(|p| p.my_vote == Some(0))
        })
        .await
        .unwrap()
        .channels[0]
        .messages[1]
        .poll
        .clone()
        .unwrap();
    assert_eq!(p.options[0].who, ["alice"]);
    core.commands
        .send(Command::Vote {
            channel: "general".into(),
            id: MsgId(7),
            option: None,
        })
        .unwrap();
    assert_eq!(
        next_json(&mut s).await,
        json!({"t":"vote","channel":"general","id":7,"option":null})
    );
}

#[tokio::test(start_paused = true)]
async fn a_picture_goes_with_its_size_and_only_a_small_jpeg_or_gif_does() {
    let (mut core, mut s) = joined(None).await;
    for bad in [
        "https://x/a.png",
        "data:image/png;base64,AAAA",
        &format!("data:image/jpeg;base64,{}", "A".repeat(100_000)),
    ] {
        core.commands
            .send(Command::SendImage {
                channel: "general".into(),
                text: String::new(),
                image: bad.into(),
                w: None,
                h: None,
            })
            .unwrap();
    }
    core.commands
        .send(Command::SendImage {
            channel: "general".into(),
            text: String::new(),
            image: "data:image/gif;base64,R0lG".into(),
            w: Some(40),
            h: Some(30),
        })
        .unwrap();
    let sent = next_json(&mut s).await;
    assert_eq!(
        (sent["image"].clone(), sent["w"].clone(), sent["h"].clone()),
        ("data:image/gif;base64,R0lG".into(), 40.into(), 30.into())
    );
    let row = core
        .chat
        .wait_for(|c| c.channels[0].messages.len() == 2)
        .await
        .unwrap()
        .channels[0]
        .messages[1]
        .clone();
    let img = row.image.unwrap();
    assert_eq!((img.w, img.h, row.text.as_str()), (Some(40), Some(30), ""));
    // the room's copy shows the same picture
    s.to_client.send(json!({"t":"chat","msg":msg(8, 2, "bob", "", 2000, json!({"image":"data:image/jpeg;base64,/9j/","w":10,"h":20}))}).to_string()).unwrap();
    let c = core
        .chat
        .wait_for(|c| c.channels[0].messages.len() == 3)
        .await
        .unwrap()
        .channels[0]
        .clone();
    let theirs = c
        .messages
        .iter()
        .find(|m| m.id.is_some() && !m.mine && m.image.is_some())
        .unwrap();
    assert_eq!(theirs.image.as_ref().unwrap().src, "data:image/jpeg;base64,/9j/");
}

#[tokio::test(start_paused = true)]
async fn direct_messages_pend_echo_count_unread_end_when_they_leave_and_retry() {
    let (mut core, mut s) = joined(None).await;
    let bob = MemberId(2);
    core.commands
        .send(Command::SendDm {
            to: bob.clone(),
            text: "psst".into(),
            image: None,
            w: None,
            h: None,
        })
        .unwrap();
    let sent = next_json(&mut s).await;
    assert_eq!(
        (sent["t"].clone(), sent["to"].clone(), sent["text"].clone()),
        ("dm".into(), 2.into(), "psst".into())
    );
    let c = core.chat.wait_for(|c| c.dms.len() == 1).await.unwrap().clone();
    let (key, name) = (c.dms[0].messages[0].key.clone(), c.dms[0].name.clone());
    assert_eq!(
        (c.dms[0].messages[0].delivery, name.as_str()),
        (Delivery::Pending, "bob")
    );
    // the echo (nonce) replaces it, same row
    s.to_client
        .send(
            json!({"t":"dm","msg":{"from":5,"to":2,"name":"alice","text":"psst","ts":2000},"nonce":sent["nonce"]})
                .to_string(),
        )
        .unwrap();
    let c = core
        .chat
        .wait_for(|c| c.dms[0].messages[0].delivery == Delivery::Sent)
        .await
        .unwrap()
        .clone();
    assert_eq!(
        (
            c.dms[0].messages.len(),
            c.dms[0].messages[0].key.clone(),
            c.dms[0].unread
        ),
        (1, key, 0)
    );
    // theirs is unread until the conversation is read
    s.to_client
        .send(json!({"t":"dm","msg":{"from":2,"to":5,"name":"bob","text":"hi","ts":3000}}).to_string())
        .unwrap();
    let c = core
        .chat
        .wait_for(|c| c.dms[0].messages.len() == 2)
        .await
        .unwrap()
        .clone();
    assert_eq!((c.dms[0].unread, c.dms[0].messages[1].mine), (1, false));
    core.commands.send(Command::ReadDm { with: bob.clone() }).unwrap();
    core.chat.wait_for(|c| c.dms[0].unread == 0).await.unwrap();

    // a refused one is Not sent; Retry sends it again as a new one
    core.commands
        .send(Command::SendDm {
            to: bob.clone(),
            text: "again".into(),
            image: None,
            w: None,
            h: None,
        })
        .unwrap();
    let again = next_json(&mut s).await;
    s.to_client
        .send(json!({"t":"notice","text":"Slow down.","nonce":again["nonce"]}).to_string())
        .unwrap();
    let failed = core
        .chat
        .wait_for(|c| c.dms[0].messages.last().is_some_and(|m| m.delivery == Delivery::Failed))
        .await
        .unwrap()
        .dms[0]
        .messages[2]
        .clone();
    core.commands
        .send(Command::RetryDm {
            to: bob.clone(),
            key: failed.key,
        })
        .unwrap();
    let resent = next_json(&mut s).await;
    assert_eq!(resent["text"], "again");
    assert_ne!(resent["nonce"], again["nonce"]);

    // bob leaves: the conversation says so and refuses a new message
    s.to_client.send(roster(&[(5, "alice")])).unwrap();
    core.chat.wait_for(|c| c.dms[0].gone).await.unwrap();
    core.commands
        .send(Command::SendDm {
            to: bob,
            text: "x".into(),
            image: None,
            w: None,
            h: None,
        })
        .unwrap();
    core.commands
        .send(Command::Typing {
            channel: "general".into(),
        })
        .unwrap();
    assert_eq!(
        next_json(&mut s).await["t"],
        "typing",
        "the message to someone gone was not sent"
    );
}

#[tokio::test(start_paused = true)]
async fn read_state_counts_unread_moves_only_forward_and_goes_to_the_room_when_signed_in() {
    // a guest keeps it on the device: nothing is sent
    let (mut core, mut s) = joined(None).await;
    assert_eq!(core.chat.borrow().channels[0].unread, 1);
    core.commands
        .send(Command::MarkRead {
            channel: "general".into(),
        })
        .unwrap();
    let c = core
        .chat
        .wait_for(|c| c.channels[0].unread == 0)
        .await
        .unwrap()
        .channels[0]
        .clone();
    assert_eq!(c.read.0, 1000);
    core.commands
        .send(Command::Typing {
            channel: "general".into(),
        })
        .unwrap();
    assert_eq!(next_json(&mut s).await["t"], "typing");
    // a new message from a friend is unread again; our own never is
    s.to_client
        .send(json!({"t":"chat","msg":msg(2, 2, "bob", "yo", 2000, json!({}))}).to_string())
        .unwrap();
    core.chat.wait_for(|c| c.channels[0].unread == 1).await.unwrap();
    // another device read it: the room says so, and an older time changes nothing
    s.to_client
        .send(json!({"t":"read","reads":{"general":2000}}).to_string())
        .unwrap();
    core.chat.wait_for(|c| c.channels[0].unread == 0).await.unwrap();
    s.to_client
        .send(json!({"t":"read","reads":{"general":500}}).to_string())
        .unwrap();
    s.to_client
        .send(json!({"t":"chat","msg":msg(3, 2, "bob", "z", 1500, json!({}))}).to_string())
        .unwrap();
    let c = core
        .chat
        .wait_for(|c| c.channels[0].messages.len() == 3)
        .await
        .unwrap()
        .channels[0]
        .clone();
    assert_eq!((c.read.0, c.unread), (2000, 0));

    // signed in: the room gets the new time
    let (core, mut s) = joined(Some("tok")).await;
    core.commands
        .send(Command::MarkRead {
            channel: "general".into(),
        })
        .unwrap();
    assert_eq!(next_json(&mut s).await, json!({"t":"read","reads":{"general":1000}}));
    // already read: nothing more goes
    core.commands
        .send(Command::MarkRead {
            channel: "general".into(),
        })
        .unwrap();
    core.commands
        .send(Command::Typing {
            channel: "general".into(),
        })
        .unwrap();
    assert_eq!(next_json(&mut s).await["t"], "typing");
}

#[tokio::test(start_paused = true)]
async fn typing_shows_names_for_five_seconds_and_ends_with_their_message() {
    let (mut core, s) = joined(None).await;
    let typing = |core: &Core| core.chat.borrow().channels[0].typing.clone();
    s.to_client
        .send(json!({"t":"typing","id":2,"channel":"general"}).to_string())
        .unwrap();
    s.to_client
        .send(json!({"t":"typing","id":5,"channel":"general"}).to_string())
        .unwrap(); // ours: never shown
    core.chat.wait_for(|c| !c.channels[0].typing.is_empty()).await.unwrap();
    assert_eq!(typing(&core), ["bob"]);
    tokio::time::sleep(Duration::from_millis(4900)).await;
    assert_eq!(typing(&core), ["bob"]);
    tokio::time::sleep(Duration::from_millis(200)).await;
    core.chat.wait_for(|c| c.channels[0].typing.is_empty()).await.unwrap();
    // their message ends it at once
    s.to_client
        .send(json!({"t":"typing","id":2,"channel":"general"}).to_string())
        .unwrap();
    core.chat.wait_for(|c| !c.channels[0].typing.is_empty()).await.unwrap();
    s.to_client
        .send(json!({"t":"chat","msg":msg(2, 2, "bob", "yo", 2000, json!({}))}).to_string())
        .unwrap();
    core.chat
        .wait_for(|c| c.channels[0].typing.is_empty() && c.channels[0].messages.len() == 2)
        .await
        .unwrap();
}
