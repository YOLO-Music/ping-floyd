//! The rules port against today's TypeScript (#958): every case `tools/jam-fixtures/gen.ts` wrote must give the same
//! song JSON or the same error text. Regenerate with `node tools/jam-fixtures/gen.ts` after a rules change on main.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::items_after_statements,
    clippy::cast_possible_truncation,
    missing_docs
)]

use pf_core::jam::rules::{Me, Opts, jam_batch, jam_change};
use serde_json::Value;

fn load(name: &str) -> Value {
    let path = format!("{}/tests/fixtures/jam-rules/{name}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(&path).expect(&path)).expect(name)
}

/// Numbers compared as JavaScript does (1 and 1.0 are one number).
fn norm(v: &Value) -> Value {
    match v {
        Value::Number(x) => {
            let f = x.as_f64().unwrap();
            if f.fract() == 0.0 && f.abs() < 9e15 {
                Value::from(f as i64)
            } else {
                v.clone()
            }
        }
        Value::Array(a) => Value::Array(a.iter().map(norm).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), norm(v))).collect()),
        _ => v.clone(),
    }
}

fn strip_by_key(v: &Value) -> Value {
    match v {
        Value::Array(a) => Value::Array(a.iter().map(strip_by_key).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .filter(|(k, _)| *k != "byKey")
                .map(|(k, v)| (k.clone(), strip_by_key(v)))
                .collect(),
        ),
        _ => v.clone(),
    }
}

struct Case {
    i: usize,
    songs: Vec<Value>,
    msg: Value,
    me: Me,
    opts: Opts,
    want: Value,
    mine: Option<Vec<Value>>,
    batch: bool,
}

fn cases() -> Vec<Case> {
    cases_of("songs.json", "change.json")
}

fn cases_of(songs: &str, change: &str) -> Vec<Case> {
    let songs = load(songs);
    let songs = songs.as_array().unwrap();
    let all = load(change);
    all.as_array()
        .unwrap()
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let input = c["songs"]
                .as_array()
                .unwrap()
                .iter()
                .map(|k| songs[k.as_u64().unwrap() as usize].clone())
                .collect();
            let mut want = c["out"].clone();
            if let Some(k) = want.get("song").and_then(Value::as_u64) {
                want["song"] = songs[k as usize].clone();
            }
            let mut opts: Opts = serde_json::from_value(c["opts"].clone()).unwrap();
            c["uuid"].as_str().unwrap_or("").clone_into(&mut opts.uuid);
            Case {
                i,
                songs: input,
                msg: c["msg"].clone(),
                me: serde_json::from_value(c["me"].clone()).unwrap(),
                opts,
                want,
                mine: c.get("mine").and_then(|m| serde_json::from_value(m.clone()).ok()),
                batch: c["fn"] == "jamBatch",
            }
        })
        .collect()
}

fn run(c: &Case, songs: &[Value], me: &Me) -> Value {
    if c.batch {
        jam_batch(songs, &c.msg, me, &c.opts)
    } else {
        jam_change(songs, &c.msg, me, &c.opts)
    }
}

fn report(bad: &[String], total: usize) {
    assert!(
        total >= 2000,
        "only {total} fixture cases: the port is locked by ≥ 2,000"
    );
    assert!(
        bad.is_empty(),
        "{} of {total} cases differ from the TypeScript:\n{}",
        bad.len(),
        bad[..bad.len().min(8)].join("\n\n")
    );
}

#[test]
fn jam_change_matches_the_typescript() {
    let all = cases();
    let mut bad = Vec::new();
    for c in &all {
        let got = norm(&run(c, &c.songs, &c.me));
        let want = norm(&c.want);
        if got != want {
            bad.push(format!("case {}: {}\n  want {}\n  got  {}", c.i, c.msg, want, got));
        }
    }
    report(&bad, all.len());
}

