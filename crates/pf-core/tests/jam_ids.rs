//! Edits on what another waiting edit makes (#1448): its id is a guess until the room answers, and a friend's take may get
//! that number first. The room here plays the real rules.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::collections::VecDeque;

use pf_core::jam::rules::{Caps, Me, Opts, error_of, jam_change};
use pf_core::jam::state::{Effects, JamCmd, JamEvent, JamState};
use pf_proto::MemberId;
use serde_json::{Value, json};

struct Room {
    jam: JamState,
    song: Value,
    now: u64,
    /// Frames of mine on their way to the room.
    wire: VecDeque<Value>,
    events: Vec<JamEvent>,
}

fn who(name: &str) -> Me {
    Me {
        id: json!(name),
        name: name.into(),
        admin: true,
        by_key: None,
        by_keys: Vec::new(),
        mine: None,
    }
}

impl Room {
    fn new() -> Self {
        let song = json!({
            "id": "s1", "name": "Tune", "bpm": 120, "beats": 4, "by": "ann", "ts": 1, "changed": 1, "next": 10,
            "tracks": [
                { "id": 1, "name": "Gtr", "by": "ann", "clips": [
                    { "id": 2, "blob": "b1", "ext": "flac", "by": "ann", "size": 9, "ts": 1, "start": 0, "in": 0, "length": 96_000 },
                    { "id": 3, "blob": "b2", "ext": "flac", "by": "ann", "size": 9, "ts": 1, "start": 96_000, "in": 0, "length": 48_000 },
                ] },
                { "id": 4, "name": "Keys", "by": "ann", "sound": { "kind": "keys" }, "clips": [] },
            ],
        });
        let mut r = Self {
            jam: JamState::default(),
            song,
            now: 0,
            wire: VecDeque::new(),
            events: Vec::new(),
        };
        r.join();
        r.cmd(JamCmd::Open("s1".into()));
        r.say(None);
        // the room answers with `req` from here on
        r.cmd(mv(2, 0));
        r.answer();
        r
    }

    fn join(&mut self) {
        let fx = self.jam.welcome(MemberId(1), "ann", "ws://room", Vec::new(), self.now);
        self.take(fx);
    }

    fn take(&mut self, fx: Effects) {
        self.wire
            .extend(fx.send.into_iter().filter(|f| f["t"] == "jam" && f["do"] != "open"));
        self.events.extend(fx.events);
    }

    fn cmd(&mut self, c: JamCmd) {
        self.now += 1_000;
        let fx = self.jam.command(c, self.now);
        self.take(fx);
    }

    /// The room's song as it is, answering `req` of mine.
    fn say(&mut self, req: Option<&Value>) {
        self.now += 1_000;
        let mut song = self.song.clone();
        let mine: Vec<Value> = (tracks(&song).iter().flat_map(|t| t["clips"].as_array().unwrap()))
            .chain(tracks(&song))
            .filter(|c| c["by"] == "ann")
            .map(|c| c["id"].clone())
            .collect();
        song["mine"] = mine.into();
        let mut f = json!({ "t": "jamSong", "song": song, "from": if req.is_some() { 1 } else { 2 } });
        if let Some(r) = req {
            f["req"] = r.clone();
        }
        let fx = self.jam.frame(&f.to_string(), self.now);
        self.take(fx);
    }

    fn change(&mut self, msg: &Value, by: &str) -> Result<(), String> {
        let mut msg = msg.clone();
        msg["song"] = json!("s1");
        let o = Opts {
            now: 5.0,
            locks: Vec::new(),
            caps: Caps::default(),
            uuid: String::new(),
        };
        let r = jam_change(std::slice::from_ref(&self.song), &msg, &who(by), &o);
        if let Some(e) = error_of(&r) {
            return Err(e.to_owned());
        }
        self.song = r["song"].clone();
        Ok(())
    }

    /// The room takes my oldest frame on the wire and answers it.
    fn answer(&mut self) {
        let f = self.wire.pop_front().unwrap();
        match self.change(&f, "ann") {
            Ok(()) => self.say(Some(&f["req"])),
            Err(e) => self.refuse_with(&f, &e),
        }
    }

