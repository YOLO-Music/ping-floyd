use std::path::Path;

use serde_json::json;

use super::*;
use crate::jam::engine::TakeFile;
use crate::jam::pass::passes_of;
use crate::jam::take::placement;

const BAR: f64 = 96_000.0; // 120 BPM, 4/4

fn t(id: u32) -> Value {
    json!(id)
}

#[test]
fn routing_a_strip_onto_a_track_one_strip_per_track() {
    let a = Arms::default();
    let r = Arms {
        routes: a.route(Some("g1"), Some(&t(1))),
        armed: vec![],
    };
    let r = Arms {
        routes: r.route(Some("mic"), Some(&t(2))),
        armed: vec![],
    };
    assert_eq!(r.routes, [("g1".into(), t(1)), ("mic".into(), t(2))]);
    assert_eq!(
        r.route(Some("g1"), Some(&t(3))),
        [("mic".into(), t(2)), ("g1".into(), t(3))],
        "a strip moves"
    );
    assert_eq!(
        r.route(Some("g2"), Some(&t(1))),
        [("mic".into(), t(2)), ("g2".into(), t(1))],
        "g1 loses its track"
    );
    assert_eq!(r.route(Some("mic"), None), [("g1".into(), t(1))], "off");
    assert_eq!(
        r.route(Some("g1"), Some(&json!(1.0))).len(),
        2,
        "1 and 1.0 are one track id, as in JavaScript"
    );
}

#[test]
fn arms_record_the_armed_tracks_else_the_default_onto_a_new_track() {
    let strips = ["g1", "mic", "g2"];
    let tracks = [t(1), t(2), t(3)];
    let mut a = Arms::default().set_input(Some("g1"), Some(&t(1)), false);
    assert_eq!(
        a.plan(&strips, &tracks, Some("g1")),
        [("g1".into(), None)],
        "nothing armed: a new track"
    );
    a = a
        .set_input(Some("g1"), Some(&t(1)), true)
        .set_input(Some("mic"), Some(&t(2)), true);
    assert_eq!(
        a.plan(&strips, &tracks, Some("g1")),
        [("g1".into(), Some(t(1))), ("mic".into(), Some(t(2)))],
        "two armed tracks: both in one take"
    );
    a = a.set_input(Some("mic"), Some(&t(1)), true);
    assert_eq!(a.armed, [t(1)], "the track the strip left has no Input: disarmed");
    assert_eq!(a.plan(&strips, &tracks, Some("g1")), [("mic".into(), Some(t(1)))]);
    a = a.set_input(None, Some(&t(1)), true);
    assert!(a.routes.is_empty() && a.armed.is_empty(), "No input: off, and disarmed");
    a = a
        .set_input(Some("g2"), Some(&t(3)), true)
        .set_input(Some("g1"), Some(&t(2)), true);
    assert_eq!(
        a.plan(&["g1"], &tracks, Some("g1")),
        [("g1".into(), Some(t(2)))],
        "a strip that can't record"
    );
    assert_eq!(
        a.plan(&strips, &[t(2)], Some("g1")),
        [("g1".into(), Some(t(2)))],
        "a deleted track"
    );
    assert_eq!(Arms::default().plan(&[], &tracks, None).len(), 0);
}

fn transport() -> Transport {
    Transport {
        playhead: 150_000.0,
        playing: false,
        bpm: 120.0,
        beats: 4.0,
        cycle: None,
        punch: None,
        snap: true,
        count_in: 0,
    }
}

#[test]
fn a_take_starts_on_a_bar_and_a_punch_counts_in_from_its_pre_roll() {
    let s = start_of(&transport());
    assert_eq!(
        (s.from, s.at, s.count_in, s.stop_first),
        (BAR, BAR, 0, false),
        "Snap: the playhead's bar"
    );
    let s = start_of(&Transport {
        snap: false,
        ..transport()
    });
    assert_eq!((s.from, s.at), (150_000.0, 150_000.0));
    let cycle = Some(Span {
        start: 2.0 * BAR,
        end: 4.0 * BAR,
    });
    assert_eq!(
        start_of(&Transport { cycle, ..transport() }).from,
        2.0 * BAR,
        "the cycle's start"
    );
    let s = start_of(&Transport {
        playing: true,
        playhead: 150_321.4,
        ..transport()
    });
    assert_eq!((s.at, s.stop_first), (150_321.0, false), "playing on: where it is");
    let punch = Some(Span {
        start: BAR,
        end: 2.0 * BAR,
    });
    let s = start_of(&Transport {
        punch,
        cycle,
        playing: true,
        ..transport()
    });
    assert_eq!(
        (s.from, s.at, s.count_in, s.stop_first),
        (BAR, BAR, 1, true),
        "a bar of pre-roll at least"
    );
    assert_eq!(
        start_of(&Transport {
            punch,
            count_in: 2,
            ..transport()
        })
        .count_in,
        2
    );
}

