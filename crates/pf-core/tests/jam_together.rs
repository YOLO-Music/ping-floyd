//! Playing together through `JamState`: the room clock, the click and the play for everyone, as the room's frames and
//! the app's events.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::float_cmp, missing_docs)]

use pf_core::jam::state::{JamCmd, JamEvent, JamState};
use pf_core::jam::together::TogetherEvent;
use pf_proto::{Member, MemberId};
use serde_json::{Value, json};

fn roster(jam: &mut JamState, voice: &Value, now: u64) -> pf_core::jam::state::Effects {
    let m = |id: u32, name: &str, v: &Value| -> Member {
        serde_json::from_value(json!({ "id": id, "name": name, "voice": v, "admin": false })).unwrap()
    };
    jam.roster(&[m(1, "ann", voice), m(2, "bob", voice)], now)
}

fn together(fx: &pf_core::jam::state::Effects) -> Vec<TogetherEvent> {
    fx.events
        .iter()
        .filter_map(|e| match e {
            JamEvent::Together(t) => Some(t.clone()),
            _ => None,
        })
        .collect()
}

/// In the room as ann (id 1) with the clock synced to a server 500 ms ahead.
fn synced() -> JamState {
    let mut jam = JamState::default();
    let fx = jam.welcome(MemberId(1), "ann", "ws://room", Vec::new(), 1_000);
    assert_eq!(
        fx.send[0],
        json!({ "t": "time", "c": 1000 }),
        "a round starts at the welcome"
    );
    let mut sent = fx.send[0].clone();
    for _ in 0..8 {
        let c = sent["c"].as_u64().unwrap();
        let fx = jam.frame(&json!({ "t": "time", "c": c, "s": c + 502 }).to_string(), c + 4);
        match fx.send.first() {
            Some(next) => sent = next.clone(),
            None => break,
        }
    }
    assert_eq!(jam.vm().together.sync_ms, Some(2), "Clock in sync ±2 ms");
    jam
}

#[test]
fn the_click_goes_out_400_ms_ahead_on_the_room_clock_and_plays_on_the_engines_grid() {
    let mut jam = synced();
    let fx = jam.command(
        JamCmd::Click {
            bpm: Some(120.0),
            beats: Some(4),
        },
        5_000,
    );
    assert!(fx.send.is_empty(), "not in voice");
    assert!(jam.vm().together.note.as_deref().unwrap().contains("voice channel"));
    roster(&mut jam, &json!("lounge"), 5_000);
    let fx = jam.command(
        JamCmd::Click {
            bpm: Some(120.0),
            beats: Some(4),
        },
        5_000,
    );
    // room time = local + 500 (the server runs 500 ahead; the quickest trip had 4 ms, so the offset reads 500)
    assert_eq!(
        fx.send,
        vec![json!({ "t": "click", "bpm": 120.0, "beats": 4, "at": 5_900 })]
    );
    // the room relays it to everyone, us too
    let fx = jam.frame(
        &json!({ "t": "click", "id": 1, "bpm": 120, "beats": 4, "at": 5_900 }).to_string(),
        5_050,
    );
    let [TogetherEvent::Click(Some(g))] = together(&fx)[..] else {
        panic!("the grid for the engine")
    };
    assert_eq!((g.at, g.bpm, g.beats), (5_400.0, 120.0, 4), "in this computer's clock");
    assert!(jam.vm().together.click.as_ref().unwrap().mine);
    let fx = jam.frame(&json!({ "t": "click" }).to_string(), 6_000);
    assert_eq!(together(&fx), vec![TogetherEvent::Click(None)]);
}

#[test]
fn a_play_for_everyone_is_joined_and_stops_the_click_grid_and_ends_when_it_stops() {
    let mut jam = synced();
    roster(&mut jam, &json!("lounge"), 2_000);
    jam.frame(
        &json!({ "t": "click", "id": 2, "bpm": 100, "beats": 4, "at": 3_000 }).to_string(),
        2_100,
    );
    let fx = jam.frame(
        &json!({ "t": "play", "id": 2, "song": "s1", "from": 96000, "at": 8_000, "loop": { "from": 2, "to": 4 } })
            .to_string(),
        7_000,
    );
    assert_eq!(
        together(&fx),
        vec![TogetherEvent::Played {
            song: "s1".into(),
            by: "bob".into(),
            mine: false
        }]
    );
    // a click can't start while it plays, but the running one may be changed (it follows the song)
    let fx = jam.command(
        JamCmd::Click {
            bpm: Some(90.0),
            beats: Some(4),
        },
        7_000,
    );
    assert_eq!(fx.send.len(), 1);
    let fx = jam.command(JamCmd::JoinPlay, 7_000);
    let ev = together(&fx);
    assert!(matches!(&ev[0], TogetherEvent::Start { song, from, at, late_ms, loop_ }
        if song == "s1" && *from == 96_000.0 && *at == 7_500.0 && *late_ms == 0.0 && *loop_ == Some((1.0, 3.0))));
    assert_eq!(
        ev[1],
        TogetherEvent::Click(None),
        "one metronome: no group beats while it plays"
    );
    assert!(jam.vm().together.play.as_ref().unwrap().joined);
    let fx = jam.frame(&json!({ "t": "play" }).to_string(), 20_000);
    let ev = together(&fx);
    assert_eq!(ev[0], TogetherEvent::Stopped);
    assert!(
        matches!(ev[1], TogetherEvent::Click(Some(_))),
        "the click's grid comes back"
    );
}

