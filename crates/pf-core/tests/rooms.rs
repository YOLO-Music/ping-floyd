//! Voice in one room while another is on screen (#484): two connections that never meet.
#![allow(clippy::unwrap_used)] // test helpers

use std::sync::{Arc, Mutex};
use std::time::Duration;

use pf_core::jam::state::{JamCmd, JamEvent};
use pf_core::testing::{FakeNet, FakeSocket, ServerEnd, TestClock};
use pf_core::{CallEvent, Command, Ears, Event, FileEvent, JoinRequest, Phase, RoomUrl, Rooms, spawn, spawn_rooms};
use pf_proto::{MemberId, Signal};
use serde_json::{Value, json};

const A: &str = "ws://x/room/a";
const B: &str = "ws://x/room/b";
const C: &str = "ws://x/room/c";

fn start() -> (Rooms, FakeNet) {
    let (socket, net) = FakeSocket::new();
    let (rooms, task) = spawn_rooms(move || {
        let (core, store) = spawn(socket.clone(), TestClock::default());
        tokio::spawn(store);
        core
    });
    tokio::spawn(task);
    (rooms, net)
}

/// Lets every task run until all of them wait (time is paused).
async fn settle() {
    tokio::time::sleep(Duration::from_millis(1)).await;
}

#[allow(clippy::unnecessary_wraps)] // as the events name it
fn url(u: &str) -> Option<RoomUrl> {
    Some(RoomUrl(u.into()))
}

fn send(r: &Rooms, c: Command) {
    r.commands.send(c).unwrap();
}

fn ask(r: &Rooms, room: &str) {
    send(
        r,
        Command::Join(Box::new(JoinRequest {
            url: RoomUrl(room.into()),
            name: "ann".into(),
            password: "pw".into(),
            ..JoinRequest::default()
        })),
    );
}

/// The frames a room got since we last looked, without the pings and the clock's.
fn got(s: &mut ServerEnd) -> Vec<Value> {
    let mut out = Vec::new();
    while let Ok(t) = s.from_client.try_recv() {
        if t != "ping" && !t.contains(r#""t":"time""#) {
            out.push(serde_json::from_str(&t).unwrap());
        }
    }
    out
}

fn kinds(s: &mut ServerEnd) -> Vec<String> {
    got(s).iter().map(|v| v["t"].as_str().unwrap().to_owned()).collect()
}

fn say(s: &ServerEnd, v: &Value) {
    s.to_client.send(v.to_string()).unwrap();
}

fn welcome(s: &ServerEnd, me: u32) {
    say(
        s,
        &json!({"t":"welcome","v":2,"id":me,"resume":"s","resumed":false,"channels":["general"],
        "topics":{},"voiceChannels":["lounge"],"history":{},"mine":[],"pics":{},"profiles":{},"board":[],
        "emoji":[],"jams":[],"iceServers":[{"urls":format!("stun:{me}.example.org")}]}),
    );
}

fn roster(s: &ServerEnd, list: &[(u32, &str, Value)]) {
    let members: Vec<Value> = (list.iter())
        .map(|(id, name, voice)| json!({"id":id,"name":name,"voice":voice,"admin":false}))
        .collect();
    say(s, &json!({"t":"members","members":members}));
}

async fn join(r: &Rooms, net: &mut FakeNet, room: &str, me: u32) -> ServerEnd {
    ask(r, room);
    let mut s = net.accept().await.unwrap();
    assert_eq!(s.url, room);
    settle().await;
    welcome(&s, me);
    settle().await;
    assert_eq!(kinds(&mut s)[0], "join");
    s
}

/// In room A's lounge as 1 with bob (2); room B on screen as 2, where 1 is cat.
async fn apart(r: &Rooms, net: &mut FakeNet) -> (ServerEnd, ServerEnd) {
    let mut a = join(r, net, A, 1).await;
    send(r, Command::SetVoice(Some("lounge".into())));
    settle().await;
    roster(&a, &[(1, "ann", json!("lounge")), (2, "bob", json!("lounge"))]);
    settle().await;
    let mut b = join(r, net, B, 2).await;
    roster(&b, &[(2, "ann", json!(false)), (1, "cat", json!(false))]);
    settle().await;
    got(&mut a);
    got(&mut b);
    (a, b)
}