    fn refuse_with(&mut self, f: &Value, words: &str) {
        let n = json!({ "t": "notice", "req": f["req"], "text": words });
        let fx = self.jam.frame(&n.to_string(), self.now);
        self.take(fx);
    }

    fn refuse(&mut self) {
        let f = self.wire.pop_front().unwrap();
        self.refuse_with(&f, "bob is recording: wait for the take.");
    }

    /// Bob's take lands on track 1 at `start`.
    fn bob(&mut self, start: u64) {
        let id = self.song["next"].as_u64().unwrap();
        let take = json!({ "id": id, "blob": format!("bob{id}"), "ext": "flac", "by": "bob", "size": 9, "ts": 2,
            "start": start, "in": 0, "length": 4_800 });
        self.song["tracks"][0]["clips"].as_array_mut().unwrap().push(take);
        self.song["next"] = json!(id + 1);
        self.say(None);
    }

    fn settle(&mut self) {
        while !self.wire.is_empty() {
            self.answer();
        }
    }

    fn shown(&self) -> Value {
        (**self.jam.vm().open.as_ref().unwrap().song.as_ref().unwrap()).clone()
    }

    fn pending(&self) -> usize {
        self.jam.vm().open.as_ref().unwrap().pending
    }

    /// (id, by, start) of track 1's regions in the room.
    fn regions(&self) -> Vec<(u64, String, u64)> {
        regions(&self.song)
    }
}

fn tracks(s: &Value) -> &Vec<Value> {
    s["tracks"].as_array().unwrap()
}

fn regions(s: &Value) -> Vec<(u64, String, u64)> {
    (tracks(s)[0]["clips"].as_array().unwrap().iter())
        .map(|c| {
            (
                c["id"].as_u64().unwrap(),
                c["by"].as_str().unwrap().to_owned(),
                c["start"].as_u64().unwrap(),
            )
        })
        .collect()
}

fn mv(clip: u64, start: u64) -> JamCmd {
    JamCmd::Op(json!({ "do": "clip", "track": 1, "clip": clip, "start": start }))
}

fn copy(clip: u64, start: u64) -> Value {
    json!({ "do": "copy", "track": 1, "clip": clip, "start": start })
}

fn at(id: u64, by: &str, start: u64) -> (u64, String, u64) {
    (id, by.to_owned(), start)
}

/// My copy is guessed to be region 10; bob's take gets 10 first; then I move my copy.
#[test]
fn an_edit_on_a_fresh_copy_never_names_a_friends_region() {
    let mut r = Room::new();
    r.cmd(JamCmd::Op(copy(2, 200_000)));
    r.cmd(mv(10, 300_000));
    assert_eq!(r.wire.len(), 1, "the move waits for the copy's id");
    r.bob(500_000);
    let shown = regions(&r.shown());
    assert_eq!(shown[2..], [at(10, "bob", 500_000), at(11, "ann", 300_000)]);
    r.settle();
    assert_eq!(r.pending(), 0);
    assert_eq!(r.regions()[2..], [at(10, "bob", 500_000), at(11, "ann", 300_000)]);
    // both steps back
    r.cmd(JamCmd::Undo);
    r.settle();
    assert_eq!(r.regions()[2..], [at(10, "bob", 500_000), at(11, "ann", 200_000)]);
    r.cmd(JamCmd::Undo);
    r.settle();
    assert_eq!(r.regions()[2..], [at(10, "bob", 500_000)]);
    // and again, under a new id
    r.cmd(JamCmd::Redo);
    r.cmd(JamCmd::Redo);
    r.settle();
    assert_eq!(r.regions()[2..], [at(10, "bob", 500_000), at(12, "ann", 300_000)]);
}

/// Two copies at once, one id later than guessed: undo takes both back, not one of them twice.
#[test]
fn undo_of_a_paste_whose_ids_moved_takes_every_region_back() {
    let mut r = Room::new();
    r.cmd(JamCmd::Ops(vec![copy(2, 200_000), copy(3, 296_000)]));
    r.bob(900_000);
    r.settle();
    assert_eq!(r.regions().len(), 5);
    r.cmd(JamCmd::Undo);
    r.settle();
    assert_eq!(r.regions()[2..], [at(10, "bob", 900_000)]);
    assert_eq!(r.jam.vm().status, None);
    r.cmd(JamCmd::Redo);
    r.settle();
    assert_eq!(r.regions()[3..], [at(13, "ann", 200_000), at(14, "ann", 296_000)]);
}

