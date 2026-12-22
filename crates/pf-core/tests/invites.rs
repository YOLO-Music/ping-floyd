//! Invite links (#545) against a fake room: the code goes with the join until we're in and never after, a link is made
//! only where the room offers it and reaches the UI only when asked for, and a signed-in person never spends one as a guest.
#![allow(clippy::unwrap_used)]

use pf_core::testing::{FakeSocket, ServerEnd, TestClock};
use pf_core::{Command, Core, Event, Identity, JoinRequest, MaybeSend, Phase, RoomUrl, spawn, spawn_with};
use serde_json::{Value, json};

const CODE: &str = "Ab-_5678901234567890yZ";

async fn next_json(s: &mut ServerEnd) -> Value {
    loop {
        let t = s.from_client.recv().await.unwrap();
        if t != "ping" && !t.contains(r#""t":"time""#) {
            return serde_json::from_str(&t).unwrap();
        }
    }
}

fn join(retry: bool) -> Command {
    Command::Join(Box::new(JoinRequest {
        url: RoomUrl("wss://h.example/room/den".into()),
        name: "ann".into(),
        inv: Some(CODE.into()),
        retry,
        ..JoinRequest::default()
    }))
}

fn welcome(s: &ServerEnd, links: bool) {
    let mut w = json!({"t":"welcome","v":2,"id":5,"resume":"0123456789abcdef0123","channels":["general"],"topics":{},
        "voiceChannels":[],"history":{},"pics":{},"profiles":{},"board":[],"emoji":[],"jams":[]});
    if links {
        w["links"] = json!(true);
    }
    s.to_client.send(w.to_string()).unwrap();
}

async fn invite_event(core: &mut Core) -> Event {
    loop {
        let e = core.events.recv().await.unwrap();
        if matches!(e, Event::InviteLink(_) | Event::InviteRefused(_)) {
            return e;
        }
    }
}

#[tokio::test(start_paused = true)]
async fn the_code_goes_with_the_join_until_we_are_in_and_never_after() {
    let (socket, mut net) = FakeSocket::new();
    let (mut core, task) = spawn(socket, TestClock::default());
    tokio::spawn(task);
    core.commands.send(join(true)).unwrap();
    let mut s = net.accept().await.unwrap();
    assert_eq!(next_json(&mut s).await["inv"], CODE);
    drop(s); // cut off before the welcome: the room may or may not have used it, so it goes again
    let mut s = net.accept().await.unwrap();
    assert_eq!(next_json(&mut s).await["inv"], CODE);
    welcome(&s, true);
    core.room.wait_for(|r| r.phase == Phase::Joined).await.unwrap();
    drop(s);
    let mut s = net.accept().await.unwrap();
    let again = next_json(&mut s).await;
    assert_eq!((again["t"].as_str(), again.get("inv")), (Some("join"), None));
}

#[tokio::test(start_paused = true)]
async fn a_link_is_the_rooms_code_or_its_reason_and_only_when_asked() {
    let (socket, mut net) = FakeSocket::new();
    let (mut core, task) = spawn(socket, TestClock::default());
    tokio::spawn(task);
    core.commands.send(Command::InviteLink).unwrap();
    assert_eq!(
        invite_event(&mut core).await,
        Event::InviteRefused("Not connected to the room.".into())
    );
    core.commands.send(join(true)).unwrap();
    let mut s = net.accept().await.unwrap();
    welcome(&s, true);
    assert!(core.room.wait_for(|r| r.phase == Phase::Joined).await.unwrap().links);
    let say = |s: &ServerEnd, v: Value| s.to_client.send(v.to_string()).unwrap();
    say(&s, json!({"t":"link","code":"unasked-unasked-unaske"}));
    say(&s, json!({"t":"notice","text":"after it"}));
    while core.events.recv().await.unwrap() != Event::Notice("after it".into()) {}
    core.commands.send(Command::InviteLink).unwrap();
    while next_json(&mut s).await != json!({"t":"link"}) {}
    say(&s, json!({"t":"link","code":CODE}));
    assert_eq!(
        invite_event(&mut core).await,
        Event::InviteLink(format!("https://h.example/#join=den&inv={CODE}"))
    );
    core.commands.send(Command::InviteLink).unwrap();
    while next_json(&mut s).await != json!({"t":"link"}) {}
    say(&s, json!({"t":"link","error":"Only room admins can invite here."}));
    assert_eq!(
        invite_event(&mut core).await,
        Event::InviteRefused("Only room admins can invite here.".into())
    );
    // the connection goes before the answer
    core.commands.send(Command::InviteLink).unwrap();
    while next_json(&mut s).await != json!({"t":"link"}) {}
    drop(s);
    assert!(matches!(invite_event(&mut core).await, Event::InviteRefused(_)));
    // a room that makes none
    let s = net.accept().await.unwrap();
    welcome(&s, false);
    core.room
        .wait_for(|r| r.phase == Phase::Joined && !r.links)
        .await
        .unwrap();
}

