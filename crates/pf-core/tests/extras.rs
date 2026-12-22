//! Chat extras against fakes: edits, deletes, reactions, pins, polls, pictures, direct messages, read state, typing.
#![allow(
    clippy::unwrap_used,
    clippy::too_many_lines,
    clippy::needless_pass_by_value,
    clippy::many_single_char_names
)] // test helpers; each test is one story

use std::time::Duration;

use pf_core::testing::{FakeNet, FakeSocket, MemReads, ServerEnd, TestClock};
use pf_core::{Command, Core, Delivery, JoinRequest, NoIdentity, RoomUrl, spawn, spawn_with_reads};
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
        // the room clock's round trips (`{"t":"time"}`) go out after each welcome: not what these look for
        if t != "ping" && !t.contains(r#""t":"time""#) {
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
    assert_eq!(
        theirs.image.as_ref().unwrap().src.as_ref(),
        "data:image/jpeg;base64,/9j/"
    );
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
    // a device with no read times takes the history as read, not as unread
    assert_eq!(core.chat.borrow().channels[0].unread, 0);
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
    // no time passes here (the 5 s timer is still pending): only their message can have ended it
    core.chat.wait_for(|c| c.channels[0].messages.len() == 2).await.unwrap();
    assert!(typing(&core).is_empty(), "their message ended it, not the clock");
    // an update to it (an edit, a reaction) says nothing of typing
    s.to_client
        .send(json!({"t":"typing","id":2,"channel":"general"}).to_string())
        .unwrap();
    core.chat.wait_for(|c| !c.channels[0].typing.is_empty()).await.unwrap();
    s.to_client
        .send(update(msg(2, 2, "bob", "yo!", 2000, json!({"edited":true}))))
        .unwrap();
    core.chat.wait_for(|c| c.channels[0].messages[1].edited).await.unwrap();
    assert_eq!(typing(&core), ["bob"], "an update does not end typing");
}