/// Every rules call today's host.test.js jam tests make, recorded by `tools/jam-fixtures/host-cases.mjs` on main: the
/// hand-written cases (each test's edges) next to the generator's random ones.
#[test]
fn the_host_tests_jam_cases_match_the_typescript() {
    let all = cases_of("host-songs.json", "host.json");
    let mut bad = Vec::new();
    for c in &all {
        let got = norm(&run(c, &c.songs, &c.me));
        let want = norm(&c.want);
        if got != want {
            bad.push(format!("case {}: {}\n  want {}\n  got  {}", c.i, c.msg, want, got));
        }
    }
    assert!(all.len() >= 800, "only {} host.test.js cases", all.len());
    assert!(
        bad.is_empty(),
        "{} of {} host.test.js cases differ:\n{}",
        bad.len(),
        all.len(),
        bad[..bad.len().min(8)].join("\n\n")
    );
}

/// An app never sees byKeys: it decides who may delete from the song's `mine` list instead (rules.ts jamSongFor). With
/// that list and the songs as members get them, every answer must be the room's (minus byKeys).
#[test]
fn an_app_predicts_the_same_with_its_mine_list() {
    let all = cases();
    let mut bad = Vec::new();
    for c in all.iter().filter(|c| !c.batch) {
        let Some(mine) = &c.mine else { continue };
        let songs: Vec<Value> = c.songs.iter().map(strip_by_key).collect();
        let me = Me {
            by_key: None,
            by_keys: Vec::new(),
            mine: Some(mine.clone()),
            ..c.me.clone()
        };
        let got = norm(&strip_by_key(&run(c, &songs, &me)));
        let want = norm(&strip_by_key(&c.want));
        if got != want {
            bad.push(format!("case {}: {}\n  want {}\n  got  {}", c.i, c.msg, want, got));
        }
    }
    assert!(
        bad.is_empty(),
        "{} cases differ with the mine list:\n{}",
        bad.len(),
        bad[..bad.len().min(8)].join("\n\n")
    );
}

/// jam-pass.ts's helpers (what a song plays, takes' passes, comps, MIDI timing, trims and undo) against the TypeScript.
#[test]
fn jam_pass_matches_the_typescript() {
    use pf_core::jam::edit::{Dir, Edge, Edit, PartRef, clip_edit, edit_step, remap_part, trimmed};
    use pf_core::jam::pass::{
        Pass, Span, bounce_due, drop_start, files_of, notes_heard, passes_of, playable, render_notes, source_at,
        swipe_comp, take_place, tick_samples,
    };
    use serde_json::json;
    let songs = load("songs.json");
    let song = |v: &Value| v.as_u64().map(|k| songs[k as usize].clone());
    let all = load("pass.json");
    let all = all.as_array().unwrap();
    let f = |v: &Value| v.as_f64().unwrap();
    let span = |v: &Value| serde_json::from_value::<Option<Span>>(v.clone()).unwrap();
    fn to(v: impl serde::Serialize) -> Value {
        serde_json::to_value(v).unwrap()
    }
    let mut bad = Vec::new();
    for (i, c) in all.iter().enumerate() {
        let a = c["args"].as_array().unwrap();
        let got = match c["fn"].as_str().unwrap() {
            "playable" => to(playable(&song(&a[0]).unwrap(), a[1].as_array().unwrap())),
            "swipeComp" => match swipe_comp(&a[0], a[1].as_u64().unwrap() as usize, f(&a[2]), f(&a[3]), f(&a[4])) {
                Ok(x) => x.unwrap_or(Value::Null),
                Err(_) => json!("undefined"),
            },
            "sourceAt" => to(source_at(&a[0], f(&a[1]))),
            "takePlace" => {
                let passes: Vec<Pass> = serde_json::from_value(a[0].clone()).unwrap();
                to(take_place(&passes, span(&a[1])))
            }
            "passesOf" => {
                let o = &a[0];
                to(passes_of(
                    f(&o["at"]),
                    f(&o["recorded"]),
                    f(&o["latency"]),
                    span(&o["loop"]),
                    o["head"].as_f64().unwrap_or(0.0),
                ))
            }
            "trimmed" => {
                let edge = if a[1] == "start" { Edge::Start } else { Edge::End };
                to(trimmed(&a[0], edge, f(&a[2]), a[3].as_f64().unwrap_or(480.0)))
            }
            "notesHeard" => to(notes_heard(&a[0], f(&a[1]))),
            "renderNotes" => to(render_notes(&a[0], f(&a[1]))),
            "filesOf" => to(files_of(&a[0])),
            "clipEdit" => to(clip_edit(&a[0], &a[1], a[2].as_object().unwrap(), None)),
            "editStep" => {
                let e: Edit = serde_json::from_value(a[1].clone()).unwrap();
                let dir = if a[2] == "undo" { Dir::Undo } else { Dir::Redo };
                edit_step(&song(&a[0]).unwrap(), &e, dir).unwrap_or(Value::Null)
            }
            "remapPart" => {
                let r: PartRef = serde_json::from_value(a[1].clone()).unwrap();
                let mut stacks: Vec<Vec<Edit>> = serde_json::from_value(a[2].clone()).unwrap();
                let mut refs: Vec<&mut Vec<Edit>> = stacks.iter_mut().collect();
                let ok = remap_part(&song(&a[0]).unwrap(), &r, &mut refs);
                json!({ "ok": ok, "stacks": stacks })
            }
            "tickSamples" => to(tick_samples(f(&a[0]), f(&a[1]))),
            "dropStart" => to(drop_start(f(&a[0]), f(&a[1]), f(&a[2]), a[3].as_bool().unwrap())),
            "bounceDue" => to(bounce_due(song(&a[0]).as_ref(), song(&a[1]).as_ref())),
            other => panic!("no port of {other}"),
        };
        let want = c.get("out").cloned().unwrap_or(json!("undefined"));
        if norm(&got) != norm(&want) {
            bad.push(format!(
                "case {i} {}: {}\n  want {}\n  got  {}",
                c["fn"],
                &c["args"].to_string()[..c["args"].to_string().len().min(300)],
                want,
                got
            ));
        }
    }
    report(&bad, all.len());
}