/// A split's second part, moved before the room answered.
#[test]
fn a_fresh_second_part_moves_under_its_real_id() {
    let mut r = Room::new();
    r.cmd(JamCmd::Op(
        json!({ "do": "split", "track": 1, "clip": 2, "at": 48_000 }),
    ));
    r.cmd(mv(10, 700_000));
    r.bob(500_000);
    r.settle();
    let got = r.regions();
    assert!(
        got.contains(&at(10, "bob", 500_000)) && got.contains(&at(11, "ann", 700_000)),
        "{got:?}"
    );
}

/// The room refuses the copy: what waited on it goes, also when a friend's region has that number now.
#[test]
fn edits_on_a_refused_copy_go_with_it() {
    let mut r = Room::new();
    r.cmd(JamCmd::Op(copy(2, 200_000)));
    r.cmd(mv(10, 300_000));
    r.cmd(JamCmd::Op(json!({ "do": "delclip", "track": 1, "clip": 10 })));
    r.refuse();
    assert_eq!(r.pending(), 0, "nothing left waiting");
    r.bob(500_000);
    assert!(r.wire.is_empty());
    assert_eq!(regions(&r.shown())[2..], [at(10, "bob", 500_000)]);
    // only the first move of the test's room is left to undo
    r.cmd(JamCmd::Undo);
    r.settle();
    assert_eq!(r.regions()[2..], [at(10, "bob", 500_000)]);
}

/// The connection drops with the copy on its way: nobody knows its id, so what waited on it never goes.
#[test]
fn edits_on_a_copy_lost_with_the_connection_go_with_it() {
    let mut r = Room::new();
    r.cmd(JamCmd::Op(copy(2, 200_000)));
    r.cmd(mv(10, 300_000));
    r.wire.clear();
    r.jam.offline();
    r.join();
    r.bob(500_000);
    assert!(r.wire.is_empty(), "{:?}", r.wire);
    assert_eq!(r.jam.vm().status.as_deref(), Some("Reconnected: check your last edit."));
    r.cmd(JamCmd::Undo);
    assert!(r.wire.is_empty());
    assert_eq!(regions(&r.shown())[2..], [at(10, "bob", 500_000)]);
}

/// Undo takes an unsent copy back here, with what waited on it; redo makes it again, never on another's number.
#[test]
fn a_copy_taken_back_before_it_went_comes_back_as_itself() {
    let mut r = Room::new();
    r.cmd(JamCmd::Op(copy(2, 200_000))); // 10, on its way
    r.cmd(JamCmd::Op(copy(10, 400_000))); // 11, waits for it
    // a volume isn't an undo step, and it's on 11
    r.cmd(JamCmd::Op(
        json!({ "do": "comment", "track": 1, "clip": 11, "at": 400_000, "text": "here" }),
    ));
    assert_eq!(r.pending(), 3);
    r.cmd(JamCmd::Undo);
    assert_eq!(r.pending(), 1, "the second copy and the note on it");
    r.bob(500_000); // my first copy is 11 now
    r.cmd(JamCmd::Redo);
    r.settle();
    assert_eq!(
        r.regions()[2..],
        [at(10, "bob", 500_000), at(11, "ann", 200_000), at(12, "ann", 400_000)]
    );
    r.cmd(JamCmd::Undo);
    r.cmd(JamCmd::Undo);
    r.settle();
    assert_eq!(r.regions()[2..], [at(10, "bob", 500_000)]);
}

/// The song closed before the room answered: the ids still come from its answers.
#[test]
fn edits_of_a_closed_song_wait_for_their_ids_too() {
    let mut r = Room::new();
    r.cmd(JamCmd::Op(copy(2, 200_000)));
    r.cmd(mv(10, 300_000));
    r.cmd(JamCmd::Close);
    r.bob(500_000);
    r.settle();
    assert_eq!(r.regions()[2..], [at(10, "bob", 500_000), at(11, "ann", 300_000)]);
}

