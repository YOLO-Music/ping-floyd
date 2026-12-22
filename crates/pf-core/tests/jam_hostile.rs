//! A relayed song can be anything (the room relays what an app saves; a hostile room sends what it likes): every field
//! the jam core reads, given random JSON, and every kind of edit on it must never panic (#961 review, finding 1).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::many_single_char_names,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::type_complexity,
    missing_docs
)]

use std::panic::{AssertUnwindSafe, catch_unwind};

use pf_core::jam::edit::{Dir, clip_edit, edit_step};
use pf_core::jam::engine::plan;
use pf_core::jam::files::wanted;
use pf_core::jam::pass::{files_of, notes_heard, playable, render_notes, source_at, swipe_comp};
use pf_core::jam::rules::{Caps, Me, Opts, jam_batch, jam_change};
use pf_core::jam::state::{JamCmd, JamState};
use pf_core::jam::{news, storage};
use pf_proto::MemberId;
use serde_json::{Map, Value, json};

/// xorshift64*: deterministic, so a failure names its seed.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn n(&mut self, k: u64) -> u64 {
        self.next() % k
    }
    fn pick<'a, T>(&mut self, xs: &'a [T]) -> &'a T {
        &xs[self.n(xs.len() as u64) as usize]
    }
}

/// Any JSON at all.
fn junk(r: &mut Rng, depth: u32) -> Value {
    match r.n(if depth > 2 { 8 } else { 10 }) {
        0 => Value::Null,
        1 => json!(r.n(2) == 0),
        2 => json!(r.n(400_000) as i64 - 4),
        3 => json!((r.n(2_000_000) as f64) / 7.0 - 100_000.0),
        4 => json!(*r.pick(&[1e300, -1e300, 9.007_199_254_740_993e15, -0.0, 0.5, 1e-300])),
        5 => json!(*r.pick(&["", "x", "b1", "wav", "flac", "😀", "0", "1", "../x", "s1"])),
        6 => json!([]),
        7 => json!({}),
        8 => Value::Array((0..r.n(5)).map(|_| junk(r, depth + 1)).collect()),
        _ => {
            let keys = ["lane", "from", "id", "start", "length", "in", "blob", "by", "at"];
            Value::Object(
                (0..r.n(4))
                    .map(|_| ((*r.pick(&keys)).to_owned(), junk(r, depth + 1)))
                    .collect(),
            )
        }
    }
}

/// `good` most of the time, else junk.
fn or_junk(r: &mut Rng, good: Value) -> Value {
    if r.n(4) == 0 { junk(r, 0) } else { good }
}

/// An object whose every field may be junk, or left out.
fn obj(r: &mut Rng, fields: Vec<(&str, Value)>) -> Value {
    let mut o = Map::new();
    for (k, v) in fields {
        if r.n(10) != 0 {
            let v = or_junk(r, v);
            o.insert(k.to_owned(), v);
        }
    }
    Value::Object(o)
}

fn lane(r: &mut Rng) -> Value {
    let f = vec![
        ("blob", json!(*r.pick(&["b1", "b2", "b3"]))),
        ("ext", json!("flac")),
        ("start", json!(r.n(200_000))),
        ("in", json!(r.n(1000))),
        ("length", json!(r.n(200_000))),
        ("by", json!(*r.pick(&["ann", "bob"]))),
    ];
    obj(r, f)
}

fn clip(r: &mut Rng, id: u64) -> Value {
    let lanes: Vec<Value> = (0..r.n(4)).map(|_| lane(r)).collect();
    let comp: Vec<Value> = (0..r.n(4))
        .map(|i| json!({ "lane": r.n(4), "from": i * r.n(50_000) }))
        .collect();
    let notes: Vec<Value> = (0..r.n(3) * 4).map(|_| json!(r.n(2000))).collect();
    let f = vec![
        ("id", json!(id)),
        ("blob", json!(*r.pick(&["b1", "b2", "b3"]))),
        ("ext", json!(*r.pick(&["flac", "wav", "mp3"]))),
        ("by", json!(*r.pick(&["ann", "bob"]))),
        ("size", json!(r.n(10_000))),
        ("ts", json!(1)),
        ("start", json!(r.n(400_000))),
        ("in", json!(r.n(1000))),
        ("length", json!(r.n(200_000) + 1)),
        ("end", json!(r.n(400_000))),
        ("gain", json!(0.5)),
        ("fadeIn", json!(r.n(1000))),
        ("fadeOut", json!(r.n(1000))),
        ("lanes", Value::Array(lanes)),
        ("comp", Value::Array(comp)),
        ("lane", json!(r.n(4))),
        ("notes", Value::Array(notes)),
        ("drive", json!(r.n(2) == 0)),
        ("dry", json!({ "key": "k" })),
        ("stale", json!(r.n(2) == 0)),
    ];
    obj(r, f)
}