#[test]
fn leaving_voice_ends_what_was_joined_and_the_click() {
    let mut jam = synced();
    roster(&mut jam, &json!("lounge"), 2_000);
    jam.frame(
        &json!({ "t": "click", "id": 2, "bpm": 100, "beats": 4, "at": 3_000 }).to_string(),
        2_100,
    );
    jam.frame(
        &json!({ "t": "play", "id": 2, "song": "s1", "from": 0, "at": 8_000 }).to_string(),
        7_000,
    );
    jam.command(JamCmd::JoinPlay, 7_000);
    let fx = roster(&mut jam, &json!(false), 9_000);
    let ev = together(&fx);
    assert!(ev.contains(&TogetherEvent::Click(None)) && ev.contains(&TogetherEvent::Stopped));
    assert!(jam.vm().together.click.is_none() && jam.vm().together.play.is_none());
}

/// #1171 (two copies by hand): the room hands over a channel's running click and a jam voice's play before the roster
/// that shows us there; asked into voice, they are ours, not dropped as another channel's. Moving on ends them.
#[test]
fn what_the_room_hands_over_on_joining_voice_is_kept() {
    let mut jam = synced();
    jam.voice_asked(Some("jam:s1".into()), 2_000);
    let fx = jam.frame(
        &json!({ "t": "click", "id": 2, "bpm": 100, "beats": 4, "at": 3_000 }).to_string(),
        2_010,
    );
    assert!(matches!(together(&fx)[..], [TogetherEvent::Click(Some(_))]));
    let fx = jam.frame(
        &json!({ "t": "play", "id": 2, "song": "s1", "from": 0, "at": 1_000 }).to_string(),
        2_010,
    );
    assert!(matches!(together(&fx)[..], [TogetherEvent::Played { .. }]));
    let fx = roster(&mut jam, &json!("jam:s1"), 2_020);
    assert!(together(&fx).is_empty(), "the roster that shows us there keeps them");
    assert!(jam.vm().together.click.is_some() && jam.vm().together.play.is_some());
    // into another channel: the old one's end at once, before the room's answer
    let fx = jam.voice_asked(Some("lounge".into()), 3_000);
    assert_eq!(together(&fx), vec![TogetherEvent::Click(None), TogetherEvent::Gone]);
    assert!(jam.vm().together.click.is_none() && jam.vm().together.play.is_none());
}

#[test]
fn a_play_for_everyone_asks_the_room_500_ms_ahead() {
    let mut jam = synced();
    roster(&mut jam, &json!("lounge"), 2_000);
    jam.command(JamCmd::Open("s1".into()), 2_000);
    let fx = jam.command(
        JamCmd::PlayEveryone {
            from: 48_000.4,
            loop_: None,
        },
        10_000,
    );
    let play = fx.send.iter().find(|m| m["t"] == "play").expect("a play");
    assert_eq!(
        *play,
        json!({ "t": "play", "song": "s1", "from": 48_000, "at": 11_000 })
    );
}

/// In the room as member `id` on a computer whose clock reads the room's plus `skew` ms (trips of 6 ms: 3 each way).
fn skewed(id: u32, skew: i64) -> JamState {
    let local = |room: i64| u64::try_from(room + skew).unwrap();
    let mut jam = JamState::default();
    let fx = jam.welcome(MemberId(id), "x", "ws://room", Vec::new(), local(10_000));
    let mut sent = fx.send[0].clone();
    for _ in 0..8 {
        let c = sent["c"].as_u64().unwrap();
        let s = i64::try_from(c).unwrap() - skew + 3; // the room's clock when it answers
        let fx = jam.frame(&json!({ "t": "time", "c": c, "s": s }).to_string(), c + 6);
        match fx.send.first() {
            Some(next) => sent = next.clone(),
            None => break,
        }
    }
    jam
}