#[test]
fn a_punch_stops_itself_past_its_out_unless_a_cycle_runs_over_it() {
    let p = Span {
        start: BAR,
        end: 2.0 * BAR,
    };
    assert_eq!(
        punch_stop(p, None, &[480.0, -100.0], &[64.0, 128.0]),
        Some(2.0 * BAR + 24_000.0 + 480.0 + 128.0)
    );
    assert_eq!(
        punch_stop(p, None, &[-480.0], &[]),
        Some(2.0 * BAR + 24_000.0),
        "a negative offset adds nothing"
    );
    assert_eq!(
        punch_stop(
            p,
            Some(Span {
                start: 0.0,
                end: 4.0 * BAR
            }),
            &[],
            &[]
        ),
        None
    );
    assert_eq!(
        punch_stop(
            p,
            Some(Span {
                start: 2.0 * BAR,
                end: 3.0 * BAR
            }),
            &[],
            &[]
        ),
        Some(2.0 * BAR + 24_000.0),
        "a cycle after it"
    );
    assert_eq!(offset_samples(2.4), 115.0);
}

fn lock(name: &str, tracks: Option<Vec<Value>>, mine: bool) -> LockVm {
    LockVm {
        name: name.into(),
        tracks,
        mine,
    }
}

#[test]
fn the_room_would_refuse_and_friends_locks_say_so_first() {
    let full = json!({ "tracks": (0..16).map(|i| json!({ "id": i, "clips": [] })).collect::<Vec<_>>() });
    assert_eq!(
        refusal(&full, &[("g".into(), None)]).as_deref(),
        Some("A song holds 16 tracks. Delete one first.")
    );
    assert_eq!(
        refusal(&full, &[("g".into(), Some(t(3)))]),
        None,
        "onto a track: no new one"
    );
    let clips = json!({ "tracks": [{ "id": 1, "clips": vec![json!({}); 128] }] });
    assert_eq!(
        refusal(&clips, &[("g".into(), Some(t(1)))]).as_deref(),
        Some("A song holds 128 takes. Delete some first.")
    );
    let plan = [("g".to_owned(), Some(t(2))), ("m".to_owned(), None)];
    let locks = [lock("me", None, true), lock("bob", Some(vec![t(1)]), false)];
    assert!(
        blocked_by(&locks, &plan).is_none(),
        "bob holds another track; my own lock never blocks"
    );
    let locks = [lock("bob", Some(vec![json!(2.0)]), false)];
    assert_eq!(
        why_not(&plan, &locks),
        "bob is recording on a track you armed: disarm it to record onto a new track"
    );
    assert_eq!(
        why_not(&plan, &[lock("old", None, false)]),
        "old is recording in this song"
    );
    assert_eq!(why_not(&[], &[]), "Its Low latency input isn't open yet");
}

fn strip(key: &str, low_latency: bool) -> Strip {
    Strip {
        key: key.into(),
        low_latency,
        dry: false,
        offset: 0.0,
        latency: 0.0,
    }
}

fn ids() -> impl FnMut() -> String {
    let mut n = 0;
    move || {
        n += 1;
        format!("take-{n}")
    }
}