fn events(r: &mut Rooms) -> Vec<(Option<RoomUrl>, Event)> {
    std::iter::from_fn(|| r.events.try_recv().ok()).collect()
}

/// What the calls hear; the hand-over is answered as the platform does.
fn calls(r: &mut Rooms) -> Vec<CallEvent> {
    let all: Vec<_> = std::iter::from_fn(|| r.calls.try_recv().ok()).collect();
    for _ in all.iter().filter(|e| **e == CallEvent::HandOver) {
        send(r, Command::HandedOver);
    }
    all
}

fn signal(to: u32) -> Command {
    Command::Signal {
        to: MemberId(to),
        data: Signal::Watch { watch: true },
    }
}

fn mic(muted: bool, deafened: bool) -> Command {
    Command::SetMic { muted, deafened }
}

#[tokio::test(start_paused = true)]
async fn the_call_goes_on_while_another_room_is_on_screen() {
    let (mut r, mut net) = start();
    let (mut a, mut b) = apart(&r, &mut net).await;
    assert!(a.to_client.send("pong".into()).is_ok(), "room A's connection is up");
    assert_eq!(r.room.borrow().room, url(B));
    assert_eq!(r.people.borrow().room, url(B));
    assert_eq!(r.chat.borrow().room, url(B));
    // the call's own state is room A's
    assert_eq!(r.room.borrow().call.voice.as_deref(), Some("lounge"));
    assert_eq!(r.voice_people.borrow().room, url(A));
    assert_eq!(r.apart.borrow().as_ref().map(|p| p.url.clone()), url(A));

    // Mute and Deafen, a volume: the call's room hears; a message, the room on screen
    send(&r, mic(true, true));
    settle().await;
    assert_eq!(got(&mut a), [json!({"t":"mic","muted":true,"deafened":true})]);
    assert!(r.room.borrow().call.muted && r.room.borrow().call.deafened);
    got(&mut b);
    send(
        &r,
        Command::SetEars {
            name: "bob".into(),
            ears: Ears {
                volume: 0.5,
                ..Ears::default()
            },
        },
    );
    send(
        &r,
        Command::SendChat {
            channel: "general".into(),
            text: "hi".into(),
            reply: None,
        },
    );
    settle().await;
    assert_eq!(kinds(&mut b), ["chat"]);
    assert_eq!(kinds(&mut a), Vec::<String>::new());
    let ears = |r: &Rooms| {
        r.voice_people
            .borrow()
            .members
            .iter()
            .find(|p| p.name == "bob")
            .unwrap()
            .ears
    };
    assert!((ears(&r).volume - 0.5).abs() < f32::EPSILON);

    // back to it: the same connection, and the other one closes
    ask(&r, A);
    settle().await;
    assert!(net.accept_now().is_none(), "no new connection");
    assert_eq!(r.room.borrow().room, url(A));
    assert_eq!(r.room.borrow().phase, Phase::Joined);
    assert_eq!(r.people.borrow().members.len(), 2);
    assert!(r.apart.borrow().is_none());
    assert!(b.from_client.is_closed(), "room B's connection went");
    assert_eq!(kinds(&mut a), Vec::<String>::new(), "still in voice, nothing said");
    calls(&mut r);
}

#[tokio::test(start_paused = true)]
async fn ids_of_one_room_never_reach_the_other() {
    let (mut r, mut net) = start();
    let (mut a, mut b) = apart(&r, &mut net).await;
    calls(&mut r);
    settle().await;
    events(&mut r);
    // member 2 of each room, at once
    let watch = json!({"t":"signal","from":2,"data":{"kind":"watch","watch":true}});
    for s in [&a, &b] {
        say(s, &watch);
        say(s, &json!({"t":"ring","from":1,"channel":"lounge"}));
    }
    settle().await;
    let heard = calls(&mut r);
    assert!(heard.len() <= 1, "only the call's room signals the calls: {heard:?}");
    let rings: Vec<_> = (events(&mut r).into_iter())
        .filter(|(_, e)| matches!(e, Event::Ring { .. }))
        .map(|(u, _)| u)
        .collect();
    assert_eq!(rings.len(), 2);
    assert!(rings.contains(&url(A)) && rings.contains(&url(B)));
    // ours to the calls' friend goes to the call's room
    send(&r, signal(2));
    settle().await;
    assert_eq!(kinds(&mut a), ["signal"]);
    assert_eq!(kinds(&mut b), Vec::<String>::new());
    // the background room is reached through its own handle only
    let to_a = r.apart.borrow().as_ref().unwrap().commands.clone();
    to_a.send(Command::MarkRead {
        channel: "general".into(),
    })
    .unwrap();
    settle().await;
    assert_eq!(kinds(&mut b), Vec::<String>::new());
    // friends' files are the room on screen's
    let mut ice = Vec::new();
    while let Ok(FileEvent::Ice(i)) = r.files.try_recv() {
        ice.push(i);
    }
    ask(&r, A);
    settle().await;
    assert_eq!(r.files.try_recv().unwrap(), FileEvent::Ice(ice[0].clone()));
}

