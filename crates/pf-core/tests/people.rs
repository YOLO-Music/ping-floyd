//! People (#926): pictures, profiles, guests and Offline, one fake-socket test each.
#![allow(clippy::unwrap_used)] // test helpers

use std::time::Duration;

use pf_core::testing::{FakeNet, FakeSocket, MemStorage, ServerEnd, TestClock};
use pf_core::{
    Command, Core, Ears, Event, JoinRequest, KeepPeople, NoIdentity, PeopleVm, RoomUrl, Storage, spawn,
    spawn_with_reads,
};
use pf_proto::{MemberId, Profile};
use serde_json::{Value, json};

fn start() -> (Core, FakeNet, TestClock) {
    let (socket, net) = FakeSocket::new();
    let clock = TestClock::default();
    let (core, task) = spawn(socket, clock.clone());
    tokio::spawn(task);
    (core, net, clock)
}

/// A room server's full welcome for id 5 (`offline` present), with `extra` fields over it.
fn welcome(resumed: bool, extra: &Value) -> String {
    let mut w = json!({"t":"welcome","v":2,"id":5,"resume":"s","resumed":resumed,"channels":["general"],"topics":{},
        "voiceChannels":["lounge"],"history":{},"mine":[],"pics":{},"profiles":{},"board":[],"emoji":[],"jams":[],
        "offline":[]});
    for (k, v) in extra.as_object().unwrap() {
        w[k] = v.clone();
    }
    w.to_string()
}

fn member(id: u32, name: &str, who: &str) -> Value {
    json!({"id":id,"name":name,"who":who,"voice":false,"admin":false})
}