/// Signed in, but the account server doesn't answer.
#[derive(Clone)]
struct Silent;
impl Identity for Silent {
    fn fresh(&self, _: RoomUrl) -> impl Future<Output = Option<String>> + MaybeSend + use<> {
        std::future::ready(None)
    }
    fn signed_in(&self) -> bool {
        true
    }
}

#[tokio::test(start_paused = true)]
async fn an_account_that_cannot_be_confirmed_does_not_spend_the_link_as_a_guest() {
    let (socket, mut net) = FakeSocket::new();
    let (mut core, task) = spawn_with(socket, TestClock::default(), Silent);
    tokio::spawn(task);
    core.commands.send(join(false)).unwrap();
    core.room
        .wait_for(|r| matches!(r.phase, Phase::Failed(_)))
        .await
        .unwrap();
    assert!(net.accept_now().is_none(), "no socket was opened");
}

#[tokio::test(start_paused = true)]
async fn an_invite_names_a_room_never_an_address_and_answers_come_back_by_who() {
    let (socket, mut net) = FakeSocket::new();
    let (mut core, task) = spawn(socket, TestClock::default());
    tokio::spawn(task);
    let give = || Command::GiveAccess {
        who: "a:bob".into(),
        later: false,
    };
    let answer = |error: Option<&str>| Event::InviteAnswer {
        who: "a:bob".into(),
        error: error.map(str::to_owned),
    };
    core.commands.send(give()).unwrap();
    assert_eq!(
        core.events.recv().await.unwrap(),
        answer(Some("Not connected to the room."))
    );
    core.commands.send(join(true)).unwrap();
    let mut s = net.accept().await.unwrap();
    next_json(&mut s).await;
    welcome(&s, true);
    assert!(
        !core
            .room
            .wait_for(|r| r.phase == Phase::Joined)
            .await
            .unwrap()
            .may_invite
    );
    core.commands.send(give()).unwrap();
    assert_eq!(next_json(&mut s).await, json!({"t":"grant","who":"a:bob"}));
    s.to_client
        .send(json!({"t":"grant","who":"a:bob"}).to_string())
        .unwrap();
    let invite = Command::Invite {
        who: "a:bob".into(),
        room: "band".into(),
    };
    core.commands.send(invite).unwrap();
    assert_eq!(
        next_json(&mut s).await,
        json!({"t":"invite","who":"a:bob","room":"band"})
    );
    for bad in ["10.0.0.9:7777", "wss://evil.example/room/x", "evil.example", ""] {
        s.to_client
            .send(json!({"t":"invite","from":7,"room":bad}).to_string())
            .unwrap();
    }
    s.to_client
        .send(json!({"t":"invite","from":7,"room":"Band"}).to_string())
        .unwrap();
    let mut heard = Vec::new();
    while !heard.iter().any(|e| matches!(e, Event::Invited { .. })) {
        heard.push(core.events.recv().await.unwrap());
    }
    heard.retain(|e| matches!(e, Event::Invited { .. } | Event::InviteAnswer { .. }));
    let invited = Event::Invited {
        from: pf_proto::MemberId(7),
        room: "band".into(),
    };
    assert_eq!(heard, [answer(None), invited]);
}