/// A MIDI region is bounced under the id the room gave it, never a guess.
#[test]
fn a_new_midi_region_bounces_once_the_room_has_it() {
    let mut r = Room::new();
    r.events.clear();
    r.cmd(JamCmd::Op(
        json!({ "do": "midi", "track": 4, "start": 0, "length": 96_000, "notes": [0, 480, 60, 100] }),
    ));
    let bounces = |r: &Room| -> Vec<Value> {
        (r.events.iter())
            .filter_map(|e| match e {
                JamEvent::Bounce(jobs) => Some(jobs.iter().map(|j| j.clip.clone())),
                _ => None,
            })
            .flatten()
            .collect()
    };
    assert_eq!(bounces(&r), Vec::<Value>::new());
    r.bob(500_000);
    r.settle();
    assert_eq!(bounces(&r), [json!(11)]);
}

/// What a view asked while it still had the old guess is read as it meant it.
#[test]
fn an_op_from_a_view_a_moment_behind_names_what_it_meant() {
    let mut r = Room::new();
    r.cmd(JamCmd::Op(copy(2, 200_000)));
    r.bob(500_000);
    let JamCmd::Op(mut op) = mv(10, 300_000) else { panic!() };
    op["seen"] = json!(0);
    r.cmd(JamCmd::Op(op));
    let seen = r.jam.vm().open.as_ref().unwrap().moves.last().unwrap().0;
    let JamCmd::Op(mut op) = mv(10, 600_000) else { panic!() };
    op["seen"] = json!(seen);
    r.cmd(JamCmd::Op(op));
    r.settle();
    assert_eq!(r.regions()[2..], [at(10, "bob", 600_000), at(11, "ann", 300_000)]);
}

/// Any mix of my edits, undos and friends' takes, answered at any time: friends' regions stay as they were, and in the
/// end both sides show the same song.
#[test]
fn no_mix_of_edits_ever_touches_a_friends_region() {
    for seed in 1..=60u64 {
        let mut r = Room::new();
        let mut s = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let mut rnd = |k: u64| {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            s % k
        };
        let mut theirs = Vec::new();
        for _ in 0..40 {
            let shown = regions(&r.shown());
            let mine: Vec<u64> = shown.iter().filter(|c| c.1 == "ann").map(|c| c.0).collect();
            let pick = |n: u64| mine.get(usize::try_from(n).unwrap() % mine.len().max(1)).copied();
            let start = rnd(1_000) * 4_800;
            match (rnd(10), pick(rnd(99))) {
                (0..=1, Some(c)) => r.cmd(JamCmd::Op(copy(c, start))),
                (2, Some(c)) => {
                    let other = pick(rnd(99)).unwrap();
                    r.cmd(JamCmd::Ops(vec![copy(c, start), copy(other, start + 96_000)]));
                }
                (3..=4, Some(c)) => r.cmd(mv(c, start)),
                (5, _) => r.cmd(JamCmd::Undo),
                (6, _) => r.cmd(JamCmd::Redo),
                (7, _) if !r.wire.is_empty() && rnd(4) == 0 => r.refuse(),
                (8, _) => {
                    theirs.push(at(r.song["next"].as_u64().unwrap(), "bob", start));
                    r.bob(start);
                }
                _ if !r.wire.is_empty() => r.answer(),
                _ => {}
            }
            let bobs = |s: &Value| -> Vec<_> { regions(s).into_iter().filter(|c| c.1 == "bob").collect() };
            assert_eq!(bobs(&r.shown()), theirs, "seed {seed}, as shown");
            assert_eq!(bobs(&r.song), theirs, "seed {seed}, in the room");
        }
        r.settle();
        assert_eq!(r.pending(), 0, "seed {seed}");
        assert_eq!(regions(&r.shown()), r.regions(), "seed {seed}");
    }
}