#[tokio::test(start_paused = true)]
async fn forward_search_gifs_and_previews_go_out_and_their_answers_show() {
    let (mut core, mut s) = joined(None).await;
    let src = pf_proto::Src {
        channel: "general".into(),
        id: MsgId(1),
    };
    core.commands
        .send(Command::Forward {
            channel: "general".into(),
            src: src.clone(),
        })
        .unwrap();
    assert_eq!(
        next_json(&mut s).await,
        json!({"t":"forward","channel":"general","src":{"channel":"general","id":1}})
    );
    core.commands.send(Command::ForwardDm { to: MemberId(2), src }).unwrap();
    assert_eq!(
        next_json(&mut s).await,
        json!({"t":"dm","to":2,"src":{"channel":"general","id":1}})
    );

    let q = pf_proto::Search {
        q: "old".into(),
        from: Some("bob".into()),
        in_: None,
        has: None,
        before: None,
        after: None,
    };
    core.commands.send(Command::Search(q)).unwrap();
    assert_eq!(next_json(&mut s).await, json!({"t":"search","q":"old","from":"bob"}));
    assert!(
        core.chat
            .wait_for(|c| c.search.is_some())
            .await
            .unwrap()
            .search
            .as_ref()
            .unwrap()
            .loading
    );
    // a stale answer (another q) is ignored; ours shows
    s.to_client
        .send(json!({"t":"search","q":"zzz","results":[]}).to_string())
        .unwrap();
    s.to_client
        .send(
            json!({"t":"search","q":"old","results":[{"channel":"general","name":"bob","text":"old","ts":1000}]})
                .to_string(),
        )
        .unwrap();
    let r = core
        .chat
        .wait_for(|c| c.search.as_ref().is_some_and(|s| !s.loading))
        .await
        .unwrap()
        .search
        .clone()
        .unwrap();
    assert_eq!((r.hits.len(), r.hits[0].name.as_str()), (1, "bob"));

    core.commands
        .send(Command::Gifs {
            q: "cat".into(),
            pos: None,
            stickers: false,
        })
        .unwrap();
    assert_eq!(next_json(&mut s).await, json!({"t":"gifs","q":"cat"}));
    let gif = |n: &str| json!({"title":n,"preview":"https://p/1","url":"https://u/1","w":10,"h":20});
    s.to_client
        .send(json!({"t":"gifs","q":"cat","results":[gif("a")],"next":"p2"}).to_string())
        .unwrap();
    let g = core
        .chat
        .wait_for(|c| c.gifs.as_ref().is_some_and(|g| !g.loading))
        .await
        .unwrap()
        .gifs
        .clone()
        .unwrap();
    assert_eq!((g.results.len(), g.next.as_deref()), (1, Some("p2")));
    // More GIFs keeps what is shown and adds the next page
    core.commands
        .send(Command::Gifs {
            q: "cat".into(),
            pos: g.next,
            stickers: false,
        })
        .unwrap();
    assert_eq!(next_json(&mut s).await, json!({"t":"gifs","q":"cat","pos":"p2"}));
    s.to_client
        .send(json!({"t":"gifs","q":"cat","pos":"p2","results":[gif("b")]}).to_string())
        .unwrap();
    let g = core
        .chat
        .wait_for(|c| c.gifs.as_ref().is_some_and(|g| g.results.len() == 2 && !g.loading))
        .await
        .unwrap()
        .gifs
        .clone()
        .unwrap();
    assert_eq!(g.next, None);
    // the room reads a search lowercased: a server without a key answers that one, and the picker stops searching
    core.commands
        .send(Command::Gifs {
            q: " Test ".into(),
            pos: None,
            stickers: false,
        })
        .unwrap();
    assert_eq!(next_json(&mut s).await, json!({"t":"gifs","q":"test"}));
    s.to_client
        .send(json!({"t":"gifs","q":"test","pos":"","error":"GIF search isn't set up on this server yet."}).to_string())
        .unwrap();
    let g = core
        .chat
        .wait_for(|c| c.gifs.as_ref().is_some_and(|g| g.q == "test" && !g.loading))
        .await
        .unwrap()
        .gifs
        .clone()
        .unwrap();
    assert_eq!(g.error.as_deref(), Some("GIF search isn't set up on this server yet."));

    // a link is asked once per session; a page with no card stays a link
    for _ in 0..2 {
        core.commands
            .send(Command::Preview {
                url: "https://youtu.be/x".into(),
            })
            .unwrap();
    }
    core.commands
        .send(Command::Preview {
            url: "https://example.com/".into(),
        })
        .unwrap();
    assert_eq!(
        next_json(&mut s).await,
        json!({"t":"preview","url":"https://youtu.be/x"})
    );
    assert_eq!(
        next_json(&mut s).await,
        json!({"t":"preview","url":"https://example.com/"})
    );
    s.to_client
        .send(
            json!({"t":"preview","url":"https://youtu.be/x","preview":{"provider":"youtube","title":"T"}}).to_string(),
        )
        .unwrap();
    s.to_client
        .send(json!({"t":"preview","url":"https://example.com/","error":"no"}).to_string())
        .unwrap();
    let c = core
        .chat
        .wait_for(|c| c.previews.values().all(|p| !matches!(p, pf_core::PreviewVm::Loading)) && c.previews.len() == 2)
        .await
        .unwrap()
        .clone();
    assert!(
        matches!(&c.previews["https://youtu.be/x"], pf_core::PreviewVm::Card(p) if p.title.as_deref() == Some("T"))
    );
    assert_eq!(c.previews["https://example.com/"], pf_core::PreviewVm::Unavailable);
}