/// Before a room echoes `req`, a notice is an op's refusal only in the room's refusal words: every refusal the
/// TypeScript gives in the fixtures must be one of them (a new one on main fails here until it's added).
#[test]
fn every_refusal_in_the_fixtures_reads_as_one() {
    let mut missing = std::collections::BTreeSet::new();
    for f in ["change.json", "host.json"] {
        for c in load(f).as_array().unwrap() {
            if let Some(e) = c["out"]["error"].as_str()
                && !pf_core::jam::state::is_refusal(e)
            {
                missing.insert(e.to_owned());
            }
        }
    }
    assert!(missing.is_empty(), "not in state.rs REFUSALS: {missing:#?}");
    assert!(!pf_core::jam::state::is_refusal("bob turned on the clip buffer."));
}

/// shared/rules.ts and pf-relay do the same (`server/parity.test.js`). Main's rules don't yet, so no fixture has it.
#[test]
fn a_note_on_a_region_follows_it_to_another_track() {
    let me: Me = serde_json::from_value(serde_json::json!({ "id": 1, "name": "ann" })).unwrap();
    let o: Opts = serde_json::from_value(serde_json::json!({ "now": 1000 })).unwrap();
    let mut songs = vec![];
    let change = |songs: &mut Vec<Value>, mut msg: Value| {
        if let Some(s) = songs.first() {
            msg["song"] = s["id"].clone();
        }
        let c = jam_change(songs, &msg, &me, &o);
        *songs = vec![c["song"].clone()];
    };
    change(&mut songs, serde_json::json!({ "do": "new" }));
    for _ in 0..2 {
        let region = serde_json::json!({ "do": "midi", "start": 0, "length": 96000, "sound": { "kind": "keys" } });
        change(&mut songs, region);
    }
    let [old, new] = [0, 1].map(|t| songs[0]["tracks"][t]["id"].clone());
    let clip = songs[0]["tracks"][0]["clips"][0]["id"].clone();
    change(
        &mut songs,
        serde_json::json!({ "do": "comment", "at": 100, "text": "here", "clip": clip, "track": old }),
    );
    change(
        &mut songs,
        serde_json::json!({ "do": "clip", "track": old, "clip": clip, "to": new }),
    );
    assert_eq!(songs[0]["comments"][0]["track"], new);
    change(&mut songs, serde_json::json!({ "do": "deltrack", "track": old }));
    let n = &songs[0]["comments"][0];
    assert_eq!(
        (&n["clip"], &n["track"], &n["at"]),
        (&clip, &new, &serde_json::json!(100))
    );
}