fn song(r: &mut Rng) -> Value {
    let tracks: Vec<Value> = (1..=r.n(3) + 1)
        .map(|t| {
            let clips: Vec<Value> = (0..r.n(4)).map(|i| clip(r, t * 10 + i)).collect();
            let f = vec![
                ("id", json!(t)),
                ("name", json!("Gtr")),
                ("by", json!(*r.pick(&["ann", "bob"]))),
                ("gain", json!(1)),
                ("pan", json!(0)),
                ("mute", json!(false)),
                ("stereo", json!(true)),
                ("color", json!(r.n(12))),
                ("eq", json!({ "low": 0, "mid": 0, "high": 0 })),
                ("sound", json!(*r.pick(&["keys", "", "drums"]))),
                ("clips", Value::Array(clips)),
            ];
            obj(r, f)
        })
        .collect();
    let mut s = obj(
        r,
        vec![
            ("name", json!("Tune")),
            ("bpm", json!(120)),
            ("beats", json!(4)),
            ("by", json!("ann")),
            ("ts", json!(1)),
            ("changed", json!(1)),
            ("next", json!(100)),
            ("tracks", Value::Array(tracks)),
            ("markers", json!([{ "id": 1, "at": 0, "name": "A" }])),
            (
                "comments",
                json!([{ "id": 1, "by": "ann", "ts": 1, "at": 0, "text": "hi", "replies": [] }]),
            ),
            ("mine", json!(["s1", 1, 10, 11, 20, "b1"])),
            ("text", json!("lyrics")),
        ],
    );
    s["id"] = json!("s1");
    s
}

/// An edit of any kind, aimed at ids the song likely has.
fn op(r: &mut Rng) -> Value {
    let (t, c) = (r.n(3) + 1, (r.n(3) + 1) * 10 + r.n(3));
    let kind = *r.pick(&[
        "clip", "clip", "clip", "split", "join", "delclip", "dellane", "track", "deltrack", "marker", "comment",
        "addtrack", "batch", "notes", "move", "song", "text",
    ]);
    let mut o = json!({ "do": kind, "track": t, "clip": c });
    let fields: &[(&str, fn(&mut Rng) -> Value)] = &[
        ("start", |r| json!(r.n(400_000))),
        ("in", |r| json!(r.n(1000))),
        ("length", |r| json!(r.n(200_000))),
        ("gain", |r| json!(r.n(4))),
        ("fadeIn", |r| json!(r.n(1000))),
        ("lane", |r| json!(r.n(4))),
        (
            "comp",
            |r| json!([{ "lane": r.n(3), "from": 0 }, { "lane": 0, "from": r.n(50_000) }]),
        ),
        ("at", |r| json!(r.n(200_000))),
        ("with", |r| json!((r.n(3) + 1) * 10 + r.n(3))),
        ("marker", |_| json!(1)),
        ("text", |_| json!("x")),
        ("notes", |r| json!([0, 480, 60 + r.n(10), 100])),
        ("name", |_| json!("n")),
        ("bpm", |r| json!(30 + r.n(300))),
    ];
    for (k, f) in fields {
        if r.n(3) == 0 {
            let v = if r.n(5) == 0 { junk(r, 0) } else { f(r) };
            o[*k] = v;
        }
    }
    if kind == "batch" {
        o["ops"] = Value::Array((0..r.n(4)).map(|_| op(r)).collect());
    }
    o
}

fn helpers(r: &mut Rng, s: &Value) {
    let me = Me {
        id: json!(1),
        name: "ann".into(),
        admin: r.n(2) == 0,
        by_key: None,
        by_keys: Vec::new(),
        mine: Some(vec![json!(10), json!("b1")]),
    };
    let opts = Opts {
        now: 5.0,
        locks: Vec::new(),
        caps: Caps::default(),
        uuid: "u".into(),
    };
    for _ in 0..6 {
        let m = op(r);
        let mut m2 = m.clone();
        m2["song"] = json!("s1");
        let out = if m["do"] == "batch" {
            jam_batch(std::slice::from_ref(s), &m2, &me, &opts)
        } else {
            jam_change(std::slice::from_ref(s), &m2, &me, &opts)
        };
        if let Some(next) = out.get("song") {
            let _ = playable(next, &[]);
        }
    }
    let _ = playable(s, &[]);
    let _ = plan(s, &[], |p| Some(p.blob.clone()));
    let _ = news::diff(Some(&song(r)), s);
    let _ = storage::meter(std::slice::from_ref(s), "ann", &[], &Caps::default());
    let _ = storage::unused(s, &[json!(10)]);
    let _ = wanted(s, &std::collections::BTreeSet::default());
    for t in s["tracks"].as_array().into_iter().flatten() {
        for c in t["clips"].as_array().into_iter().flatten() {
            let _ = files_of(c);
            let _ = source_at(c, r.n(200_000) as f64);
            let _ = swipe_comp(c, r.n(5) as usize, r.n(100_000) as f64, r.n(200_000) as f64, 4800.0);
            let _ = notes_heard(c, 120.0);
            let _ = render_notes(c, 120.0);
            let mut change = Map::new();
            change.insert("start".into(), json!(r.n(100_000)));
            change.insert("length".into(), junk(r, 0));
            let e = clip_edit(t, c, &change, None);
            let _ = edit_step(s, &e, Dir::Undo);
            let _ = edit_step(s, &e, Dir::Redo);
        }
    }
}