#[tokio::test(start_paused = true)]
async fn mentions_count_forwards_never_do_and_a_file_message_has_its_card() {
    let (mut core, s) = joined(None).await;
    let send = |s: &ServerEnd, m: Value| s.to_client.send(json!({"t":"chat","msg":m}).to_string()).unwrap();
    send(&s, msg(2, 2, "bob", "hey @Alice, look", 2000, json!({})));
    send(&s, msg(3, 2, "bob", "@everyone hi", 2100, json!({})));
    send(&s, msg(4, 2, "bob", "mail@alice.com", 2200, json!({})));
    send(
        &s,
        msg(
            5,
            2,
            "bob",
            "@alice again",
            2300,
            json!({"fwd":{"name":"carol","channel":"general","ts":5}}),
        ),
    );
    let file = "📎 song.wav (3.2 MB)\n[file:abcdef12-3456]";
    send(
        &s,
        msg(6, 2, "bob", file, 2400, json!({"file":{"blob":"b1","size":3_200_000}})),
    );
    let c = core
        .chat
        .wait_for(|c| c.channels[0].messages.len() == 6)
        .await
        .unwrap()
        .channels[0]
        .clone();
    let flags: Vec<bool> = c.messages.iter().map(|m| m.mentions_me).collect();
    assert_eq!(flags, [false, true, true, false, false, false]);
    assert_eq!((c.unread, c.mentions), (5, 2));
    assert_eq!(c.messages[4].fwd.as_ref().unwrap().name, "carol");
    let f = c.messages[5].file.clone().unwrap();
    assert_eq!(
        (
            f.name.as_str(),
            f.size.as_str(),
            f.id.as_str(),
            f.stored.unwrap().blob.as_str()
        ),
        ("song.wav", "3.2 MB", "abcdef12-3456", "b1")
    );
    assert!(c.messages[0].file.is_none(), "plain text has no card");
}

#[tokio::test(start_paused = true)]
async fn read_times_are_throttled_a_guess_gives_way_to_the_rooms_and_mark_unread_stays_local() {
    let (mut core, mut s) = joined(Some("tok")).await;
    let chat = |s: &ServerEnd, id, ts| {
        s.to_client
            .send(json!({"t":"chat","msg":msg(id, 2, "bob", "x", ts, json!({}))}).to_string())
            .unwrap();
    };
    chat(&s, 2, 2000);
    core.chat.wait_for(|c| c.channels[0].unread == 1).await.unwrap();
    core.commands
        .send(Command::MarkRead {
            channel: "general".into(),
        })
        .unwrap();
    assert_eq!(next_json(&mut s).await, json!({"t":"read","reads":{"general":2000}}));
    // within 30 s the next waits; the local count is right at once
    chat(&s, 3, 3000);
    core.chat.wait_for(|c| c.channels[0].unread == 1).await.unwrap();
    core.commands
        .send(Command::MarkRead {
            channel: "general".into(),
        })
        .unwrap();
    core.chat.wait_for(|c| c.channels[0].unread == 0).await.unwrap();
    core.commands
        .send(Command::Typing {
            channel: "general".into(),
        })
        .unwrap();
    assert_eq!(next_json(&mut s).await["t"], "typing");
    // the timer sends it (the probe after it shows nothing came before)
    assert_eq!(next_json(&mut s).await, json!({"t":"read","reads":{"general":3000}}));
    // a hiding page flushes at once
    chat(&s, 4, 4000);
    core.chat.wait_for(|c| c.channels[0].unread == 1).await.unwrap();
    core.commands
        .send(Command::MarkRead {
            channel: "general".into(),
        })
        .unwrap();
    core.commands.send(Command::FlushReads).unwrap();
    assert_eq!(next_json(&mut s).await, json!({"t":"read","reads":{"general":4000}}));

    // mark unread from a message: this device only, nothing sent
    core.commands
        .send(Command::MarkUnread {
            channel: "general".into(),
            id: MsgId(3),
        })
        .unwrap();
    let c = core
        .chat
        .wait_for(|c| c.channels[0].unread == 2)
        .await
        .unwrap()
        .channels[0]
        .clone();
    assert_eq!(c.read.0, 2999);
    core.commands
        .send(Command::Typing {
            channel: "general".into(),
        })
        .unwrap();
    assert_eq!(next_json(&mut s).await["t"], "typing");
}