#[tokio::test(start_paused = true)]
async fn joining_voice_here_ends_the_call_there_first() {
    let (mut r, mut net) = start();
    let (mut a, mut b) = apart(&r, &mut net).await;
    send(&r, mic(true, false));
    settle().await;
    calls(&mut r);
    settle().await;
    got(&mut a);
    got(&mut b);
    roster(&b, &[(2, "ann", json!("lounge")), (1, "cat", json!("lounge"))]);
    send(&r, Command::SetVoice(Some("lounge".into())));
    settle().await;
    assert_eq!(got(&mut a), [json!({"t":"voice","joined":false})]);
    assert!(a.from_client.is_closed(), "room A's full connection closes");
    // still muted, and room B is told
    assert_eq!(kinds(&mut b), ["voice", "mic"]);
    assert!(r.room.borrow().call.muted);
    assert_eq!(r.room.borrow().call.voice.as_deref(), Some("lounge"));
    assert!(r.apart.borrow().is_none());
    assert_eq!(r.voice_people.borrow().room, url(B));

    // the old calls close before anyone of room B is called
    let all: Vec<_> = std::iter::from_fn(|| r.calls.try_recv().ok()).collect();
    let empty = all
        .iter()
        .position(|e| matches!(e, CallEvent::Peers { members, .. } if members.is_empty()));
    let over = all.iter().position(|e| *e == CallEvent::HandOver);
    let new = (all.iter()).position(
        |e| matches!(e, CallEvent::Peers { me, members, .. } if *me == MemberId(2) && members == &[MemberId(1)]),
    );
    assert!(empty < over && over < new && empty.is_some(), "{all:?}");
    assert!(all[over.unwrap()..].contains(&CallEvent::Muted(true)));

    // a signal the old calls still sent is dropped until the calls have taken the hand-over
    send(&r, signal(1));
    settle().await;
    assert_eq!(kinds(&mut b), Vec::<String>::new());
    send(&r, Command::HandedOver);
    send(&r, signal(1));
    settle().await;
    assert_eq!(kinds(&mut b), ["signal"]);
}

#[tokio::test(start_paused = true)]
async fn leaving_voice_closes_the_room_not_on_screen() {
    let (mut r, mut net) = start();
    let (mut a, b) = apart(&r, &mut net).await;
    calls(&mut r);
    send(&r, Command::SetVoice(None)); // the Leave button, and quitting
    settle().await;
    assert_eq!(got(&mut a), [json!({"t":"voice","joined":false})]);
    assert!(a.from_client.is_closed());
    assert!(!b.from_client.is_closed());
    assert!(r.apart.borrow().is_none());
    assert_eq!(r.room.borrow().room, url(B));
    assert_eq!(r.room.borrow().call.voice, None);
    assert!(matches!(&calls(&mut r)[0], CallEvent::Peers { members, .. } if members.is_empty()));
}

