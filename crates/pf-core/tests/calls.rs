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
