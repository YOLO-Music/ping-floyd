//! Room effects against a fake room: a live message sets them off (the room's phrases and magic markers too), the
//! welcome's history never does, and baby talk turned on or off live gives its fanfare once, with the seed kept.
#![allow(clippy::unwrap_used)]

use pf_core::chat::beth::Effect;
use pf_core::testing::{FakeSocket, ServerEnd, TestClock};
use pf_core::{Command, Core, Event, JoinRequest, RoomUrl, spawn};
use serde_json::json;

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
    let s = net.accept().await.unwrap();
    let welcome = json!({"t":"welcome","v":2,"id":5,"channels":["general"],"topics":{},"voiceChannels":[],
        "history":{"general":[{"id":1,"channel":"general","from":2,"name":"bob","text":"chocolate milk","ts":1000}]},
        "pics":{},"profiles":{},"board":[],"emoji":[],"jams":[],"ee":["pizza time"],"babytalk":true,"babySeed":7});
    s.to_client.send(welcome.to_string()).unwrap();
    let mut core = core;
    core.room.wait_for(|r| r.babytalk).await.unwrap();
    (core, s)
}

fn chat(id: u32, text: &str, fx: &serde_json::Value) -> String {
    json!({"t":"chat","msg":{"id":id,"channel":"general","from":2,"name":"bob","text":text,"ts":2000 + id},"fx":fx})
        .to_string()
}

#[tokio::test(start_paused = true)]
async fn a_rooms_display_name_and_picture_follow_the_room_within_limits() {
    let (mut core, s) = joined().await;
    assert_eq!(
        core.room.borrow().name,
        None,
        "a welcome without them: the address shows"
    );
    let pic = "data:image/png;base64,iVBORw0KGgo=";
    s.to_client
        .send(json!({"t":"roomLook","name":"x".repeat(60),"pic":pic}).to_string())
        .unwrap();
    let r = core.room.wait_for(|r| r.name.is_some()).await.unwrap().clone();
    assert_eq!(
        (r.name.as_deref(), r.pic.as_deref()),
        (Some("x".repeat(40).as_str()), Some(pic))
    );
    // a host that breaks the limits: no picture
    s.to_client
        .send(json!({"t":"roomLook","name":"Band","pic":"https://example.com/x.png"}).to_string())
        .unwrap();
    let r = core
        .room
        .wait_for(|r| r.name.as_deref() == Some("Band"))
        .await
        .unwrap()
        .clone();
    assert_eq!(r.pic, None);
    s.to_client.send(json!({"t":"roomLook"}).to_string()).unwrap();
    core.room.wait_for(|r| r.name.is_none()).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn live_messages_set_off_room_effects_and_baby_talk_its_fanfare() {
    let (mut core, s) = joined().await;
    assert_eq!(
        core.room.borrow().baby_seed,
        Some(7),
        "the welcome's seed, and no fanfare for it"
    );

    s.to_client
        .send(chat(2, "ok it's PIZZA time", &json!([{"id":"rain"}])))
        .unwrap();
    let Some(Event::Effects(e)) = core.events.recv().await else {
        panic!("effects")
    };
    assert_eq!(
        e,
        [
            Effect::Beth {
                text: Some("pizza time".into()),
                msg: Some(pf_proto::MsgId(2)),
            },
            Effect::Magic {
                fx: r#"{"id":"rain"}"#.into()
            }
        ]
    );
    // nothing to set off: no event; then baby talk off and on again, each once
    s.to_client.send(chat(3, "hi", &json!(null))).unwrap();
    s.to_client
        .send(json!({"t":"babytalk","on":false}).to_string())
        .unwrap();
    s.to_client
        .send(json!({"t":"babytalk","on":false}).to_string())
        .unwrap();
    s.to_client
        .send(json!({"t":"babytalk","on":true,"seed":9}).to_string())
        .unwrap();
    assert_eq!(
        core.events.recv().await,
        Some(Event::Babytalk(false)),
        "the plain message set off nothing"
    );
    assert_eq!(core.events.recv().await, Some(Event::Babytalk(true)));
    core.room.wait_for(|r| r.baby_seed == Some(9)).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_renamed_channel_keeps_its_messages_and_a_renamed_voice_channel_keeps_us_in_it() {
    let (mut core, mut s) = joined().await;
    let says = |v: serde_json::Value| s.to_client.send(v.to_string()).unwrap();
    says(json!({"t":"channelRenamed","from":"general","to":"lobby"}));
    says(json!({"t":"channels","channels":["lobby"],"topics":{}}));
    let c = core
        .chat
        .wait_for(|c| c.channels[0].name == "lobby")
        .await
        .unwrap()
        .clone();
    assert_eq!(c.channels[0].messages.len(), 1);
    assert_eq!(
        c.channels[0].was.as_deref(),
        Some("general"),
        "the app moves its draft and bell"
    );

    says(json!({"t":"voiceChannels","voiceChannels":["lounge"]}));
    core.commands.send(Command::SetVoice(Some("lounge".into()))).unwrap();
    core.room
        .wait_for(|r| r.call.voice.as_deref() == Some("lounge"))
        .await
        .unwrap();
    while s.from_client.try_recv().is_ok() {}
    says(json!({"t":"channelRenamed","from":"lounge","to":"studio","voice":true}));
    says(json!({"t":"voiceChannels","voiceChannels":["studio"]}));
    core.room.wait_for(|r| r.voice_channels == ["studio"]).await.unwrap();
    assert_eq!(core.room.borrow().call.voice.as_deref(), Some("studio"));
    while let Ok(sent) = s.from_client.try_recv() {
        assert!(!sent.contains("\"voice\""), "nothing to say about voice: {sent}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_songs_system_lines_show_and_are_never_unread_or_yours() {
    let (mut core, s) = joined().await;
    let line = |id: u32, from: u32| {
        json!({"id": id, "channel": "jam:s1", "from": from, "name": "bob", "text": "@everyone added a take",
            "ts": 2_000_000_000_000_u64 + u64::from(id), "system": "take"})
    };
    s.to_client
        .send(json!({"t": "jamChat", "channel": "jam:s1", "msgs": [], "mine": [], "system": [line(1, 2)]}).to_string())
        .unwrap();
    s.to_client
        .send(json!({"t": "system", "msg": line(2, 1)}).to_string())
        .unwrap();
    let chat = core
        .chat
        .wait_for(|c| c.songs.iter().any(|s| s.messages.len() == 2))
        .await
        .unwrap()
        .clone();
    let s = &chat.songs[0];
    assert!(s.messages.iter().all(|m| m.system && !m.mine && !m.mentions_me));
    assert_eq!((s.unread, s.mentions), (0, 0));
}

#[tokio::test(start_paused = true)]
async fn two_renames_before_the_app_looks_keep_every_earlier_name() {
    let (mut core, s) = joined().await;
    for (from, to) in [("general", "lobby"), ("lobby", "hall")] {
        let says = |v: serde_json::Value| s.to_client.send(v.to_string()).unwrap();
        says(json!({"t":"channelRenamed","from":from,"to":to}));
        says(json!({"t":"channels","channels":[to],"topics":{}}));
    }
    let c = core
        .chat
        .wait_for(|c| c.channels[0].name == "hall")
        .await
        .unwrap()
        .clone();
    assert_eq!(c.channels[0].was.as_deref(), Some("general\nlobby"));
}