#[tokio::test(start_paused = true)]
async fn each_connection_drops_and_comes_back_by_itself() {
    let (r, mut net) = start();
    let (mut a, mut b) = apart(&r, &mut net).await;
    // the call's
    drop(a.to_client);
    let mut a2 = net.accept().await.unwrap();
    assert_eq!(a2.url, A);
    assert_eq!(r.room.borrow().phase, Phase::Joined, "the room on screen never noticed");
    assert_eq!(r.room.borrow().call.voice.as_deref(), Some("lounge"));
    settle().await;
    welcome(&a2, 1);
    settle().await;
    assert!(kinds(&mut a2).contains(&"voice".to_owned()), "back into its channel");
    assert_eq!(kinds(&mut b), Vec::<String>::new());
    a = a2;
    // the room on screen's
    drop(b.to_client);
    let b2 = net.accept().await.unwrap();
    assert_eq!(b2.url, B);
    assert!(matches!(r.room.borrow().phase, Phase::Reconnecting { .. }));
    assert_eq!(r.room.borrow().call.voice.as_deref(), Some("lounge"));
    settle().await;
    welcome(&b2, 2);
    settle().await;
    assert_eq!(r.room.borrow().phase, Phase::Joined);
    assert_eq!(kinds(&mut a), Vec::<String>::new());
}

#[tokio::test(start_paused = true)]
async fn a_kick_from_either_room_leaves_the_other() {
    for deleted in [false, true] {
        let gone = if deleted {
            json!({"t":"error","msg":"This room was deleted.","code":"deleted"})
        } else {
            json!({"t":"error","msg":"You were kicked."})
        };
        // from the call's room: the call ends, the one on screen stays
        let (r, mut net) = start();
        let (a, b) = apart(&r, &mut net).await;
        let call = r.apart.borrow().clone().unwrap();
        say(&a, &gone);
        settle().await;
        assert!(r.apart.borrow().is_none());
        assert!(
            matches!(call.room.borrow().phase, Phase::Removed(_)),
            "the app can say why"
        );
        assert_eq!(r.room.borrow().phase, Phase::Joined);
        assert_eq!(r.room.borrow().call.voice, None);
        // from the room on screen: the call goes on
        let (r, mut net) = start();
        let (mut a2, b2) = apart(&r, &mut net).await;
        say(&b2, &gone);
        settle().await;
        assert!(matches!(r.room.borrow().phase, Phase::Removed(_)));
        assert_eq!(r.room.borrow().call.voice.as_deref(), Some("lounge"));
        ask(&r, A);
        settle().await;
        assert_eq!(
            (r.room.borrow().room.clone(), r.room.borrow().phase.clone()),
            (url(A), Phase::Joined)
        );
        assert_eq!(kinds(&mut a2), Vec::<String>::new());
        drop((a, b));
    }
}

#[tokio::test(start_paused = true)]
async fn a_third_room_replaces_the_one_on_screen() {
    let (r, mut net) = start();
    let (mut a, b) = apart(&r, &mut net).await;
    let c = join(&r, &mut net, C, 9).await;
    assert!(b.from_client.is_closed() && !c.from_client.is_closed());
    assert_eq!(r.room.borrow().room, url(C));
    assert_eq!(r.apart.borrow().as_ref().map(|p| p.url.clone()), url(A));
    assert_eq!(kinds(&mut a), Vec::<String>::new());
    // Leave on the room on screen, then back to the call: never "no room" in between
    send(&r, Command::Leave);
    settle().await;
    assert_eq!(r.room.borrow().room, url(C));
    ask(&r, A);
    settle().await;
    assert_eq!(r.room.borrow().room, url(A));
}

#[tokio::test(start_paused = true)]
async fn without_a_call_a_switch_is_one_connection() {
    let (r, mut net) = start();
    let mut a = join(&r, &mut net, A, 1).await;
    let _b = join(&r, &mut net, B, 2).await;
    got(&mut a);
    assert!(a.from_client.is_closed());
    assert!(r.apart.borrow().is_none());
    send(&r, Command::Leave);
    settle().await;
    assert_eq!(
        (r.room.borrow().room.clone(), r.room.borrow().phase.clone()),
        (None, Phase::Idle)
    );
}

#[tokio::test(start_paused = true)]
async fn a_take_here_mutes_the_call_there_and_lets_it_go() {
    let (r, mut net) = start();
    let (mut a, b) = apart(&r, &mut net).await;
    // the room gives us (2) the record lock on a song
    let locked =
        |rec: Value| json!({"t":"members","members":[{"id":2,"name":"ann","voice":false,"admin":false,"rec":rec}]});
    say(&b, &locked(json!("s1")));
    settle().await;
    assert_eq!(got(&mut a), [json!({"t":"mic","muted":true,"deafened":false})]);
    say(&b, &locked(Value::Null));
    settle().await;
    assert_eq!(got(&mut a), [json!({"t":"mic","muted":false,"deafened":false})]);
}