#[test]
fn two_computers_with_different_clocks_beat_on_the_same_room_time() {
    let (a_skew, b_skew) = (-700_i64, 1_300_i64);
    let (mut a, mut b) = (skewed(1, a_skew), skewed(2, b_skew));
    roster(&mut a, &json!("lounge"), u64::try_from(20_000 + a_skew).unwrap());
    roster(&mut b, &json!("lounge"), u64::try_from(20_000 + b_skew).unwrap());
    // A starts a click at room time 20_000
    let fx = a.command(
        JamCmd::Click {
            bpm: Some(120.0),
            beats: Some(4),
        },
        u64::try_from(20_000 + a_skew).unwrap(),
    );
    let msg = fx.send[0].clone();
    let relayed =
        json!({ "t": "click", "id": 1, "bpm": msg["bpm"], "beats": msg["beats"], "at": msg["at"] }).to_string();
    let grid = |jam: &mut JamState, skew: i64| {
        let fx = jam.frame(&relayed, u64::try_from(20_100 + skew).unwrap());
        let [TogetherEvent::Click(Some(g))] = together(&fx)[..] else {
            panic!("a grid")
        };
        g.at - skew as f64 // back onto the room's time
    };
    let (ra, rb) = (grid(&mut a, a_skew), grid(&mut b, b_skew));
    assert!((ra - 20_400.0).abs() <= 1.0, "A's beat 0 is the room's {ra}");
    assert!(
        (ra - rb).abs() <= 1.0,
        "A {ra} and B {rb} within a millisecond of each other by room time"
    );
}

#[test]
fn the_click_is_silent_while_deafened_and_comes_back() {
    let mut jam = synced();
    roster(&mut jam, &json!("lounge"), 2_000);
    jam.frame(
        &json!({ "t": "click", "id": 2, "bpm": 100, "beats": 4, "at": 3_000 }).to_string(),
        2_100,
    );
    let fx = jam.command(JamCmd::Deafened(true), 2_200);
    assert_eq!(together(&fx), vec![TogetherEvent::Click(None)]);
    let fx = jam.command(JamCmd::Deafened(false), 2_300);
    assert!(matches!(together(&fx)[..], [TogetherEvent::Click(Some(_))]));
    // a click that starts while deafened stays silent too
    jam.command(JamCmd::Deafened(true), 2_400);
    let fx = jam.frame(
        &json!({ "t": "click", "id": 2, "bpm": 90, "beats": 3, "at": 9_000 }).to_string(),
        2_500,
    );
    assert_eq!(together(&fx), vec![TogetherEvent::Click(None)]);
}

#[test]
fn our_click_in_a_songs_jam_voice_follows_the_songs_tempo() {
    let mut jam = synced();
    roster(&mut jam, &json!("jam:s1"), 2_000);
    jam.command(JamCmd::Open("s1".into()), 2_000);
    let song = |bpm: u32| json!({ "id": "s1", "name": "Tune", "bpm": bpm, "beats": 4, "by": "ann", "ts": 1, "changed": bpm, "next": 10, "tracks": [] });
    jam.frame(&json!({ "t": "jamSong", "song": song(120) }).to_string(), 2_100);
    let fx = jam.command(JamCmd::Click { bpm: None, beats: None }, 2_200);
    assert_eq!(fx.send[0]["bpm"], 120.0, "the song's tempo");
    jam.frame(
        &json!({ "t": "click", "id": 1, "bpm": 120, "beats": 4, "at": 3_000 }).to_string(),
        2_300,
    );
    let fx = jam.frame(&json!({ "t": "jamSong", "song": song(90) }).to_string(), 2_400);
    let click = fx
        .send
        .iter()
        .find(|m| m["t"] == "click")
        .expect("the starter sends it again");
    assert_eq!((click["bpm"].as_f64(), click["beats"].as_u64()), (Some(90.0), Some(4)));
    // someone else's click is theirs to send
    jam.frame(
        &json!({ "t": "click", "id": 2, "bpm": 90, "beats": 4, "at": 8_000 }).to_string(),
        2_500,
    );
    let fx = jam.frame(&json!({ "t": "jamSong", "song": song(100) }).to_string(), 2_600);
    assert!(fx.send.iter().all(|m| m["t"] != "click"));
}

fn played(jam: &mut JamState, song: &str, at: u64) -> pf_core::jam::state::Effects {
    jam.frame(
        &json!({ "t": "play", "id": 2, "song": song, "from": 0, "at": at + 500 }).to_string(),
        at,
    )
}

/// #1409's review: being joined to one play says nothing about the next.
#[test]
fn a_new_play_is_not_joined_because_the_last_one_was() {
    let mut jam = synced();
    roster(&mut jam, &json!("lounge"), 2_000);
    played(&mut jam, "s1", 3_000);
    jam.command(JamCmd::JoinPlay, 3_000);
    for (song, at) in [("s1", 5_000), ("s2", 7_000)] {
        let ev = together(&played(&mut jam, song, at));
        assert_eq!(
            ev.first(),
            Some(&if at == 5_000 {
                TogetherEvent::Replaced
            } else {
                TogetherEvent::Gone
            })
        );
        assert!(!jam.vm().together.play.as_ref().unwrap().joined);
    }
    // its end stops nothing of ours, and takes its Join offer with it
    let ev = together(&jam.frame(&json!({ "t": "play" }).to_string(), 9_000));
    assert_eq!(ev.first(), Some(&TogetherEvent::Gone));
    assert!(!ev.contains(&TogetherEvent::Stopped));
}
