//! The room's Google Drive against a fake room (server/drive.ts speaks this; its own tests run a fake Google): the
//! status after the welcome, Link opening Google's page once, Unlink, and a broken link's words. No Google here.
#![allow(clippy::unwrap_used)]

use pf_core::testing::{FakeSocket, ServerEnd, TestClock};
use pf_core::{Command, Core, Event, JoinRequest, RoomUrl, spawn};
use pf_proto::DriveReq;
use serde_json::{Value, json};

async fn next_json(s: &mut ServerEnd) -> Value {
    loop {
        let t = s.from_client.recv().await.unwrap();
        if t != "ping" && !t.contains(r#""t":"time""#) {
            return serde_json::from_str(&t).unwrap();
        }
    }
}

async fn joined() -> (Core, ServerEnd) {
    let (socket, mut net) = FakeSocket::new();
    let (core, task) = spawn(socket, TestClock::default());
    tokio::spawn(task);
    let req = JoinRequest {
        url: RoomUrl("ws://x/room/drive".into()),
        name: "alice".into(),
        ..JoinRequest::default()
    };
    core.commands.send(Command::Join(Box::new(req))).unwrap();
    let mut s = net.accept().await.unwrap();
    assert_eq!(next_json(&mut s).await["t"], "join");
    let welcome = json!({"t":"welcome","v":2,"id":5,"channels":["general"],"topics":{},"voiceChannels":[],
        "history":{},"pics":{},"profiles":{},"board":[],"emoji":[],"jams":[],"fileMax":26_214_400});
    s.to_client.send(welcome.to_string()).unwrap();
    (core, s)
}

async fn said(core: &mut Core, s: &mut ServerEnd) -> Value {
    let _ = core;
    loop {
        let m = next_json(s).await;
        if m["t"] == "drive" {
            return m;
        }
    }
}

#[tokio::test(start_paused = true)]
async fn status_link_and_unlink_go_through_the_room() {
    let (mut core, mut s) = joined().await;
    assert_eq!(
        said(&mut core, &mut s).await,
        json!({"t":"drive","do":"status"}),
        "asked after the welcome"
    );
    s.to_client
        .send(json!({"t":"drive","linked":false}).to_string())
        .unwrap();
    assert!(
        !core
            .room
            .wait_for(|r| !r.drive.linked && r.drive_linked == r.drive.linked)
            .await
            .unwrap()
            .drive
            .linked
    );

    core.commands.send(Command::Drive(DriveReq::Link)).unwrap();
    assert_eq!(said(&mut core, &mut s).await, json!({"t":"drive","do":"link"}));
    assert!(
        core.room.wait_for(|r| r.drive.linking).await.is_ok(),
        "waiting for the browser"
    );
    let page = "https://accounts.google.com/o/oauth2/v2/auth?state=fake";
    s.to_client.send(json!({"t":"drive","url":page}).to_string()).unwrap();
    loop {
        if let Event::DriveSignIn(u) = core.events.recv().await.unwrap() {
            assert_eq!(u, page, "the page the room made, opened in the system browser");
            break;
        }
    }
    // the admin finished in the browser: everyone hears it
    s.to_client
        .send(json!({"t":"drive","linked":true,"email":"band@example.com"}).to_string())
        .unwrap();
    let r = core.room.wait_for(|r| r.drive.linked).await.unwrap().clone();
    assert_eq!(r.drive.email.as_deref(), Some("band@example.com"));
    assert!(r.drive_linked && !r.drive.linking);

    core.commands.send(Command::Drive(DriveReq::Unlink)).unwrap();
    assert_eq!(said(&mut core, &mut s).await, json!({"t":"drive","do":"unlink"}));
    s.to_client
        .send(json!({"t":"drive","linked":false,"error":"Google Drive was unlinked."}).to_string())
        .unwrap();
    let r = core.room.wait_for(|r| !r.drive.linked).await.unwrap().clone();
    assert_eq!(r.drive.error.as_deref(), Some("Google Drive was unlinked."));
}