/// A take that is saved only after you left its room lets go of the record lock there.
#[tokio::test(start_paused = true)]
async fn the_record_lock_is_let_go_in_the_room_left() {
    let (r, mut net) = start();
    let (mut a, _b) = apart(&r, &mut net).await;
    send(&r, Command::Jam(JamCmd::Unlock));
    settle().await;
    assert_eq!(got(&mut a)[0]["do"], "unlock");
}

/// A song's jam voice goes on too, its click with it, and the click stops with the call.
#[tokio::test(start_paused = true)]
async fn jam_voice_and_its_click_go_on() {
    let (mut r, mut net) = start();
    let a = join(&r, &mut net, A, 1).await;
    say(
        &a,
        &json!({"t":"jams","jams":[{"id":"s1","name":"Song","changed":1,"by":"ann","takes":0,"length":0}]}),
    );
    send(&r, Command::SetVoice(Some("jam:s1".into())));
    settle().await;
    roster(&a, &[(1, "ann", json!("jam:s1"))]);
    settle().await;
    let _b = join(&r, &mut net, B, 2).await;
    assert_eq!(r.room.borrow().call.voice.as_deref(), Some("jam:s1"));
    events(&mut r);
    say(
        &a,
        &json!({"t":"click","bpm":120,"beats":4,"at":1_700_000_000_000_u64,"by":1}),
    );
    settle().await;
    let click = |r: &mut Rooms| {
        (events(r).into_iter())
            .filter_map(|(u, e)| match e {
                Event::Jam(JamEvent::Together(pf_core::jam::together::TogetherEvent::Click(g))) => {
                    Some((u, g.is_some()))
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(click(&mut r), [(url(A), true)]);
    send(&r, Command::SetVoice(None));
    settle().await;
    assert_eq!(click(&mut r), [(url(A), false)]);
}

/// A take still going up when you look elsewhere: its answer reaches the room it is for.
#[tokio::test(start_paused = true)]
async fn an_uploads_answer_reaches_the_room_it_is_for() {
    let dir = std::env::temp_dir().join(format!("pf-rooms-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("mine.wav");
    std::fs::write(&file, vec![1u8; 2_000]).unwrap();
    let (mut r, mut net) = start();
    send(
        &r,
        Command::Jam(JamCmd::Init {
            dir: Some(dir.join("jam")),
            layout: pf_core::jam::vm::Layout::default(),
        }),
    );
    let mut a = join(&r, &mut net, A, 1).await;
    say(
        &a,
        &json!({"t":"jams","jams":[{"id":"s1","name":"Song","changed":1,"by":"ann","takes":0,"length":0}]}),
    );
    send(&r, Command::SetVoice(Some("lounge".into())));
    send(&r, Command::Jam(JamCmd::Open("s1".into())));
    send(
        &r,
        Command::Jam(JamCmd::Import {
            song: "s1".into(),
            path: file,
            ext: "wav".into(),
            name: "mine".into(),
            start: 0.0,
            length: 48_000.0,
            track: None,
        }),
    );
    settle().await;
    let up = got(&mut a).into_iter().find(|v| v["do"] == "upload").unwrap();
    let b = join(&r, &mut net, B, 2).await;
    let first_url = Arc::new(Mutex::new(None));
    say(&a, &json!({"t":"jamTicket","req":up["req"],"ticket":"t1"}));
    settle().await;
    let out = (events(&mut r).into_iter())
        .find_map(|(u, e)| match e {
            Event::Jam(JamEvent::Upload { out, url, .. }) => {
                *first_url.lock().unwrap() = Some(url);
                assert_eq!(u.unwrap().0, A);
                Some(out)
            }
            _ => None,
        })
        .unwrap();
    assert!(first_url.lock().unwrap().as_ref().unwrap().contains("/room/a/"));
    send(
        &r,
        Command::Jam(JamCmd::Uploaded {
            out,
            result: Ok("blob1".into()),
        }),
    );
    settle().await;
    let left = |r: &Rooms| r.apart.borrow().as_ref().unwrap().jam.borrow().transfers.len();
    assert_eq!(left(&r), 0, "landed in room A");
    drop((a, b, r));
    let _ = std::fs::remove_dir_all(dir);
}