#[test]
#[allow(
    clippy::too_many_lines,
    clippy::many_single_char_names,
    reason = "one take, Record to landing"
)]
fn a_take_locks_arms_records_and_lands_each_strip_on_its_track() {
    let dir = Path::new("jam");
    let json = json!({ "id": "s1", "tracks": [{ "id": 1, "clips": [] }] });
    let song = |locks| Song {
        id: "s1",
        json: &json,
        room: "r",
        locks,
        dir: Some(dir),
    };
    let mut r = Recorder::default();
    let mut new_id = ids();
    let plan = vec![
        (strip("g", true), Some(t(1))),
        (
            Strip {
                dry: true,
                ..strip("mic", false)
            },
            None,
        ),
    ];
    let out = r.record(song(&[]), plan, 1000);
    assert_eq!(
        out.jam,
        [JamCmd::Lock {
            tracks: vec![t(1)],
            takes: 2
        }]
    );
    assert_eq!((r.phase(), r.take()), (Phase::Locking, Some(1)));
    let cycle = Some(Span { start: 0.0, end: BAR });
    let tr = Transport {
        cycle,
        count_in: 1,
        ..transport()
    };
    assert_eq!(
        r.update(song(&[]), &tr, false, 2000, &mut new_id),
        Out::default(),
        "waiting"
    );
    let mine = [lock("me", Some(vec![t(1)]), true)];
    let out = r.update(song(&mine), &tr, false, 2500, &mut new_id);
    assert_eq!(r.phase(), Phase::Recording);
    let JamCmd::TakeArmed(a) = &out.jam[0] else {
        panic!("{:?}", out.jam)
    };
    assert_eq!(
        (a.id.as_str(), &a.track, a.start, a.ext.as_str(), &a.dry),
        ("take-1", &t(1), 0, "flac", &None)
    );
    let JamCmd::TakeArmed(b) = &out.jam[1] else { panic!() };
    assert_eq!(
        (&b.track, b.ext.as_str(), b.dry.as_deref()),
        (&Value::Null, "wav", Some("take-2")),
        "a new track, WAV"
    );
    let EngineCmd::Arm { takes, .. } = &out.engine[3] else {
        panic!("{:?}", out.engine)
    };
    assert_eq!(takes[0].path, dir.join("takes").join("take-1.flac").to_string_lossy());
    assert_eq!(
        takes[1].dry_path.as_deref(),
        Some(&*dir.join("dry").join("take-2.wav").to_string_lossy())
    );
    assert_eq!(
        out.engine[..3],
        [EngineCmd::Seek(0.0), EngineCmd::CountIn(1), EngineCmd::Punch(None)],
        "from the cycle's start, counting in"
    );
    assert_eq!(out.engine[4], EngineCmd::Record { on: true });
    // stopped: the engine closes the files; both strips recorded from the same sample, the mic's path 30 ms longer
    assert_eq!(r.stop().engine, [EngineCmd::Stop]);
    assert_eq!(r.phase(), Phase::Stopping);
    let file = |key: &str, latency: f64| TakeFile {
        strip: key.into(),
        path: String::new(),
        latency,
        passes: passes_of(0.0, 3.5 * BAR, latency, cycle, BAR),
        dropped: 0,
        underruns: 0,
    };
    let (g, m) = (file("g", 256.0), file("mic", 1696.0));
    assert_eq!(g.passes.len(), m.passes.len());
    for (a, b) in g.passes.iter().zip(&m.passes) {
        assert_eq!(
            a.start - a.at + g.latency,
            b.start - b.at + m.latency,
            "start − in + latency: one sample"
        );
    }
    let out = r.engine(&EngineEvent::TakeDone {
        takes: vec![g.clone(), m],
    });
    assert_eq!(out.jam.len(), 3);
    assert_eq!(
        out.jam[0],
        JamCmd::TakeDone {
            id: "take-1".into(),
            passes: g.passes.clone()
        }
    );
    assert_eq!(out.jam[2], JamCmd::Unlock);
    assert_eq!((r.phase(), r.take()), (Phase::Idle, None));
    // the loop take lands as a lane per pass, the last of the longest playing
    let landed = placement(&Sidecar {
        passes: g.passes,
        ..a.clone()
    });
    assert_eq!(
        landed.lanes.as_ref().map(Vec::len),
        Some(4),
        "2.5 bars past the count-in: 3 passes and a half"
    );
    assert_eq!(landed.lane, Some(2));
}

#[test]
fn a_punched_take_stops_first_and_tells_the_engine_where_to_stop() {
    let json = json!({ "id": "s1", "tracks": [] });
    let mine = [lock("me", Some(vec![]), true)];
    let song = Song {
        id: "s1",
        json: &json,
        room: "r",
        locks: &mine,
        dir: Some(Path::new("jam")),
    };
    let mut r = Recorder::default();
    r.record(
        song,
        vec![(
            Strip {
                offset: 100.0,
                latency: 64.0,
                ..strip("g", true)
            },
            None,
        )],
        0,
    );
    let punch = Some(Span {
        start: BAR,
        end: 2.0 * BAR,
    });
    let out = r.update(
        song,
        &Transport {
            punch,
            playing: true,
            ..transport()
        },
        false,
        10,
        &mut ids(),
    );
    assert_eq!(
        out.engine[..4],
        [
            EngineCmd::Stop,
            EngineCmd::Seek(BAR),
            EngineCmd::CountIn(1),
            EngineCmd::Punch(Some((BAR, 2.0 * BAR + 24_000.0 + 100.0 + 64.0)))
        ]
    );
    let JamCmd::TakeArmed(s) = &out.jam[0] else { panic!() };
    assert_eq!((s.start, s.punch), (96_000, punch));
    assert!(matches!(out.engine[4], EngineCmd::Arm { adjust: 100.0, .. }));
}

