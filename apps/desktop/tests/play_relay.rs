//! Play for everyone in a room this app hosts: pf-relay sends on only what pf-proto reads, so the app's frame has to
//! be one (whole samples and milliseconds).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use std::time::Duration;

use pf_core::jam::state::JamCmd;
use pf_core::{Command, JoinRequest, RoomUrl, TokioClock, WsSocket};
use pf_relay::{Options, Relay};

#[tokio::test]
async fn play_for_everyone_reaches_a_room_hosted_by_pf_relay() {
    let dir = std::env::temp_dir().join(format!("pf-play-relay-{}", std::process::id()));
    let relay = Relay::start(Options {
        port: 0,
        host: Some("127.0.0.1".parse().unwrap()),
        password: "pw".into(),
        data_file: dir.join("chat.json"),
    })
    .await
    .unwrap();
    let (core, task) = pf_core::spawn(WsSocket, TokioClock);
    tokio::spawn(task);
    let send = |c| core.commands.send(c).unwrap();
    send(Command::Join(Box::new(JoinRequest {
        url: RoomUrl(format!("ws://127.0.0.1:{}/room/x", relay.addr.port())),
        name: "Ada".into(),
        password: "pw".into(),
        ..JoinRequest::default()
    })));
    let mut jam = core.jam.clone();
    let mut room = core.room.clone();
    let wait = Duration::from_secs(10);
    tokio::time::timeout(wait, room.wait_for(|r| r.me.is_some()))
        .await
        .expect("joined")
        .unwrap();
    send(Command::SetVoice(Some("lounge".into())));
    send(Command::Jam(JamCmd::New {
        name: Some("Blue".into()),
        bpm: Some(120.0),
        beats: Some(4),
    }));
    tokio::time::timeout(wait, jam.wait_for(|j| j.open.is_some()))
        .await
        .expect("a song")
        .unwrap();
    send(Command::Jam(JamCmd::PlayEveryone {
        from: 1000.4,
        loop_: Some((0.0, 2.0)), // from the first bar (the app counts from 0, the wire from 1)
    }));
    tokio::time::timeout(wait, jam.wait_for(|j| j.together.play.is_some()))
        .await
        .expect("the room sends the play back")
        .unwrap();
    drop(core);
    relay.close().await;
    let _ = std::fs::remove_dir_all(dir);
}