#[tokio::test(start_paused = true)]
async fn a_new_device_starts_read_and_the_rooms_read_time_replaces_the_guess() {
    let (mut core, s) = joined(Some("tok")).await;
    assert_eq!(
        core.chat.borrow().channels[0].unread,
        0,
        "history is not unread on a new device"
    );
    // the room's own time (older than the newest message) is the truth: one message is unread again
    s.to_client
        .send(json!({"t":"read","reads":{"general":500}}).to_string())
        .unwrap();
    core.chat.wait_for(|c| c.channels[0].unread == 1).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_poll_closes_when_its_time_comes() {
    let (mut core, s) = joined(None).await;
    // the fake clock's "now" is 1_700_000_000_000: this one ends 3 s from it
    let poll = json!({"poll":{"question":"Q","options":["a","b"],"votes":{},"ends":1_700_000_003_000_u64}});
    s.to_client
        .send(json!({"t":"chat","msg":msg(2, 2, "bob", "Q", 2000, poll)}).to_string())
        .unwrap();
    let open = core
        .chat
        .wait_for(|c| c.channels[0].messages.len() == 2)
        .await
        .unwrap()
        .channels[0]
        .messages[1]
        .poll
        .clone()
        .unwrap();
    assert!(!open.closed);
    tokio::time::sleep(Duration::from_millis(3100)).await;
    core.chat
        .wait_for(|c| c.channels[0].messages[1].poll.as_ref().is_some_and(|p| p.closed))
        .await
        .unwrap();
}

fn dm_to_bob(core: &Core, text: &str) {
    core.commands
        .send(Command::SendDm {
            to: MemberId(2),
            text: text.into(),
            image: None,
            w: None,
            h: None,
        })
        .unwrap();
}

async fn probe(core: &Core, s: &mut ServerEnd, why: &str) {
    core.commands
        .send(Command::Typing {
            channel: "general".into(),
        })
        .unwrap();
    assert_eq!(next_json(s).await["t"], "typing", "{why}");
}

#[tokio::test(start_paused = true)]
async fn an_update_for_a_message_we_do_not_hold_is_ignored() {
    let (mut core, s) = joined(None).await;
    s.to_client
        .send(update(msg(99, 2, "bob", "old news", 500, json!({"edited":true}))))
        .unwrap();
    s.to_client
        .send(json!({"t":"chat","msg":msg(2, 2, "bob", "yo", 2000, json!({}))}).to_string())
        .unwrap();
    let c = core
        .chat
        .wait_for(|c| c.channels[0].messages.len() == 2)
        .await
        .unwrap()
        .clone();
    assert!(c.channels[0].messages.iter().all(|m| m.id != Some(MsgId(99))));
}

#[tokio::test(start_paused = true)]
async fn retrying_a_message_to_someone_who_left_keeps_the_row_and_its_text() {
    let (mut core, mut s) = joined(None).await;
    dm_to_bob(&core, "again");
    let sent = next_json(&mut s).await;
    s.to_client
        .send(json!({"t":"notice","text":"Slow down.","nonce":sent["nonce"]}).to_string())
        .unwrap();
    let failed = core
        .chat
        .wait_for(|c| {
            c.dms
                .first()
                .is_some_and(|d| d.messages[0].delivery == Delivery::Failed)
        })
        .await
        .unwrap()
        .dms[0]
        .messages[0]
        .clone();
    s.to_client.send(roster(&[(5, "alice")])).unwrap();
    core.chat.wait_for(|c| c.dms[0].gone).await.unwrap();
    core.commands
        .send(Command::RetryDm {
            to: MemberId(2),
            key: failed.key.clone(),
        })
        .unwrap();
    probe(&core, &mut s, "nothing was sent to someone gone").await;
    let m = core.chat.borrow().dms[0].messages[0].clone();
    assert_eq!(
        (m.text, m.delivery, m.key),
        ("again".into(), Delivery::Failed, failed.key)
    );
}

#[tokio::test(start_paused = true)]
async fn closing_a_conversation_drops_it_and_what_it_still_held() {
    let (mut core, mut s) = joined(None).await;
    dm_to_bob(&core, "psst");
    let sent = next_json(&mut s).await;
    core.chat.wait_for(|c| c.dms.len() == 1).await.unwrap();
    core.commands.send(Command::CloseDm { with: MemberId(2) }).unwrap();
    core.chat.wait_for(|c| c.dms.is_empty()).await.unwrap();
    // its echo (or a refusal) arriving late finds nothing to change and makes no ghost row
    s.to_client
        .send(json!({"t":"notice","text":"Slow down.","nonce":sent["nonce"]}).to_string())
        .unwrap();
    probe(&core, &mut s, "still alive").await;
    assert_eq!(core.chat.borrow().dms.len(), 0);
}

#[tokio::test(start_paused = true)]
async fn another_device_of_our_account_is_us_for_unread() {
    let (mut core, s) = joined(Some("tok")).await;
    let m: Vec<Value> = vec![
        json!({"id":2,"name":"bob","voice":false,"admin":false}),
        json!({"id":5,"name":"alice","who":"a:7","voice":false,"admin":false}),
        json!({"id":7,"name":"alice","who":"a:7","voice":false,"admin":false}),
    ];
    s.to_client
        .send(json!({"t":"members","members":m}).to_string())
        .unwrap();
    // one account is one person (#950): alice's two devices are one row
    core.people.wait_for(|p| p.members.len() == 2).await.unwrap();
    s.to_client
        .send(json!({"t":"chat","msg":msg(2, 7, "alice", "from my phone", 2000, json!({}))}).to_string())
        .unwrap();
    core.chat.wait_for(|c| c.channels[0].messages.len() == 2).await.unwrap();
    assert_eq!(core.chat.borrow().channels[0].unread, 0);
    assert!(core.chat.borrow().channels[0].messages[1].mine);
    s.to_client
        .send(json!({"t":"chat","msg":msg(3, 2, "bob", "hi", 3000, json!({}))}).to_string())
        .unwrap();
    core.chat.wait_for(|c| c.channels[0].unread == 1).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn pins_come_in_send_order_and_are_asked_for_again_after_a_resume() {
    let (mut core, mut s) = joined(None).await;
    for (id, ts) in [(2, 2000), (3, 3000)] {
        s.to_client
            .send(json!({"t":"chat","msg":msg(id, 2, "bob", "x", ts, json!({}))}).to_string())
            .unwrap();
    }
    core.chat.wait_for(|c| c.channels[0].messages.len() == 3).await.unwrap();
    core.commands
        .send(Command::Pins {
            channel: "general".into(),
        })
        .unwrap();
    assert_eq!(next_json(&mut s).await["t"], "pins");
    s.to_client
        .send(json!({"t":"pins","channel":"general","msgs":[]}).to_string())
        .unwrap();
    // pinned newest first: still listed oldest first
    for (id, ts) in [(3, 3000), (2, 2000)] {
        s.to_client
            .send(update(msg(id, 2, "bob", "x", ts, json!({"pinned":true}))))
            .unwrap();
    }
    let c = core
        .chat
        .wait_for(|c| c.channels[0].pins.len() == 2)
        .await
        .unwrap()
        .clone();
    let ids: Vec<_> = c.channels[0].pins.iter().map(|p| p.id.clone()).collect();
    assert_eq!(ids, [Some(MsgId(2)), Some(MsgId(3))]);
}

#[tokio::test(start_paused = true)]
async fn a_read_waiting_for_the_timer_is_sent_after_a_reconnect_and_pins_are_asked_again() {
    let (socket, mut net) = FakeSocket::new();
    let (mut core, task) = spawn(socket, TestClock::default());
    tokio::spawn(task);
    let req = JoinRequest {
        url: RoomUrl("ws://x/room/jam".into()),
        name: "alice".into(),
        password: "pw".into(),
        identity: Some("tok".into()),
        ..JoinRequest::default()
    };
    core.commands.send(Command::Join(Box::new(req))).unwrap();
    let mut s = net.accept().await.unwrap();
    next_json(&mut s).await;
    s.to_client.send(welcome()).unwrap();
    s.to_client.send(roster(&[(2, "bob"), (5, "alice")])).unwrap();
    core.chat
        .wait_for(|c| !c.channels.is_empty() && !c.channels[0].messages.is_empty())
        .await
        .unwrap();
    let say = |s: &ServerEnd, id, ts| {
        s.to_client
            .send(json!({"t":"chat","msg":msg(id, 2, "bob", "x", ts, json!({}))}).to_string())
            .unwrap();
    };
    let read = |core: &Core| {
        core.commands
            .send(Command::MarkRead {
                channel: "general".into(),
            })
            .unwrap();
    };
    say(&s, 2, 2000);
    core.chat.wait_for(|c| c.channels[0].unread == 1).await.unwrap();
    read(&core);
    assert_eq!(next_json(&mut s).await, json!({"t":"read","reads":{"general":2000}}));
    say(&s, 3, 3000);
    core.chat.wait_for(|c| c.channels[0].unread == 1).await.unwrap();
    read(&core); // waits for its timer
    core.chat.wait_for(|c| c.channels[0].unread == 0).await.unwrap();
    core.commands
        .send(Command::Pins {
            channel: "general".into(),
        })
        .unwrap();
    assert_eq!(next_json(&mut s).await["t"], "pins");
    s.to_client
        .send(json!({"t":"pins","channel":"general","msgs":[]}).to_string())
        .unwrap();
    core.chat.wait_for(|c| c.channels[0].messages.len() == 3).await.unwrap();

    drop(s);
    let mut s = net.accept().await.unwrap();
    assert_eq!(next_json(&mut s).await["t"], "join");
    let resumed = welcome().replace("\"resumed\":false", "\"resumed\":true");
    s.to_client.send(resumed).unwrap();
    let mut seen = Vec::new();
    for _ in 0..2 {
        seen.push(next_json(&mut s).await);
    }
    assert!(seen.contains(&json!({"t":"read","reads":{"general":3000}})), "{seen:?}");
    assert!(seen.contains(&json!({"t":"pins","channel":"general"})), "{seen:?}");
}

#[tokio::test(start_paused = true)]
async fn read_times_are_kept_by_the_platform_and_a_new_launch_starts_from_them() {
    let mem = MemReads::default();
    let launch = |mem: MemReads| {
        let (socket, net) = FakeSocket::new();
        let (core, task) = spawn_with_reads(socket, TestClock::default(), NoIdentity, mem);
        tokio::spawn(task);
        (core, net)
    };
    let join = |core: &Core| {
        let req = JoinRequest {
            url: RoomUrl("ws://x/room/jam".into()),
            name: "alice".into(),
            password: "pw".into(),
            ..JoinRequest::default()
        };
        core.commands.send(Command::Join(Box::new(req))).unwrap();
    };
    let (mut core, mut net) = launch(mem.clone());
    join(&core);
    let mut s = net.accept().await.unwrap();
    next_json(&mut s).await;
    s.to_client.send(welcome()).unwrap();
    core.chat
        .wait_for(|c| !c.channels.is_empty() && !c.channels[0].messages.is_empty())
        .await
        .unwrap();
    s.to_client
        .send(json!({"t":"chat","msg":msg(2, 2, "bob", "x", 2000, json!({}))}).to_string())
        .unwrap();
    core.chat.wait_for(|c| c.channels[0].unread == 1).await.unwrap();
    core.commands
        .send(Command::MarkRead {
            channel: "general".into(),
        })
        .unwrap();
    core.chat.wait_for(|c| c.channels[0].unread == 0).await.unwrap();

    // a second launch: the history has a newer message than the saved read time, so it is unread
    let (mut core2, mut net2) = launch(mem);
    join(&core2);
    let mut s2 = net2.accept().await.unwrap();
    next_json(&mut s2).await;
    let w = json!({"t":"welcome","v":2,"id":5,"resume":"s1","resumed":false,"channels":["general"],"topics":{},
        "voiceChannels":[],"history":{"general":[
            {"id":1,"channel":"general","from":2,"name":"bob","text":"old","ts":1000},
            {"id":2,"channel":"general","from":2,"name":"bob","text":"x","ts":2000},
            {"id":3,"channel":"general","from":2,"name":"bob","text":"new","ts":3000}]},
        "mine":[],"pics":{},"profiles":{},"board":[],"emoji":[],"jams":[]});
    s2.to_client.send(w.to_string()).unwrap();
    core2
        .chat
        .wait_for(|c| c.channels.first().is_some_and(|c| c.messages.len() == 3))
        .await
        .unwrap();
    assert_eq!(
        core2.chat.borrow().channels[0].unread,
        1,
        "only what came after the saved read time"
    );
}

#[tokio::test(start_paused = true)]
async fn room_emoji_come_with_the_welcome_and_each_change() {
    let (core, s) = joined(None).await;
    assert_eq!(core.chat.borrow().emoji, Vec::new());
    s.to_client
        .send(json!({"t":"emoji","emoji":[{"name":"red_blob","pic":"data:image/png;base64,AA"}]}).to_string())
        .unwrap();
    let mut chat = core.chat.clone();
    let c = chat.wait_for(|c| !c.emoji.is_empty()).await.unwrap();
    assert_eq!(
        (c.emoji[0].name.as_str(), c.emoji[0].pic.as_str()),
        ("red_blob", "data:image/png;base64,AA")
    );
}

#[tokio::test(start_paused = true)]
async fn a_chat_file_asks_the_room_for_a_ticket_and_the_answer_comes_back_by_its_id() {
    let (mut core, mut s) = joined(None).await;
    core.commands
        .send(Command::StoreFile {
            id: "f1".into(),
            channel: "general".into(),
            size: 5_000,
            text: "📎 a.txt (4.9 KB)\n[file:abcdefgh]".into(),
            image: None,
            w: None,
            h: None,
        })
        .unwrap();
    let ask = next_json(&mut s).await;
    assert_eq!((ask["t"].as_str(), ask["do"].as_str()), (Some("jam"), Some("file")));
    assert_eq!(ask["size"], 5_000);
    // the room's refusal and then its ticket: each tells the app which file
    s.to_client
        .send(json!({"t":"jamTicket","req":ask["req"],"error":"Files up to 25 MB are kept in the room."}).to_string())
        .unwrap();
    let e = core.events.recv().await.unwrap();
    assert_eq!(
        e,
        pf_core::Event::FileRefused {
            id: "f1".into(),
            text: "Files up to 25 MB are kept in the room.".into()
        }
    );
    core.commands
        .send(Command::StoreFile {
            id: "f2".into(),
            channel: "general".into(),
            size: 5,
            text: "📎 b.txt (5 B)\n[file:bcdefghi]".into(),
            image: None,
            w: None,
            h: None,
        })
        .unwrap();
    let ask = next_json(&mut s).await;
    s.to_client
        .send(json!({"t":"jamTicket","req":ask["req"],"ticket":"tk 1"}).to_string())
        .unwrap();
    let e = core.events.recv().await.unwrap();
    assert_eq!(
        e,
        pf_core::Event::FileTicket {
            id: "f2".into(),
            url: "http://x/room/jam/jam/tk%201".into()
        }
    );
}

#[tokio::test(start_paused = true)]
async fn a_riff_asks_the_room_as_today_and_gets_its_ticket() {
    let (mut core, mut s) = joined(None).await;
    core.commands
        .send(Command::StoreRiff {
            id: "r1".into(),
            channel: "general".into(),
            size: 48_000,
            length: 2.0,
            peaks: vec![0.5, 1.0],
        })
        .unwrap();
    let ask = next_json(&mut s).await;
    assert_eq!((ask["t"].as_str(), ask["do"].as_str()), (Some("jam"), Some("riff")));
    assert_eq!(
        (&ask["channel"], &ask["size"], &ask["length"], &ask["peaks"]),
        (&json!("general"), &json!(48_000), &json!(2.0), &json!([0.5, 1.0]))
    );
    s.to_client
        .send(json!({"t":"jamTicket","req":ask["req"],"ticket":"tk"}).to_string())
        .unwrap();
    let e = core.events.recv().await.unwrap();
    assert!(matches!(e, pf_core::Event::FileTicket { id, .. } if id == "r1"));
}

#[tokio::test(start_paused = true)]
async fn a_connection_lost_before_the_ticket_refuses_the_ask_so_the_app_can_retry() {
    let (mut core, mut s) = joined(None).await;
    core.commands
        .send(Command::StoreRiff {
            id: "r1".into(),
            channel: "general".into(),
            size: 5,
            length: 1.0,
            peaks: vec![0.5],
        })
        .unwrap();
    assert_eq!(next_json(&mut s).await["do"], "riff");
    drop(s); // the socket closes with no answer
    let e = core.events.recv().await.unwrap();
    assert!(
        matches!(&e, pf_core::Event::FileRefused { id, .. } if id == "r1"),
        "{e:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn what_our_other_device_sent_is_ours_and_never_unread() {
    let (mut core, s) = joined(None).await;
    let who = |id: u32, n: &str, w: &str| json!({"id":id,"name":n,"who":w,"voice":false,"admin":false});
    let members = [
        who(5, "alice", "a:alice"),
        who(8, "alice phone", "a:alice"),
        who(2, "bob", "a:bob"),
    ];
    s.to_client
        .send(json!({"t":"members","members":members}).to_string())
        .unwrap();
    core.people.wait_for(|p| !p.members.is_empty()).await.unwrap();
    for (id, from, name) in [(2, 8, "alice phone"), (3, 2, "bob")] {
        s.to_client
            .send(json!({"t":"chat","msg":msg(id, from, name, "yo", 2000, json!({}))}).to_string())
            .unwrap();
    }
    let c = core
        .chat
        .wait_for(|c| c.channels[0].messages.len() == 3)
        .await
        .unwrap()
        .channels[0]
        .clone();
    assert!(c.messages[1].mine && !c.messages[2].mine);
    assert_eq!(c.unread, 1, "only bob's");
}

#[tokio::test(start_paused = true)]
async fn a_stickers_picture_is_asked_for_once_and_gifs_are_never_shown_as_stickers() {
    let (mut core, mut s) = joined(None).await;
    let say = |s: &ServerEnd, v: Value| s.to_client.send(v.to_string()).unwrap();
    say(&s, json!({"t":"stickers","stickers":["cat","dog"]}));
    core.chat
        .wait_for(|c| c.stickers.as_ref().is_some_and(|v| v.len() == 2))
        .await
        .unwrap();
    let get = |name: &str| Command::Sticker(pf_proto::StickerReq::Get { name: name.into() });
    for name in ["cat", "cat", "gone", "dog"] {
        core.commands.send(get(name)).unwrap();
    }
    assert_eq!(next_json(&mut s).await, json!({"t":"sticker","do":"get","name":"cat"}));
    assert_eq!(next_json(&mut s).await, json!({"t":"sticker","do":"get","name":"dog"}));
    say(
        &s,
        json!({"t":"sticker","name":"cat","pic":"data:image/png;base64,AAAA"}),
    );
    say(
        &s,
        json!({"t":"sticker","name":"dog","pic":"https://example.com/track.png"}),
    );
    say(&s, json!({"t":"stickers","stickers":["cat"]}));
    let c = core
        .chat
        .wait_for(|c| c.stickers.as_ref().is_some_and(|v| v.len() == 1))
        .await
        .unwrap()
        .clone();
    assert_eq!(
        c.stickers.unwrap()[0].pic.as_deref(),
        Some("data:image/png;base64,AAAA")
    );

    core.commands
        .send(Command::Gifs {
            q: "cat".into(),
            pos: None,
            stickers: true,
        })
        .unwrap();
    assert_eq!(next_json(&mut s).await, json!({"t":"gifs","q":"cat","stickers":true}));
    let gif = json!({"title":"a","preview":"https://p/1","url":"https://u/1"});
    say(&s, json!({"t":"gifs","q":"cat","results":[gif]})); // an older server: GIFs
    let g = core
        .chat
        .wait_for(|c| c.gifs.as_ref().is_some_and(|g| !g.loading))
        .await
        .unwrap()
        .gifs
        .clone()
        .unwrap();
    assert!(g.results.is_empty() && g.error.is_some());
}
