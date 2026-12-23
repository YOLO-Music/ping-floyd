//! What the session tells the calls (#978): who to call, the room's signals, Mute and Deafen, gains, settings.
#![allow(clippy::unwrap_used)] // test helpers

use pf_core::testing::{FakeNet, FakeSocket, ServerEnd, TestClock};
use pf_core::{AudioQuality, CallEvent, Command, Core, Ears, Event, Gains, JoinRequest, Phase, RoomUrl, spawn};
use pf_proto::{MemberId, Signal};
use serde_json::{Value, json};

fn start() -> (Core, FakeNet) {
    let (socket, net) = FakeSocket::new();
    let (core, task) = spawn(socket, TestClock::default());
    tokio::spawn(task);
    (core, net)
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

async fn joined(core: &Core, net: &mut FakeNet) -> ServerEnd {
    let req = JoinRequest {
        url: RoomUrl("ws://x/room/jam".into()),
        name: "alice".into(),
        password: "pw".into(),
        ..JoinRequest::default()
    };
    core.commands.send(Command::Join(Box::new(req))).unwrap();
    let mut s = net.accept().await.unwrap();
    assert_eq!(next_json(&mut s).await["t"], "join");
    let welcome = json!({"t":"welcome","v":2,"id":5,"resume":"s","resumed":false,"channels":["general"],
        "topics":{},"voiceChannels":["lounge","stage"],"history":{},"mine":[],"pics":{},"profiles":{},"board":[],
        "emoji":[],"jams":[],"iceServers":[{"urls":"stun:example.org"}]});
    s.to_client.send(welcome.to_string()).unwrap();
    // a command sent before the core has read the welcome is lost, and the paused clock then runs on
    let mut room = core.room.clone();
    room.wait_for(|r| r.phase == Phase::Joined).await.unwrap();
    s
}

fn roster(s: &ServerEnd, list: &[(u32, &str, Value)]) {
    let members: Vec<Value> = list
        .iter()
        .map(|(id, name, voice)| json!({"id":id,"name":name,"voice":voice,"admin":false}))
        .collect();
    s.to_client
        .send(json!({"t":"members","members":members}).to_string())
        .unwrap();
}

async fn next_call(core: &mut Core) -> CallEvent {
    core.calls.recv().await.unwrap()
}

/// The next `Peers`, skipping the gains and mute events around it.
async fn peers(core: &mut Core) -> Vec<MemberId> {
    loop {
        if let CallEvent::Peers {
            members,
            me,
            ice_servers,
        } = next_call(core).await
        {
            assert_eq!(me, MemberId(5));
            assert_eq!(ice_servers.len(), 1);
            return members;
        }
    }
}

#[tokio::test(start_paused = true)]
async fn calls_follow_our_voice_channel_and_signals_pass_both_ways() {
    let (mut core, mut net) = start();
    let mut s = joined(&core, &mut net).await;
    // in the roster but we're not in voice: nobody to call yet, and the calls hear nothing about it
    roster(&s, &[(5, "alice", json!(false)), (6, "bob", json!("lounge"))]);
    core.commands.send(Command::SetVoice(Some("lounge".into()))).unwrap();
    assert_eq!(next_json(&mut s).await["t"], "voice");
    // only once the roster has us there too, and only those in our channel
    roster(
        &s,
        &[
            (5, "alice", json!("lounge")),
            (6, "bob", json!("lounge")),
            (7, "cy", json!("stage")),
        ],
    );
    assert_eq!(peers(&mut core).await, vec![MemberId(6)]);

    // a friend's signal goes to the calls; theirs to a friend goes on the socket
    s.to_client
        .send(json!({"t":"signal","from":6,"data":{"reset":true}}).to_string())
        .unwrap();
    loop {
        if let CallEvent::Signal { from, data } = next_call(&mut core).await {
            assert_eq!((from, data), (MemberId(6), Signal::Reset { reset: true }));
            break;
        }
    }
    let data = Signal::Reset { reset: true };
    core.commands.send(Command::Signal { to: MemberId(6), data }).unwrap();
    let sent = next_json(&mut s).await;
    assert_eq!((sent["t"].as_str(), sent["to"].as_u64()), (Some("signal"), Some(6)));

    // leaving hangs up everyone
    core.commands.send(Command::SetVoice(None)).unwrap();
    roster(&s, &[(5, "alice", json!(false)), (6, "bob", json!("lounge"))]);
    assert_eq!(peers(&mut core).await, Vec::<MemberId>::new());
}

/// Bob's next gains.
async fn gains(core: &mut Core) -> Gains {
    loop {
        if let CallEvent::Gains(g) = next_call(core).await {
            return g[&MemberId(6)];
        }
    }
}

#[tokio::test(start_paused = true)]
async fn mute_deafen_ears_and_quality_reach_the_calls() {
    let (mut core, mut net) = start();
    let s = joined(&core, &mut net).await;
    core.commands.send(Command::SetVoice(Some("lounge".into()))).unwrap();
    roster(&s, &[(5, "alice", json!("lounge")), (6, "Bob", json!("lounge"))]);
    let unity = Gains::UNITY;
    assert_eq!(gains(&mut core).await, unity);

    // My ears, by name whatever its case
    let ears = Ears {
        volume: 0.5,
        instrument_muted: true,
        ..Ears::default()
    };
    core.commands
        .send(Command::SetEars {
            name: "bob".into(),
            ears,
        })
        .unwrap();
    assert_eq!(
        gains(&mut core).await,
        Gains {
            voice: 0.5,
            instrument: 0.0,
            share: 1.0,
        }
    );

    // their share's own volume and mute (the stage's chip) reach the calls' gains
    for (share_volume, share_muted, heard) in [(0.25, false, 0.25), (0.25, true, 0.0)] {
        let ears = Ears {
            share_volume,
            share_muted,
            ..ears
        };
        let set = Command::SetEars {
            name: "bob".into(),
            ears,
        };
        core.commands.send(set).unwrap();
        assert!((gains(&mut core).await.share - heard).abs() < f32::EPSILON);
    }

    // Deafen silences them and stops us sending
    core.commands
        .send(Command::SetMic {
            muted: false,
            deafened: true,
        })
        .unwrap();
    let mut saw = (false, false);
    while saw != (true, true) {
        match next_call(&mut core).await {
            CallEvent::Muted(true) => saw.0 = true,
            CallEvent::Gains(g) if g[&MemberId(6)].voice == 0.0 => saw.1 = true,
            _ => {}
        }
    }

    core.commands
        .send(Command::SetAudioQuality(AudioQuality::High))
        .unwrap();
    while next_call(&mut core).await != CallEvent::Quality(AudioQuality::High) {}
    core.commands.send(Command::SetMaxEverything(true)).unwrap();
    while next_call(&mut core).await != CallEvent::MaxAll(true) {}

    // per device: leaving the room keeps them
    core.commands.send(Command::Leave).unwrap();
    let vm = core.room.wait_for(|r| r.me.is_none() && r.call.max_all).await.unwrap();
    assert_eq!(vm.call.quality, AudioQuality::High);
}

#[tokio::test(start_paused = true)]
async fn rings_pass_both_ways() {
    let (mut core, mut net) = start();
    let mut s = joined(&core, &mut net).await;
    core.commands.send(Command::Ring { to: MemberId(6) }).unwrap();
    assert_eq!(next_json(&mut s).await, json!({"t":"ring","to":6}));
    s.to_client
        .send(json!({"t":"ring","from":6,"channel":"stage"}).to_string())
        .unwrap();
    loop {
        if let Event::Ring { from, channel } = core.events.recv().await.unwrap() {
            assert_eq!((from, channel.as_str()), (MemberId(6), "stage"));
            break;
        }
    }
}

#[tokio::test(start_paused = true)]
async fn file_signals_go_to_the_files_in_voice_or_not_never_the_calls() {
    let (mut core, mut net) = start();
    let s = joined(&core, &mut net).await;
    // the welcome's ICE servers, for transfers out of voice too
    let ice = core.files.recv().await.unwrap();
    assert!(matches!(ice, pf_core::FileEvent::Ice(ref v) if v.len() == 1), "{ice:?}");
    s.to_client
        .send(json!({"t":"signal","from":6,"data":{"file":{"want":"abcd1234","xfer":"x1","pings":true}}}).to_string())
        .unwrap();
    let Some(pf_core::FileEvent::Signal { from, file }) = core.files.recv().await else {
        panic!("no file signal")
    };
    assert_eq!(
        (from, file.want.as_deref(), file.xfer.as_str()),
        (MemberId(6), Some("abcd1234"), "x1")
    );
    while let Ok(e) = core.calls.try_recv() {
        assert!(
            !matches!(e, CallEvent::Signal { .. }),
            "a file signal reached the calls"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn the_platforms_call_state_reaches_the_room_vm() {
    let (mut core, mut net) = start();
    let _s = joined(&core, &mut net).await;
    core.commands
        .send(Command::CallState {
            up: vec![MemberId(6)],
            speaking: vec![MemberId(6)],
            cameras: vec![MemberId(6)],
            instruments: vec![],
            shares: vec![MemberId(6)],
        })
        .unwrap();
    let vm = core.room.wait_for(|r| r.call.up == [MemberId(6)]).await.unwrap();
    assert_eq!(
        (vm.call.speaking.len(), vm.call.cameras.len(), vm.call.shares.len()),
        (1, 1, 1)
    );
}

/// alice's roster entry with a record lock on `rec` (or none).
fn taking(s: &ServerEnd, voice: &str, rec: Option<&str>) {
    let me = json!({"id":5,"name":"alice","voice":voice,"admin":false,"rec":rec});
    let bob = json!({"id":6,"name":"bob","voice":voice,"admin":false});
    s.to_client
        .send(json!({"t":"members","members":[me, bob]}).to_string())
        .unwrap();
}

/// The next `mic` to the room: (muted, deafened).
async fn next_mic(s: &mut ServerEnd) -> (bool, bool) {
    loop {
        let m = next_json(s).await;
        if m["t"] == "mic" {
            return (m["muted"].as_bool().unwrap(), m["deafened"].as_bool().unwrap());
        }
    }
}

/// Joins a voice channel and waits for the core's `voice` to the room: it has taken the command by then. The command and
/// the room's frames are different channels the core picks between at random, so a roster sent right after would race it.
async fn set_voice(core: &Core, s: &mut ServerEnd, channel: &str) {
    core.commands.send(Command::SetVoice(Some(channel.into()))).unwrap();
    while next_json(s).await["t"] != "voice" {}
}

/// The next `voice` to the room: the channel, or null.
async fn next_voice(s: &mut ServerEnd) -> Value {
    loop {
        let m = next_json(s).await;
        if m["t"] == "voice" {
            return m["channel"].clone();
        }
    }
}

async fn next_notice(core: &mut Core) -> String {
    loop {
        if let Event::Notice(n) = core.events.recv().await.unwrap() {
            return n;
        }
    }
}

fn songs(s: &ServerEnd, ids: &[&str]) {
    let jams: Vec<Value> = ids
        .iter()
        .map(|id| json!({"id":id,"name":"Tune","by":"alice","changed":1,"bpm":120,"beats":4,"ts":1,"trackCount":0}))
        .collect();
    s.to_client.send(json!({"t":"jams","jams":jams}).to_string()).unwrap();
}

#[tokio::test(start_paused = true)]
async fn deleting_a_song_puts_you_out_of_its_jam_voice_and_says_why() {
    let (mut core, mut net) = start();
    let mut s = joined(&core, &mut net).await;
    songs(&s, &["a", "b"]);
    set_voice(&core, &mut s, "jam:a").await;
    roster(&s, &[(5, "alice", json!("jam:a"))]);
    songs(&s, &["a"]); // another song's end is nothing to us
    songs(&s, &["b"]);
    assert_eq!(next_voice(&mut s).await, Value::Null);
    assert_eq!(
        next_notice(&mut core).await,
        "The song was deleted, so you left its jam voice."
    );
    core.room.wait_for(|r| r.call.voice.is_none()).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn an_older_server_without_jam_voice_sends_you_back_after_5_s() {
    let (mut core, mut net) = start();
    let mut s = joined(&core, &mut net).await;
    songs(&s, &["a"]);
    set_voice(&core, &mut s, "lounge").await;
    roster(&s, &[(5, "alice", json!("lounge"))]);
    set_voice(&core, &mut s, "jam:a").await; // the roster never has us there
    assert_eq!(next_voice(&mut s).await, "lounge");
    assert_eq!(
        next_notice(&mut core).await,
        "This room's server doesn't have jam voice yet."
    );

    // a room that has it keeps us there; Leave jam voice goes back to where we came from, if it's still there
    set_voice(&core, &mut s, "jam:a").await;
    roster(&s, &[(5, "alice", json!("jam:a"))]);
    tokio::time::sleep(std::time::Duration::from_secs(6)).await;
    core.commands.send(Command::LeaveJamVoice).unwrap();
    assert_eq!(next_voice(&mut s).await, "lounge");
    set_voice(&core, &mut s, "jam:a").await;
    s.to_client
        .send(json!({"t":"voiceChannels","voiceChannels":["stage"]}).to_string())
        .unwrap();
    core.room.wait_for(|r| r.voice_channels == ["stage"]).await.unwrap();
    core.commands.send(Command::LeaveJamVoice).unwrap();
    assert_eq!(next_voice(&mut s).await, Value::Null);
}

#[tokio::test(start_paused = true)]
async fn asking_twice_for_jam_voice_or_to_leave_it_does_it_once() {
    let (mut core, mut net) = start();
    let mut s = joined(&core, &mut net).await;
    songs(&s, &["a"]);
    set_voice(&core, &mut s, "lounge").await;
    roster(&s, &[(5, "alice", json!("lounge"))]);
    // a double click on join: the 5 s wait for an older server still runs
    set_voice(&core, &mut s, "jam:a").await;
    core.commands.send(Command::SetVoice(Some("jam:a".into()))).unwrap();
    assert_eq!(next_voice(&mut s).await, "lounge");
    assert_eq!(
        next_notice(&mut core).await,
        "This room's server doesn't have jam voice yet."
    );
    // a double click on Leave: still in the channel we went back to
    set_voice(&core, &mut s, "jam:a").await;
    roster(&s, &[(5, "alice", json!("jam:a"))]);
    core.commands.send(Command::LeaveJamVoice).unwrap();
    core.commands.send(Command::LeaveJamVoice).unwrap();
    assert_eq!(next_voice(&mut s).await, "lounge");
    core.commands.send(Command::SetVoice(None)).unwrap();
    assert_eq!(next_voice(&mut s).await, Value::Null, "nothing in between");
    core.room.wait_for(|r| r.call.voice.is_none()).await.unwrap();
}

fn mic(core: &Core, muted: bool, deafened: bool) {
    core.commands.send(Command::SetMic { muted, deafened }).unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_take_mutes_you_in_voice_but_not_in_its_songs_jam_voice_and_your_own_unmute_stands() {
    let (mut core, mut net) = start();
    let mut s = joined(&core, &mut net).await;
    set_voice(&core, &mut s, "lounge").await;
    taking(&s, "lounge", None);
    // the room gives alice the lock: muted, and the song says so; the lock gone, unmuted
    taking(&s, "lounge", Some("s1"));
    assert_eq!(next_mic(&mut s).await, (true, false));
    core.jam.wait_for(|v| v.rec_muted).await.unwrap();
    taking(&s, "lounge", None);
    assert_eq!(next_mic(&mut s).await, (false, false));
    core.jam.wait_for(|v| !v.rec_muted).await.unwrap();

    // Unmute mid-take is yours: the take's end sends nothing (Deafen marks the next one)
    taking(&s, "lounge", Some("s1"));
    assert_eq!(next_mic(&mut s).await, (true, false));
    mic(&core, false, false);
    assert_eq!(next_mic(&mut s).await, (false, false));
    taking(&s, "lounge", None);
    mic(&core, false, true);
    assert_eq!(next_mic(&mut s).await, (false, true));

    // already muted: the take leaves it, its end too
    mic(&core, true, false);
    assert_eq!(next_mic(&mut s).await, (true, false));
    taking(&s, "lounge", Some("s1"));
    taking(&s, "lounge", None);
    mic(&core, true, true);
    assert_eq!(next_mic(&mut s).await, (true, true));

    // in the song's own jam voice the take is heard live: no mute
    mic(&core, false, false);
    assert_eq!(next_mic(&mut s).await, (false, false));
    set_voice(&core, &mut s, "jam:s1").await;
    taking(&s, "jam:s1", Some("s1"));
    taking(&s, "jam:s1", None);
    mic(&core, false, true);
    assert_eq!(next_mic(&mut s).await, (false, true));
}

/// The mixer's carried Mute, sent when you join voice mid-take: the take's end leaves you muted.
#[tokio::test(start_paused = true)]
async fn a_mute_sent_while_a_take_has_you_muted_outlasts_the_take() {
    let (mut core, mut net) = start();
    let mut s = joined(&core, &mut net).await;
    taking(&s, "lounge", Some("s1")); // out of voice: the take mutes all the same
    assert_eq!(next_mic(&mut s).await, (true, false));
    set_voice(&core, &mut s, "lounge").await;
    mic(&core, true, false);
    assert_eq!(next_mic(&mut s).await, (true, false));
    core.jam.wait_for(|v| !v.rec_muted).await.unwrap();
    taking(&s, "lounge", None);
    mic(&core, true, true);
    loop {
        let m = next_mic(&mut s).await;
        assert!(m.0, "never unmuted by the take's end");
        if m.1 {
            break;
        }
    }
}

#[tokio::test(start_paused = true)]
async fn leaving_the_songs_jam_voice_mid_take_mutes_you() {
    let (core, mut net) = start();
    let mut s = joined(&core, &mut net).await;
    set_voice(&core, &mut s, "jam:s1").await;
    taking(&s, "jam:s1", Some("s1")); // heard live here
    set_voice(&core, &mut s, "lounge").await;
    taking(&s, "lounge", Some("s1"));
    assert_eq!(next_mic(&mut s).await, (true, false));
    taking(&s, "lounge", None);
    assert_eq!(next_mic(&mut s).await, (false, false));
}

#[tokio::test(start_paused = true)]
async fn deafen_and_undeafen_during_a_take_leave_its_mute_to_end_with_it() {
    let (core, mut net) = start();
    let mut s = joined(&core, &mut net).await;
    set_voice(&core, &mut s, "lounge").await;
    taking(&s, "lounge", Some("s1"));
    assert_eq!(next_mic(&mut s).await, (true, false));
    mic(&core, true, true);
    assert_eq!(next_mic(&mut s).await, (true, true));
    mic(&core, true, false);
    assert_eq!(next_mic(&mut s).await, (true, false));
    taking(&s, "lounge", None);
    assert_eq!(next_mic(&mut s).await, (false, false));
}

/// Bob, signed in on a Mac (7) and a phone (9): which of the two is in voice, if any.
fn two_devices(s: &ServerEnd, mac: &Value, phone: &Value) {
    let members = json!([
        {"id":5,"name":"alice","voice":"lounge","admin":false},
        {"id":7,"name":"Bob","who":"a:bob","voice":mac,"admin":false},
        {"id":9,"name":"Bob","who":"a:bob","voice":phone,"admin":false}]);
    s.to_client
        .send(json!({"t":"members","members":members}).to_string())
        .unwrap();
}

/// One account is one row, but a call is with a device: the one in voice, whichever joined the room first.
#[tokio::test(start_paused = true)]
async fn calls_volume_and_mute_for_me_follow_the_device_in_voice() {
    let (mut core, mut net) = start();
    let s = joined(&core, &mut net).await;
    core.commands.send(Command::SetVoice(Some("lounge".into()))).unwrap();
    two_devices(&s, &json!(false), &json!("lounge"));
    assert_eq!(peers(&mut core).await, [MemberId(9)], "the phone is the one in voice");
    let people = core.people.borrow().clone();
    let bob = people.members.iter().find(|p| !p.is_me).unwrap();
    assert_eq!((people.members.len(), &bob.id), (2, &MemberId(7)), "still one row");
    assert_eq!(people.call_id(&bob.id), &MemberId(9));
    assert_eq!(people.caller(&MemberId(9)), Some(bob));

    // chosen on the person's row, by their name
    let ears = Ears {
        volume: 0.5,
        ..Ears::default()
    };
    let set = |ears| Command::SetEars {
        name: "Bob".into(),
        ears,
    };
    core.commands.send(set(ears)).unwrap();
    settle().await;
    let last = |core: &mut Core| {
        std::iter::from_fn(|| core.calls.try_recv().ok())
            .filter_map(|e| match e {
                CallEvent::Gains(g) => Some(g),
                _ => None,
            })
            .last()
            .unwrap()
    };
    assert_eq!(last(&mut core)[&MemberId(9)].voice, 0.5);
    core.commands.send(set(Ears { muted: true, ..ears })).unwrap();
    settle().await;
    assert_eq!(last(&mut core)[&MemberId(9)].voice, 0.0);

    // a sound played from the phone is covered by Mute for me too
    s.to_client
        .send(json!({"t":"sound","from":9,"name":"horn","url":"https://x/horn.mp3"}).to_string())
        .unwrap();
    settle().await;
    let sound = std::iter::from_fn(|| core.events.try_recv().ok()).any(|e| matches!(e, Event::Sound { .. }));
    assert!(!sound, "muted for me");

    // they go on from the Mac: called there, still muted
    core.commands.send(set(ears)).unwrap();
    settle().await;
    two_devices(&s, &json!("lounge"), &json!(false));
    assert_eq!(peers(&mut core).await, [MemberId(7)]);
    assert_eq!(core.people.borrow().call_id(&MemberId(7)), &MemberId(7));
    core.commands.send(set(Ears { muted: true, ..ears })).unwrap();
    settle().await;
    let gains = last(&mut core);
    assert_eq!((gains[&MemberId(7)].voice, gains[&MemberId(9)].voice), (0.0, 0.0));
}

async fn settle() {
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
}

/// A reconnect brings new TURN logins and may have lost signals: the calls get both facts, and nobody is hung up.
#[tokio::test(start_paused = true)]
async fn a_reconnect_gives_the_calls_new_logins_and_says_when_everyone_is_back() {
    let (mut core, mut net) = start();
    let s = joined(&core, &mut net).await;
    core.commands.send(Command::SetVoice(Some("lounge".into()))).unwrap();
    let both = [(5, "alice", json!("lounge")), (6, "bob", json!("lounge"))];
    roster(&s, &both);
    assert_eq!(peers(&mut core).await, [MemberId(6)]);
    settle().await;
    let said = |core: &mut Core| std::iter::from_fn(|| core.calls.try_recv().ok()).collect::<Vec<_>>();
    said(&mut core);

    drop(s);
    let s = net.accept().await.unwrap();
    let ice = json!([{"urls":"turn:example.org","username":"new","credential":"new"}]);
    let welcome = json!({"t":"welcome","v":2,"id":5,"resume":"s2","resumed":true,"channels":["general"],
        "topics":{},"voiceChannels":["lounge"],"history":{},"mine":[],"pics":{},"profiles":{},"board":[],
        "emoji":[],"jams":[],"iceServers":ice});
    s.to_client.send(welcome.to_string()).unwrap();
    // bob's own reconnect takes a little longer than ours
    roster(&s, &both[..1]);
    settle().await;
    let ice_servers = serde_json::from_value(ice).unwrap();
    let (me, members) = (MemberId(5), vec![MemberId(6)]);
    assert_eq!(
        said(&mut core),
        [CallEvent::Peers {
            me,
            members,
            ice_servers
        }]
    );
    roster(&s, &both);
    settle().await;
    assert_eq!(said(&mut core), [CallEvent::Back]);

    // bob alone drops and is back: what we sent them meanwhile is lost too
    roster(&s, &both[..1]);
    settle().await;
    assert_eq!(said(&mut core), []);
    roster(&s, &both);
    settle().await;
    assert_eq!(said(&mut core), [CallEvent::Back]);
}

/// Whether nothing told the calls so far hangs up on `id`.
fn held(core: &mut Core, id: u32) -> bool {
    std::iter::from_fn(|| core.calls.try_recv().ok())
        .all(|e| !matches!(e, CallEvent::Peers { members, .. } if !members.contains(&MemberId(id))))
}

/// Bob's Mac drops out of the call while their phone is only in the room: the call holds, as for anyone, until
/// they're back or go on from the phone. So too when a restart drops everyone and the phone is back first.
#[tokio::test(start_paused = true)]
async fn a_friends_other_device_in_the_room_does_not_end_a_held_call() {
    let (mut core, mut net) = start();
    let s = joined(&core, &mut net).await;
    core.commands.send(Command::SetVoice(Some("lounge".into()))).unwrap();
    two_devices(&s, &json!("lounge"), &json!(false));
    assert_eq!(peers(&mut core).await, [MemberId(7)]);
    let phone = |voice: &Value| {
        let members = json!([{"id":5,"name":"alice","voice":"lounge","admin":false},
            {"id":9,"name":"Bob","who":"a:bob","voice":voice,"admin":false}]);
        json!({"t":"members","members":members}).to_string()
    };
    s.to_client.send(phone(&json!(false))).unwrap();
    settle().await;
    assert!(held(&mut core, 7));

    let mut s = s;
    for listed in [false, true] {
        if listed {
            two_devices(&s, &json!("lounge"), &json!(false));
            settle().await;
        }
        drop(s);
        s = net.accept().await.unwrap();
        let welcome = json!({"t":"welcome","v":2,"id":5,"resume":"s2","resumed":true,"channels":["general"],
            "topics":{},"voiceChannels":["lounge"],"history":{},"mine":[],"pics":{},"profiles":{},"board":[],
            "emoji":[],"jams":[],"iceServers":[{"urls":"stun:example.org"}]});
        s.to_client.send(welcome.to_string()).unwrap();
        roster(&s, &[(5, "alice", json!("lounge"))]);
        s.to_client.send(phone(&json!(false))).unwrap();
        settle().await;
        assert!(
            held(&mut core, 7),
            "after a restart, the Mac in the last roster: {listed}"
        );
    }
    s.to_client.send(phone(&json!("lounge"))).unwrap();
    assert_eq!(peers(&mut core).await, [MemberId(9)]);
}

/// We're back from a restart and our own phone shows first, before the roster has us in voice again: still in the call.
#[tokio::test(start_paused = true)]
async fn our_other_device_back_first_does_not_end_our_call() {
    let (mut core, mut net) = start();
    let s = joined(&core, &mut net).await;
    core.commands.send(Command::SetVoice(Some("lounge".into()))).unwrap();
    let send = |s: &ServerEnd, mine: &Value, phone: bool| {
        let mut members = vec![
            json!({"id":5,"name":"alice","who":"a:al","voice":mine,"admin":false}),
            json!({"id":7,"name":"bob","who":"a:bob","voice":"lounge","admin":false}),
        ];
        if phone {
            members.push(json!({"id":9,"name":"alice","who":"a:al","voice":false,"admin":false}));
        }
        let members = json!({"t":"members","members":members});
        s.to_client.send(members.to_string()).unwrap();
    };
    send(&s, &json!("lounge"), true);
    assert_eq!(peers(&mut core).await, [MemberId(7)]);
    settle().await;
    while core.calls.try_recv().is_ok() {}

    drop(s);
    let s = net.accept().await.unwrap();
    let welcome = json!({"t":"welcome","v":2,"id":5,"resume":"s2","resumed":true,"channels":["general"],
        "topics":{},"voiceChannels":["lounge"],"history":{},"mine":[],"pics":{},"profiles":{},"board":[],
        "emoji":[],"jams":[]});
    s.to_client.send(welcome.to_string()).unwrap();
    for (mine, phone) in [(json!(false), false), (json!(false), true), (json!("lounge"), true)] {
        send(&s, &mine, phone);
        settle().await;
    }
    assert!(held(&mut core, 7));
}

/// The next signal we send; fails rather than waits for ever.
async fn next_signal(s: &mut ServerEnd) -> Value {
    let found = async {
        loop {
            let sent = next_json(s).await;
            if sent["t"] == "signal" {
                break sent;
            }
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), found)
        .await
        .unwrap() // timed out: the Watch was lost
}

/// #1589: "Watch" pressed while the room connection, ours or the sharer's, is away goes out once everyone is back.
#[tokio::test(start_paused = true)]
async fn watch_pressed_while_a_connection_is_away_goes_out_when_everyone_is_back() {
    let (mut core, mut net) = start();
    let mut s = joined(&core, &mut net).await;
    core.commands.send(Command::SetVoice(Some("lounge".into()))).unwrap();
    let both = [(5, "alice", json!("lounge")), (6, "bob", json!("lounge"))];
    roster(&s, &both);
    assert_eq!(peers(&mut core).await, vec![MemberId(6)]);
    let watch = |on| Command::Signal {
        to: MemberId(6),
        data: Signal::Watch { watch: on },
    };
    let wanted = json!({"t":"signal","to":6,"data":{"watch":true}});
    // ours is away
    drop(s);
    let mut room = core.room.clone();
    room.wait_for(|r| matches!(r.phase, Phase::Reconnecting { .. }))
        .await
        .unwrap();
    core.commands.send(watch(true)).unwrap();
    s = net.accept().await.unwrap();
    assert_eq!(next_json(&mut s).await["t"], "join");
    let welcome = json!({"t":"welcome","v":2,"id":5,"resume":"s2","resumed":true,"channels":["general"],"topics":{},
        "voiceChannels":["lounge"],"history":{},"mine":[],"pics":{},"profiles":{},"board":[],"emoji":[],"jams":[]});
    s.to_client.send(welcome.to_string()).unwrap();
    roster(&s, &both);
    assert_eq!(next_signal(&mut s).await, wanted);

    // the sharer's is away: the room drops what we say to them until they're back
    roster(&s, &both[..1]);
    core.people
        .wait_for(|p| p.members.iter().any(|m| m.ghost))
        .await
        .unwrap();
    core.commands.send(watch(true)).unwrap();
    assert_eq!(next_signal(&mut s).await, wanted, "tried at once");
    roster(&s, &both);
    assert_eq!(next_signal(&mut s).await, wanted, "and again once they're back");
}

#[tokio::test(start_paused = true)]
async fn a_channel_deleted_while_we_ask_into_it_puts_us_back_out() {
    let (mut core, mut net) = start();
    let mut s = joined(&core, &mut net).await;
    set_voice(&core, &mut s, "stage").await;
    s.to_client
        .send(json!({"t":"voiceChannels","voiceChannels":["lounge"]}).to_string())
        .unwrap();
    assert_eq!(next_voice(&mut s).await, Value::Null);
    assert_eq!(next_notice(&mut core).await, "That voice channel was deleted.");
}