fn state(r: &mut Rng, s: &Value) {
    let mut jam = JamState::default();
    jam.welcome(MemberId(1), "ann", "ws://room", Vec::new(), 0);
    jam.command(JamCmd::Open("s1".into()), 0);
    let mut now = 10;
    let frame = |jam: &mut JamState, s: &Value, now: u64, from: u64| {
        jam.frame(&json!({ "t": "jamSong", "song": s, "from": from }).to_string(), now);
    };
    frame(&mut jam, &song(r), now, 2);
    for _ in 0..4 {
        now += 10;
        let c = match r.n(5) {
            0 => JamCmd::Undo,
            1 => JamCmd::Redo,
            2 => JamCmd::Ops(vec![op(r), op(r)]),
            _ => JamCmd::Op(op(r)),
        };
        jam.command(c, now);
    }
    // the pending ops re-applied on a hostile song
    frame(&mut jam, s, now + 1, 2);
    jam.command(JamCmd::Undo, now + 2);
    jam.command(JamCmd::Redo, now + 3);
    jam.frame(
        &json!({ "t": "notice", "text": "That take is gone." }).to_string(),
        now + 4,
    );
    frame(&mut jam, s, now + 5, 1);
    let _ = jam.vm();
}

#[test]
fn hostile_songs_and_edits_never_panic() {
    let runs: u64 = std::env::var("PF_HOSTILE_RUNS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1500);
    let mut bad = Vec::new();
    for seed in 1..=runs {
        let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let s = song(&mut r);
        let ok = catch_unwind(AssertUnwindSafe(|| {
            helpers(&mut r, &s);
            state(&mut r, &s);
        }));
        if ok.is_err() {
            bad.push(seed);
        }
    }
    assert!(bad.is_empty(), "panicked on seeds {bad:?} (of {runs})");
}

/// #476: the app's copy of the rules answers the room's `dry` as both servers do.
#[test]
fn a_dry_upload_is_answered_as_the_room_answers_it() {
    let me = |name: &str| Me {
        name: name.into(),
        ..serde_json::from_value(json!({ "name": name })).unwrap()
    };
    let clip = json!({ "id": 2, "blob": "w", "by": "ann", "size": 1000, "start": 0, "in": 0, "length": 9, "dry": { "key": "k" } });
    let mut songs = vec![json!({ "id": "s", "next": 3, "tracks": [{ "id": 1, "clips": [clip] }] })];
    let opts: Opts = serde_json::from_value(json!({ "now": 1 })).unwrap();
    let ask = |songs: &[Value], who: &str| {
        jam_change(
            songs,
            &json!({ "do": "dry", "song": "s", "key": "k", "size": 500, "ext": "flac" }),
            &me(who),
            &opts,
        )
    };
    assert_eq!(ask(&songs, "bob")["error"], "Only its maker can upload a dry take.");
    assert_eq!(
        ask(&songs, "ann")["upload"],
        json!({ "song": "s", "dryKey": "k", "name": "Dry take", "ext": "flac", "size": 500 })
    );
    songs[0]["tracks"][0]["clips"][0]["dry"] = json!({ "key": "k", "blob": "d", "size": 500, "by": "ann" });
    assert_eq!(ask(&songs, "ann")["error"], "That dry take is uploaded already.");
    // counted once, against its maker; freed with its clip
    assert!((pf_core::jam::rules::jam_used(&songs, Some("ann"), &[], false) - 1500.0).abs() < f64::EPSILON);
    let gone = jam_change(
        &songs,
        &json!({ "do": "delclip", "song": "s", "track": 1, "clip": 2 }),
        &me("ann"),
        &opts,
    );
    assert_eq!(gone["freed"], json!(["w", "d"]));
}