fn members(list: &[Value]) -> String {
    json!({"t":"members","members":list}).to_string()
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

/// Joins; the server answers `welcome`. Returns the server end after the join message.
async fn joined(core: &Core, net: &mut FakeNet, welcome: String) -> ServerEnd {
    let req = JoinRequest {
        url: RoomUrl("ws://x/room/jam".into()),
        name: "alice".into(),
        password: "pw".into(),
        ..JoinRequest::default()
    };
    core.commands.send(Command::Join(Box::new(req))).unwrap();
    let mut s = net.accept().await.unwrap();
    assert_eq!(next_json(&mut s).await["t"], "join");
    s.to_client.send(welcome).unwrap();
    s
}

fn teal() -> Profile {
    Profile {
        color: Some("teal".into()),
        font: Some("mono".into()),
        about: Some("bass".into()),
    }
}

async fn people(core: &mut Core, f: impl Fn(&PeopleVm) -> bool) -> PeopleVm {
    core.people.wait_for(f).await.unwrap().clone()
}

#[tokio::test(start_paused = true)]
async fn pictures_and_profiles_from_welcome_then_avatar_and_profile_messages() {
    let (mut core, mut net, _) = start();
    let s = joined(
        &core,
        &mut net,
        welcome(
            false,
            &json!({"pics":{"2":"data:image/jpeg;base64,BOB"},"profiles":{"2":{"color":"teal","font":"mono","about":"bass"}}}),
        ),
    )
    .await;
    s.to_client
        .send(members(&[
            member(2, "bob", "a:bob"),
            member(3, "cat", "a:cat"),
            member(5, "alice", "g:x"),
        ]))
        .unwrap();
    let p = people(&mut core, |p| p.members.len() == 3).await;
    assert_eq!(p.members[0].pic.as_deref(), Some("data:image/jpeg;base64,BOB"));
    assert_eq!(p.members[0].profile, Some(teal()));
    assert_eq!((p.members[1].pic.clone(), p.members[1].profile.clone()), (None, None));

    s.to_client
        .send(json!({"t":"avatar","id":3,"pic":"data:image/jpeg;base64,CAT"}).to_string())
        .unwrap();
    s.to_client
        .send(json!({"t":"avatar","id":2,"pic":null}).to_string())
        .unwrap();
    s.to_client
        .send(json!({"t":"profile","id":3,"profile":{"color":"red"}}).to_string())
        .unwrap();
    let p = people(&mut core, |p| p.members[1].profile.is_some()).await;
    assert_eq!(p.members[0].pic, None, "a null picture removes it");
    assert_eq!(p.members[1].pic.as_deref(), Some("data:image/jpeg;base64,CAT"));
    assert_eq!(p.members[1].profile.as_ref().unwrap().color.as_deref(), Some("red"));
}

#[tokio::test(start_paused = true)]
async fn guests_and_offline_on_a_room_server() {
    let (mut core, mut net, _) = start();
    let offline: Vec<Value> = (0..105)
        .map(|i| json!({"who":format!("a:o{i}"),"name":format!("o{i}"),"seen":1000 + i}))
        .chain([json!({"who":"a:bob","name":"bob","pic":"data:image/jpeg;base64,BOB","seen":5000})])
        .collect();
    let s = joined(&core, &mut net, welcome(false, &json!({ "offline": offline }))).await;
    s.to_client
        .send(members(&[member(5, "alice", "g:x"), member(7, "dan", "a:dan")]))
        .unwrap();
    let p = people(&mut core, |p| p.members.len() == 2).await;
    assert!(p.members[0].guest, "no signed identity: a guest");
    assert!(!p.members[1].guest);
    assert_eq!(p.offline.len(), 100, "at most 100");
    assert_eq!(p.offline[0].who, "a:bob", "last seen first");
    assert_eq!(p.offline[0].pic.as_deref(), Some("data:image/jpeg;base64,BOB"));
    assert_eq!(p.offline[1].who, "a:o104");

    // bob is back: Online, not Offline; dan leaves: Offline
    s.to_client
        .send(members(&[member(5, "alice", "g:x"), member(8, "bob", "a:bob")]))
        .unwrap();
    s.to_client
        .send(json!({"t":"offline","who":"a:dan","name":"dan","seen":9000}).to_string())
        .unwrap();
    let p = people(&mut core, |p| p.offline.first().is_some_and(|o| o.who == "a:dan")).await;
    assert!(p.offline.iter().all(|o| o.who != "a:bob"));
    // bob leaves again with no `offline` from the room
    s.to_client.send(members(&[member(5, "alice", "g:x")])).unwrap();
    let p = people(&mut core, |p| p.members.len() == 1).await;
    assert!(
        p.offline.iter().all(|o| o.who != "a:bob"),
        "not Offline again unless the room says so"
    );
}

#[tokio::test(start_paused = true)]
async fn a_host_has_no_guests() {
    let (mut core, mut net, _) = start();
    let mut w: Value = serde_json::from_str(&welcome(false, &json!({}))).unwrap();
    w.as_object_mut().unwrap().remove("offline");
    let s = joined(&core, &mut net, w.to_string()).await;
    s.to_client
        .send(members(&[member(5, "alice", "g:x"), member(2, "bob", "g:y")]))
        .unwrap();
    let p = people(&mut core, |p| p.members.len() == 2).await;
    assert!(p.members.iter().all(|m| !m.guest));
    assert_eq!(p.offline, []);
}

#[tokio::test(start_paused = true)]
async fn our_picture_and_profile_go_out_after_every_welcome_and_a_resume_keeps_friends_pictures() {
    let (mut core, mut net, _) = start();
    // set before joining: the user's, kept for every join
    core.commands
        .send(Command::SetAvatar(Some("data:image/jpeg;base64,ME".into())))
        .unwrap();
    core.commands.send(Command::SetProfile(teal())).unwrap();
    let mut s = joined(
        &core,
        &mut net,
        welcome(
            false,
            &json!({"pics":{"2":"data:image/jpeg;base64,BOB"},"profiles":{"2":{"color":"red"}}}),
        ),
    )
    .await;
    assert_eq!(
        next_json(&mut s).await,
        json!({"t":"avatar","pic":"data:image/jpeg;base64,ME"})
    );
    assert_eq!(
        next_json(&mut s).await,
        json!({"t":"profile","profile":{"color":"teal","font":"mono","about":"bass"}})
    );
    s.to_client
        .send(members(&[member(2, "bob", "a:bob"), member(5, "alice", "g:x")]))
        .unwrap();
    people(&mut core, |p| p.members.len() == 2).await;

    // a blip: the resumed welcome has no pictures (bob isn't back yet); his stay, and ours goes out again
    drop(s);
    let mut s = net.accept().await.unwrap();
    assert_eq!(next_json(&mut s).await["t"], "join");
    s.to_client.send(welcome(true, &json!({}))).unwrap();
    let mut sent = vec![];
    while sent.len() < 3 {
        sent.push(next_json(&mut s).await["t"].clone());
    }
    assert_eq!(sent, ["voice", "avatar", "profile"]);
    let p = core.people.borrow().clone();
    let bob = p.members.iter().find(|m| m.id == MemberId(2)).unwrap();
    assert_eq!(bob.pic.as_deref(), Some("data:image/jpeg;base64,BOB"));
    assert!(bob.profile.is_some());

    // removing ours says `pic: null`
    core.commands.send(Command::SetAvatar(None)).unwrap();
    assert_eq!(next_json(&mut s).await, json!({"t":"avatar","pic":null}));
}

#[tokio::test(start_paused = true)]
async fn a_new_id_drops_old_pictures_and_profiles() {
    let (mut core, mut net, _) = start();
    let s = joined(
        &core,
        &mut net,
        welcome(
            false,
            &json!({"pics":{"2":"data:image/jpeg;base64,BOB"},"profiles":{"2":{"color":"red"}}}),
        ),
    )
    .await;
    s.to_client
        .send(members(&[member(2, "bob", "a:bob"), member(5, "alice", "g:x")]))
        .unwrap();
    people(&mut core, |p| p.members.len() == 2).await;
    drop(s);
    let mut s = net.accept().await.unwrap();
    next_json(&mut s).await;
    s.to_client.send(welcome(false, &json!({}))).unwrap();
    while core.events.recv().await.unwrap() != Event::SessionReset {}
    s.to_client
        .send(members(&[member(2, "bob", "a:bob"), member(5, "alice", "g:x")]))
        .unwrap();
    let p = people(&mut core, |p| p.members.len() == 2).await;
    assert!(p.members.iter().all(|m| m.pic.is_none() && m.profile.is_none()));
}

#[tokio::test(start_paused = true)]
async fn our_profile_shows_at_once_and_goes_out_at_most_once_per_2_1_s() {
    let (mut core, mut net, clock) = start();
    let mut s = joined(&core, &mut net, welcome(false, &json!({}))).await;
    s.to_client.send(members(&[member(5, "alice", "g:x")])).unwrap();
    people(&mut core, |p| p.members.len() == 1).await;
    core.commands.send(Command::SetProfile(teal())).unwrap();
    let p = people(&mut core, |p| p.members[0].profile.is_some()).await;
    assert_eq!(
        p.members[0].profile,
        Some(teal()),
        "ours shows before the room echoes it"
    );
    assert_eq!(next_json(&mut s).await["profile"]["color"], "teal");

    // a second change right after waits out the room's limit; the same one again isn't sent
    let red = Profile {
        color: Some("red".into()),
        font: None,
        about: None,
    };
    core.commands.send(Command::SetProfile(red.clone())).unwrap();
    core.commands.send(Command::SetProfile(red)).unwrap();
    assert_eq!(
        next_json(&mut s).await,
        json!({"t":"profile","profile":{"color":"red"}})
    );
    assert!(clock.sleeps().contains(&Duration::from_millis(2100)));
    tokio::time::sleep(Duration::from_secs(5)).await;
    while let Ok(t) = s.from_client.try_recv() {
        assert_eq!(t, "ping");
    }
}

/// Each launch reads what the last one kept, in today's `people` shape; a renamed friend keeps theirs, in the main room
/// only; the others' and what today's app wrote stay.
#[tokio::test(start_paused = true)]
async fn a_friends_volumes_and_mutes_are_kept_across_launches() {
    let st = MemStorage::default();
    let kept = || serde_json::from_str::<Value>(&st.get("people").unwrap()).unwrap();
    st.set(
        "people",
        r#"{"Sam":{"volume":0.25,"muted":true,"guitarVolume":7,"shareVolume":"loud"},"Old":5}"#,
    );
    let launch = async |lite: bool| {
        let (socket, mut net) = FakeSocket::new();
        let (core, task) = spawn_with_reads(socket, TestClock::default(), NoIdentity, KeepPeople(st.clone()));
        tokio::spawn(task);
        let req = JoinRequest {
            url: RoomUrl("ws://x/room/jam".into()),
            lite: lite.then(Default::default),
            ..JoinRequest::default()
        };
        core.commands.send(Command::Join(Box::new(req))).unwrap();
        let mut s = net.accept().await.unwrap();
        next_json(&mut s).await;
        s.to_client.send(welcome(false, &json!({}))).unwrap();
        (core, net, s)
    };
    let roster = |s: &ServerEnd, name: &str| {
        let list = [
            member(5, "alice", "g:x"),
            member(6, "sam", "g:z"),
            member(7, name, "g:y"),
        ];
        s.to_client.send(members(&list)).unwrap();
    };
    let ears = |p: &PeopleVm, name: &str| p.members.iter().find(|m| m.name == name).unwrap().ears;

    let (mut core, _net, s) = launch(false).await;
    roster(&s, "Robert");
    let p = people(&mut core, |p| p.members.len() == 3).await;
    let sam = Ears {
        volume: 0.25,
        muted: true,
        ..Ears::default()
    };
    assert_eq!(ears(&p, "sam"), sam, "today's, whatever the case, bad levels at 100%");
    let mix = Ears {
        volume: 0.7,
        instrument_volume: 0.5,
        instrument_muted: true,
        share_volume: 0.1,
        share_muted: true,
        muted: false,
    };
    let set = Command::SetEars {
        name: "Robert".into(),
        ears: mix,
    };
    core.commands.send(set).unwrap();
    people(&mut core, |p| p.members.iter().any(|m| m.ears == mix)).await;
    let robert =
        json!({"volume":0.7,"muted":false,"shareVolume":0.1,"shareMuted":true,"guitarVolume":0.5,"guitarMuted":true});
    assert_eq!(kept()["Robert"], robert);
    assert_eq!(kept()["Sam"]["volume"], 0.25);

    // a room in the background: someone else of that name
    let (mut lite, _net2, l) = launch(true).await;
    roster(&l, "Robert");
    people(&mut lite, |p| p.members.len() == 3).await;
    roster(&l, "Zed");
    people(&mut lite, |p| p.members.iter().any(|m| m.name == "Zed")).await;
    assert_eq!(kept()["Robert"], robert);

    let (mut core, _net, s) = launch(false).await;
    roster(&s, "robert");
    let p = people(&mut core, |p| p.members.len() == 3).await;
    assert_eq!((ears(&p, "robert"), ears(&p, "sam")), (mix, sam), "after a restart");
    roster(&s, "Bobby");
    let p = people(&mut core, |p| p.members.iter().any(|m| m.name == "Bobby")).await;
    assert_eq!(ears(&p, "Bobby"), mix);
    assert_eq!((&kept()["Bobby"], kept().get("Robert")), (&robert, None));
}

#[tokio::test(start_paused = true)]
async fn a_rename_keeps_the_volume_we_set_for_them() {
    let (mut core, mut net, _) = start();
    let s = joined(&core, &mut net, welcome(false, &json!({}))).await;
    s.to_client
        .send(members(&[member(5, "alice", "g:x"), member(7, "robert", "g:y")]))
        .unwrap();
    people(&mut core, |p| p.members.len() == 2).await;
    let ears = pf_core::Ears {
        volume: 0.5,
        ..pf_core::Ears::default()
    };
    core.commands
        .send(Command::SetEars {
            name: "Robert".into(),
            ears,
        })
        .unwrap();
    people(&mut core, |p| {
        p.members.iter().any(|m| (m.ears.volume - 0.5).abs() < f32::EPSILON)
    })
    .await;
    s.to_client
        .send(members(&[member(5, "alice", "g:x"), member(7, "bobby", "g:y")]))
        .unwrap();
    let p = people(&mut core, |p| p.members.iter().any(|m| m.name == "bobby")).await;
    let bobby = p.members.iter().find(|m| m.name == "bobby").unwrap();
    assert!(
        (bobby.ears.volume - 0.5).abs() < f32::EPSILON,
        "the volume follows the new name"
    );
}
