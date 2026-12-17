//! The soundboard against a fake room: the board from the welcome and its changes, Add sounds' search, a tap going out,
//! and which sounds reach the player (soundboard.ts `gotSound`). Nothing here plays a sound.
#![allow(clippy::unwrap_used)]

use pf_core::testing::{FakeSocket, ServerEnd, TestClock};
use pf_core::{Command, Core, Ears, Event, JoinRequest, RoomUrl, spawn};
use pf_proto::{BoardReq, MemberId};
use serde_json::{Value, json};

async fn next_json(s: &mut ServerEnd) -> Value {
    loop {
        let t = s.from_client.recv().await.unwrap();
        // the room clock's round trips (`{"t":"time"}`) go out after each welcome: not what these look for
        if t != "ping" && !t.contains(r#""t":"time""#) {
            return serde_json::from_str(&t).unwrap();
        }
    }
}

const AIR: &str = "https://www.myinstants.com/media/sounds/airhorn.mp3";

/// Joined as alice (5) with bob (2), the board holding the airhorn.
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
    let mut s = net.accept().await.unwrap();
    assert_eq!(next_json(&mut s).await["t"], "join");
    let welcome = json!({"t":"welcome","v":2,"id":5,"channels":["general"],"topics":{},"voiceChannels":["Lounge"],
        "history":{},"pics":{},"profiles":{},"board":[{"name":"airhorn","url":AIR}],"emoji":[],"jams":[]});
    s.to_client.send(welcome.to_string()).unwrap();
    let members = json!({"t":"members","members":[
        {"id":2,"name":"bob","voice":"Lounge","admin":false},{"id":5,"name":"alice","voice":false,"admin":false}]});
    s.to_client.send(members.to_string()).unwrap();
    let mut core = core;
    core.people.wait_for(|p| p.members.len() == 2).await.unwrap();
    (core, s)
}

fn sound(from: u32) -> String {
    json!({"t":"sound","from":from,"name":"airhorn","url":AIR}).to_string()
}

#[tokio::test(start_paused = true)]
async fn the_board_its_search_and_a_tap_go_through_the_room() {
    let (mut core, mut s) = joined().await;
    assert_eq!(core.room.borrow().board[0].name, "airhorn", "the welcome's board");

    core.commands.send(Command::PlaySound { url: AIR.into() }).unwrap();
    assert_eq!(next_json(&mut s).await, json!({"t":"sound","url":AIR}));

    core.commands.send(Command::Sounds { q: " Bruh ".into() }).unwrap();
    assert_eq!(next_json(&mut s).await, json!({"t":"sounds","q":"bruh"}));
    assert!(
        core.room
            .wait_for(|r| r.sounds.is_some())
            .await
            .unwrap()
            .sounds
            .as_ref()
            .unwrap()
            .loading
    );
    // a stale answer (another q) is ignored; ours shows
    s.to_client
        .send(json!({"t":"sounds","q":"x","results":[]}).to_string())
        .unwrap();
    let bruh = json!({"name":"bruh","url":"https://www.myinstants.com/media/sounds/bruh.mp3"});
    s.to_client
        .send(json!({"t":"sounds","q":"bruh","results":[bruh]}).to_string())
        .unwrap();
    let r = core
        .room
        .wait_for(|r| r.sounds.as_ref().is_some_and(|v| !v.loading))
        .await
        .unwrap()
        .sounds
        .clone();
    assert_eq!(r.unwrap().results[0].name, "bruh");
    // under 2 characters asks for the top list, as today
    core.commands.send(Command::Sounds { q: "b".into() }).unwrap();
    assert_eq!(next_json(&mut s).await, json!({"t":"sounds","q":""}));

    let add = BoardReq::Add {
        name: "bruh".into(),
        url: "https://www.myinstants.com/media/sounds/bruh.mp3".into(),
    };
    core.commands.send(Command::Board(add)).unwrap();
    assert_eq!(
        next_json(&mut s).await,
        json!({"t":"board","do":"add","name":"bruh","url":"https://www.myinstants.com/media/sounds/bruh.mp3"})
    );
    s.to_client
        .send(json!({"t":"board","sounds":[bruh]}).to_string())
        .unwrap();
    core.room
        .wait_for(|r| r.board.len() == 1 && r.board[0].name == "bruh")
        .await
        .unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_sound_plays_only_in_voice_not_deafened_and_not_from_someone_muted() {
    let (mut core, mut s) = joined().await;
    let played = async |core: &mut Core, s: &ServerEnd, from: u32| {
        s.to_client.send(sound(from)).unwrap();
        // a marker notice after it: everything before it has been handled
        s.to_client
            .send(json!({"t":"notice","text":"mark"}).to_string())
            .unwrap();
        let mut got = false;
        loop {
            match core.events.recv().await.unwrap() {
                Event::Sound { from: f, url, .. } => {
                    assert_eq!((f, url.as_str()), (MemberId(from), AIR));
                    got = true;
                }
                Event::Notice(n) if n == "mark" => return got,
                _ => {}
            }
        }
    };
    assert!(!played(&mut core, &s, 2).await, "out of voice: nothing");

    core.commands.send(Command::SetVoice(Some("Lounge".into()))).unwrap();
    assert_eq!(next_json(&mut s).await["t"], "voice");
    assert!(played(&mut core, &s, 2).await, "a friend's sound in our channel");
    assert!(played(&mut core, &s, 5).await, "our own comes back to us too");

    let muted = Ears {
        muted: true,
        ..Ears::default()
    };
    core.commands
        .send(Command::SetEars {
            name: "bob".into(),
            ears: muted,
        })
        .unwrap();
    core.people
        .wait_for(|p| p.members.iter().any(|m| m.ears.muted))
        .await
        .unwrap();
    assert!(!played(&mut core, &s, 2).await, "Mute for me covers their sounds");
    assert!(played(&mut core, &s, 5).await);

    core.commands
        .send(Command::SetMic {
            muted: false,
            deafened: true,
        })
        .unwrap();
    core.room.wait_for(|r| r.call.deafened).await.unwrap();
    assert!(!played(&mut core, &s, 5).await, "deafened: nothing");
}