#[test]
fn no_lock_gives_up_and_cancel_unlocks() {
    let json = json!({ "id": "s1", "tracks": [] });
    let song = Song {
        id: "s1",
        json: &json,
        room: "r",
        locks: &[],
        dir: Some(Path::new("jam")),
    };
    let mut r = Recorder::default();
    let plan = || vec![(strip("g", true), None)];
    r.record(song, plan(), 0);
    let out = r.update(song, &transport(), false, LOCK_WAIT, &mut ids());
    assert_eq!(out.jam, [JamCmd::Unlock]);
    assert_eq!(
        out.status.as_deref(),
        Some("Couldn't start recording: the room server didn't answer.")
    );
    r.record(song, plan(), 0);
    assert_eq!(
        r.record(song, plan(), 1).jam,
        [JamCmd::Unlock],
        "Record again while locking: Cancel"
    );
    r.record(song, plan(), 0);
    assert_eq!(
        r.update(song, &transport(), true, 1, &mut ids()).jam,
        [JamCmd::Unlock],
        "refused"
    );
    assert_eq!(r.phase(), Phase::Idle);
    let theirs = [lock("bob", None, false)];
    assert_eq!(
        r.record(Song { locks: &theirs, ..song }, plan(), 0),
        Out::default(),
        "blocked: nothing"
    );
    assert_eq!(
        r.record(Song { dir: None, ..song }, plan(), 0),
        Out::default(),
        "the web records nothing"
    );
    // the engine went down mid-take: unlocked, the files kept as crashed takes
    r.record(song, plan(), 0);
    let mine = [lock("me", None, true)];
    r.update(Song { locks: &mine, ..song }, &transport(), false, 1, &mut ids());
    let out = r.engine(&EngineEvent::Faulted("gone".into()));
    assert_eq!(out.jam, [JamCmd::Unlock]);
    assert!(out.status.is_some_and(|s| s.contains("kept on this computer")));
}

#[test]
fn a_take_mutes_you_in_voice_once_and_unmutes_only_what_it_muted() {
    let mut m = RecMute::default();
    assert_eq!(m.apply(Some(1), false, false), Some(true));
    assert!(m.by_take());
    assert_eq!(m.apply(Some(1), false, false), None, "Unmute meanwhile stands");
    assert_eq!(m.apply(None, false, false), Some(false));
    assert_eq!(m.apply(Some(2), false, true), None, "already muted: stays yours");
    assert_eq!(m.apply(None, false, true), None);
    assert_eq!(
        m.apply(Some(3), true, false),
        None,
        "the song's jam voice hears takes live"
    );
}

#[test]
fn a_take_over_a_clip_joins_its_folder_until_its_full() {
    let song = json!({ "tracks": [{ "id": 1, "clips": [
        { "id": 10, "start": 0, "length": BAR },
        { "id": 11, "start": BAR, "length": 2.0 * BAR, "lanes": vec![json!({}); 30] },
    ] }] });
    let p = |start: f64, length: f64| Pass { start, at: 0.0, length };
    assert_eq!(
        over_take(&song, &t(1), &[p(0.0, BAR * 1.2)]),
        Some(json!(10)),
        "most overlap"
    );
    assert_eq!(over_take(&song, &t(1), &[p(BAR, BAR)]), Some(json!(11)));
    assert_eq!(
        over_take(&song, &t(1), &[p(BAR, BAR), p(BAR, BAR), p(BAR, BAR)]),
        None,
        "a full folder"
    );
    assert_eq!(over_take(&song, &t(1), &[p(5.0 * BAR, BAR)]), None, "over nothing");
    assert_eq!(over_take(&song, &t(2), &[p(0.0, BAR)]), None, "no such track");
}