/// A refused copy's number goes to bob; an op from a view that still meant the refused copy.
#[test]
fn an_op_on_a_refused_copy_never_names_a_friends_region() {
    let mut r = Room::new();
    r.cmd(JamCmd::Op(copy(2, 200_000)));
    r.refuse();
    r.bob(500_000);
    let JamCmd::Op(mut op) = mv(10, 300_000) else { panic!() };
    op["seen"] = json!(0);
    r.cmd(JamCmd::Op(op));
    r.settle();
    assert_eq!(r.regions()[2..], [at(10, "bob", 500_000)]);
}

fn all_clips(s: &Value) -> Vec<(u64, u64, String, u64, u64)> {
    let mut v: Vec<_> = tracks(s)
        .iter()
        .flat_map(|t| {
            t["clips"].as_array().unwrap().iter().map(|c| {
                (
                    t["id"].as_u64().unwrap(),
                    c["id"].as_u64().unwrap(),
                    c["by"].as_str().unwrap().to_owned(),
                    c["start"].as_u64().unwrap(),
                    c["length"].as_u64().unwrap(),
                )
            })
        })
        .collect();
    v.sort();
    v
}

fn bobs_all(s: &Value) -> Value {
    let mut c = all_clips(s);
    c.retain(|c| c.2 == "bob");
    let mut t: Vec<_> = tracks(s)
        .iter()
        .filter(|t| t["by"] == "bob")
        .map(|t| (t["id"].as_u64().unwrap(), t["name"].to_string()))
        .collect();
    t.sort();
    let m: Vec<_> = s["markers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| m["name"].as_str().unwrap().starts_with("bob"))
        .cloned()
        .collect();
    json!([c, t, m])
}

/// The same with every kind of edit, tracks and markers, and reconnects.
#[test]
fn no_mix_of_every_kind_of_edit_touches_a_friends_part() {
    let (a, b) = (std::env::var("RV_A").map_or(1, |v| v.parse().unwrap()), std::env::var("RV_B").map_or(100, |v| v.parse().unwrap()));
    for seed in a..=b {
        fuzz(seed);
    }
}

#[allow(clippy::too_many_lines, clippy::many_single_char_names)]
fn fuzz(seed: u64) {
    let mut r = Room::new();
    let mut s = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let mut rnd = |k: u64| {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        s % k
    };
    let mut log: Vec<String> = Vec::new();
    let mut last = bobs_all(&r.song);
    for _ in 0..60 {
        let shown = r.shown();
        let mine: Vec<(u64, u64, u64, u64)> = all_clips(&shown)
            .into_iter()
            .filter(|c| c.2 == "ann")
            .map(|c| (c.0, c.1, c.3, c.4))
            .collect();
        let my_tracks: Vec<u64> = tracks(&shown)
            .iter()
            .filter(|t| t["by"] == "ann" && t["sound"].is_null())
            .map(|t| t["id"].as_u64().unwrap())
            .collect();
        let my_marks: Vec<u64> = shown["markers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|m| m["name"] == "mine")
            .map(|m| m["id"].as_u64().unwrap())
            .collect();
        let start = rnd(1_000) * 4_800;
        let c = (!mine.is_empty()).then(|| mine[rnd(mine.len() as u64) as usize]);
        let t = (!my_tracks.is_empty()).then(|| my_tracks[rnd(my_tracks.len() as u64) as usize]);
        let k = rnd(22);
        let mut op = |r: &mut Room, v: Value| {
            log.push(v.to_string());
            r.cmd(JamCmd::Op(v));
        };
        match (k, c, t) {
            (0..=1, Some(c), Some(t)) => op(&mut r, json!({"do":"copy","track":c.0,"clip":c.1,"start":start,"to":t})),
            (2, Some(c), _) => op(&mut r, json!({"do":"clip","track":c.0,"clip":c.1,"start":start})),
            (3, Some(c), Some(t)) if t != c.0 => {
                op(&mut r, json!({"do":"clip","track":c.0,"clip":c.1,"to":t,"start":start}));
            }
            (4..=5, Some(c), _) if c.3 > 9_600 => {
                op(&mut r, json!({"do":"split","track":c.0,"clip":c.1,"at":c.2 + c.3 / 2}));
            }
            (6, ..) => op(&mut r, json!({"do":"addtrack","name":"mine"})),
            (7, _, Some(t)) => op(&mut r, json!({"do":"track","track":t,"name":format!("n{start}")})),
            (8, ..) => op(&mut r, json!({"do":"marker","at":start / 4_800,"name":"mine"})),
            (9, ..) if !my_marks.is_empty() => {
                op(&mut r, json!({"do":"marker","marker":my_marks[0],"at":start / 4_800}));
            }
            (10, Some(c), Some(t)) => {
                log.push(format!("paste2 {c:?} -> {t}"));
                r.cmd(JamCmd::Ops(vec![
                    json!({"do":"copy","track":c.0,"clip":c.1,"start":start,"to":t}),
                    json!({"do":"copy","track":c.0,"clip":c.1,"start":start + 200_000,"to":t}),
                ]));
            }
            (11..=12, ..) => {
                log.push("undo".into());
                r.cmd(JamCmd::Undo);
            }
            (13, ..) => {
                log.push("redo".into());
                r.cmd(JamCmd::Redo);
            }
            (14, ..) if !r.wire.is_empty() && rnd(3) == 0 => {
                log.push("refuse".into());
                r.refuse();
            }
            (15, ..) => {
                log.push("bob".into());
                r.bob(start);
            }
            (16, ..) => {
                log.push("bob track/marker".into());
                let op = if rnd(2) == 0 {
                    json!({"do":"addtrack","name":"bob"})
                } else {
                    json!({"do":"marker","at":start / 4_800,"name":format!("bob{start}")})
                };
                if r.change(&op, "bob").is_ok() {
                    r.say(None);
                }
            }
            (17, ..) if rnd(3) == 0 => {
                let n = rnd(r.wire.len() as u64 + 1);
                log.push(format!("drop, {n} landed"));
                for _ in 0..n {
                    let f = r.wire.pop_front().unwrap();
                    let _ = r.change(&f, "ann");
                }
                r.wire.clear();
                r.jam.offline();
                r.join();
                r.say(None);
            }
            (18, ..) if !r.wire.is_empty() && rnd(3) == 0 => {
                log.push("slow".into());
                let f = r.wire.pop_front().unwrap();
                r.refuse_with(&f, "Slow down: too many jam changes at once.");
            }
            (19, Some(c), _) => op(
                &mut r,
                json!({"do":"comment","track":c.0,"clip":c.1,"at":c.2,"text":"x"}),
            ),
            _ if !r.wire.is_empty() => {
                log.push("answer".into());
                r.answer();
            }
            _ => {}
        }
        assert_eq!(bobs_all(&r.shown()), bobs_all(&r.song), "bob's as shown: {log:#?}");
        let now = bobs_all(&r.song);
        if !matches!(k, 15 | 16) {
            assert_eq!(now, last, "bob's changed in the room: {log:#?}");
        }
        last = now;
    }
    let want = bobs_all(&r.song);
    for _ in 0..400 {
        while !r.wire.is_empty() {
            r.answer();
        }
        if r.pending() == 0 {
            break;
        }
        r.now += 12_000;
        let fx = r.jam.tick(r.now);
        r.take(fx);
    }
    assert_eq!(r.pending(), 0, "stuck: {log:#?}");
    assert_eq!(bobs_all(&r.song), want, "bob's at the end {log:#?}");
    assert_eq!(all_clips(&r.shown()), all_clips(&r.song), "{log:#?}");
}

#[test]
fn rv_web_question_on_a_guessed_marker() {
    let mut r = Room::new();
    r.cmd(JamCmd::Op(json!({"do":"marker","at":4,"name":"mine"})));
    let id = r.shown()["markers"][0]["id"].clone();
    r.change(&json!({"do":"marker","at":8,"name":"bob"}), "bob").unwrap();
    r.say(None);
    r.settle();
    r.cmd(JamCmd::Op(json!({"do":"marker","marker":id,"del":true})));
    r.settle();
    let names: Vec<_> = r.song["markers"].as_array().unwrap().iter().map(|m| m["name"].clone()).collect();
    assert!(names.contains(&json!("bob")), "{names:?}");
}
