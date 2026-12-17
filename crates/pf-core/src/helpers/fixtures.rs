//! Each helper against `fixtures/*.json`: today's TypeScript run on generated and edge-case inputs (`gen-fixtures.mjs`).
// Tests may unwrap: a bad fixture should fail loudly.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use super::{beth, clock, emoji, highlight, keys, presets};
use presets::Json;
use serde_json::{Value, json};

/// Numbers as `f64` (a fixture's `1` and a computed `1.0` are the same JSON number).
fn norm(v: &Value) -> Value {
    match v {
        Value::Number(n) => json!(n.as_f64()),
        Value::Array(a) => Value::Array(a.iter().map(norm).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), norm(v))).collect()),
        other => other.clone(),
    }
}

macro_rules! same {
    ($a:expr, $b:expr $(, $($m:tt)+)?) => {
        assert_eq!(norm(&$a), norm(&$b) $(, $($m)+)?)
    };
}

fn load(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

fn cases(v: &Value, name: &str) -> Vec<(Value, Value)> {
    v[name]
        .as_array()
        .unwrap_or_else(|| panic!("no {name}"))
        .iter()
        .map(|c| (c["in"].clone(), c["out"].clone()))
        .collect()
}

fn opt_str(v: &Value) -> Option<&str> {
    v.as_str()
}

#[test]
fn clock_matches_the_ts() {
    let f = load(include_str!("fixtures/clock.json"));
    for (i, o) in cases(&f, "clockOf") {
        let samples = i.as_array().unwrap().iter().map(|s| clock::Sample {
            c: s["c"].as_f64().unwrap(),
            s: s["s"].as_f64().unwrap(),
            r: s["r"].as_f64().unwrap(),
        });
        let got = clock::clock_of(samples).map_or(Value::Null, |c| json!({"offset": c.offset, "rtt": c.rtt}));
        same!(got, o, "{i}");
    }
    for (i, o) in cases(&f, "beatFrom") {
        let [at, bpm, t] = [0, 1, 2].map(|k| i[k].as_f64().unwrap());
        let b = clock::beat_from(at, bpm, t);
        same!(json!({"n": b.n, "time": b.time, "period": b.period}), o, "{i}");
    }
}

#[test]
fn keys_match_the_ts() {
    let f = load(include_str!("fixtures/keys.json"));
    for (i, o) in cases(&f, "comboOf") {
        let e = &i[0];
        let press = keys::KeyPress {
            code: e["code"].as_str().unwrap(),
            meta: e["metaKey"].as_bool().unwrap(),
            ctrl: e["ctrlKey"].as_bool().unwrap(),
            alt: e["altKey"].as_bool().unwrap(),
            shift: e["shiftKey"].as_bool().unwrap(),
        };
        same!(
            keys::combo_of(press, i[1].as_bool().unwrap()).map_or(Value::Null, Value::String),
            o,
            "{i}"
        );
    }
    for (i, o) in cases(&f, "globalOk") {
        same!(json!(keys::global_ok(i.as_str().unwrap())), o, "{i}");
    }
    for (i, o) in cases(&f, "comboText") {
        same!(
            json!(keys::combo_text(opt_str(&i[0]), i[1].as_bool().unwrap())),
            o,
            "{i}"
        );
    }
    same!(json!(keys::MAC_TAKEN), f["macTaken"]);
    for (i, o) in cases(&f, "fuzzy") {
        same!(
            json!(keys::fuzzy(i[0].as_str().unwrap(), i[1].as_str().unwrap())),
            o,
            "{i}"
        );
    }
    for (i, o) in cases(&f, "rank") {
        let items: Vec<(usize, &str)> = i[1]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
            .map(|(n, s)| (n, s.as_str().unwrap()))
            .collect();
        let got: Vec<usize> = keys::rank(i[0].as_str().unwrap(), &items, |x| x.1)
            .into_iter()
            .map(|x| x.0)
            .collect();
        same!(json!(got), o, "{i}");
    }
    let binds: Vec<(String, String)> = f["midiBinds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| (b[0].as_str().unwrap().into(), b[1].as_str().unwrap().into()))
        .collect();
    for c in f["midi"].as_array().unwrap() {
        let data: Vec<i32> = c["in"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n.as_i64().unwrap() as i32)
            .collect();
        let ev = keys::midi_event(&data).map_or(Value::Null, |e| json!({"id": e.id, "down": e.down}));
        same!(ev, c["event"], "{data:?}");
        let act = keys::midi_action(&data, &binds).map_or(Value::Null, |(a, d)| json!({"action": a, "down": d}));
        same!(act, c["action"], "{data:?}");
        assert_eq!(keys::midi_action(&data, &[]), None);
    }
    for (i, o) in cases(&f, "midiText") {
        same!(json!(keys::midi_text(opt_str(&i))), o, "{i}");
    }
}

#[test]
fn highlight_matches_the_ts() {
    let f = load(include_str!("fixtures/highlight.json"));
    for (i, o) in f.as_array().unwrap().iter().map(|c| (&c["in"], &c["out"])) {
        let got: Vec<Value> = highlight::tokens(i[0].as_str().unwrap(), opt_str(&i[1]))
            .into_iter()
            .map(|(c, t)| json!([c, t]))
            .collect();
        same!(Value::Array(got), *o, "{i}");
    }
}

#[test]
fn emoji_matches_the_ts() {
    let f = load(include_str!("fixtures/emoji.json"));
    let all = emoji::all();
    assert_eq!(all.len() as u64, f["count"].as_u64().unwrap());
    for n in f["names"].as_array().unwrap() {
        same!(json!(emoji::code_of(n[0].as_str().unwrap())), n[1], "{n}");
    }
    let by_name = |name: &str, code: &str| all.iter().any(|x| x.name == name && x.code == code);
    assert!(by_name("face with tears of joy", "face_with_tears_of_joy"));
    let room: Vec<(String, String)> = f["room"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r[0].as_str().unwrap().into(), r[1].as_str().unwrap().into()))
        .collect();
    let room = emoji::room_emoji(&room);
    for (i, o) in cases(&f, "finds") {
        let got: Vec<&str> = emoji::find(i.as_str().unwrap(), &room, all)
            .into_iter()
            .map(|x| x.e.as_str())
            .collect();
        same!(json!(got), o, "{i}");
    }
    for (i, o) in cases(&f, "suggestions") {
        let got = emoji::suggestions(i.as_str().unwrap(), &room, all).map_or(Value::Null, |l| {
            Value::Array(
                l.into_iter()
                    .map(|s| json!({"text": s.text, "label": s.label, "pic": s.pic, "help": s.help}))
                    .collect(),
            )
        });
        same!(got, o, "{i}");
    }
    for (i, o) in cases(&f, "queryOf") {
        same!(json!(emoji::query_of(i.as_str().unwrap())), o, "{i}");
    }
}

#[test]
fn beth_matches_the_ts() {
    let f = load(include_str!("fixtures/beth.json"));
    for (i, o) in cases(&f, "beth") {
        same!(json!(beth::is_beth(i.as_str().unwrap())), o, "{i}");
    }
    for (i, o) in cases(&f, "choco") {
        same!(json!(beth::is_choco(i.as_str().unwrap())), o, "{i}");
    }
    for (i, o) in cases(&f, "eeNorm") {
        same!(json!(beth::ee_norm(i.as_str().unwrap())), o, "{i}");
    }
    for (i, o) in cases(&f, "squeeze") {
        same!(json!(beth::squeeze(i.as_str().unwrap())), o, "{i}");
    }
    let strings = |v: &Value| -> Vec<String> {
        v.as_array()
            .unwrap()
            .iter()
            .filter_map(|s| s.as_str().map(String::from))
            .collect()
    };
    for (i, o) in cases(&f, "eeHit") {
        same!(json!(beth::ee_hit(i[0].as_str().unwrap(), &strings(&i[1]))), o, "{i}");
    }
    for (i, o) in cases(&f, "chatEffects") {
        let got: Vec<Value> = beth::chat_effects(i[0].as_str().unwrap(), &strings(&i[1]), &strings(&i[2]))
            .into_iter()
            .map(|e| match e {
                beth::Effect::Beth { text: Some(t) } => json!({"kind": "beth", "text": t}),
                beth::Effect::Beth { text: None } => json!({"kind": "beth"}),
                beth::Effect::Choco => json!({"kind": "choco"}),
                beth::Effect::Magic { fx } => json!({"kind": "magic", "fx": fx}),
            })
            .collect();
        same!(Value::Array(got), o, "{i}");
    }
    for (i, o) in cases(&f, "babyFace") {
        same!(
            json!(beth::baby_face(i[0].as_f64().unwrap(), i[1].as_str().unwrap())),
            o,
            "{i}"
        );
    }
}

fn j(v: &Value) -> Json {
    Json::from_value(v)
}

fn jv(x: Option<Json>) -> Value {
    x.map_or(Value::Null, |x| x.to_value())
}

fn list(x: Vec<Json>) -> Value {
    Value::Array(x.iter().map(Json::to_value).collect())
}

fn keys_of(n: &mut u32) -> impl FnMut() -> String + '_ {
    move || {
        *n += 1;
        format!("k{n}")
    }
}

fn mics(v: &Value) -> Vec<(String, String)> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|m| {
            (
                m["deviceId"].as_str().unwrap().into(),
                m["label"].as_str().unwrap().into(),
            )
        })
        .collect()
}

#[test]
fn presets_match_the_ts() {
    let f = load(include_str!("fixtures/presets.json"));
    same!(
        f["limits"],
        json!({"SCENES_MAX": presets::SCENES_MAX, "PRESETS_MAX": presets::PRESETS_MAX, "SCENES_CHARS": presets::SCENES_CHARS, "PRESETS_CHARS": presets::PRESETS_CHARS, "GONE_MAX": presets::GONE_MAX})
    );
    for c in f["eqOf"].as_array().unwrap() {
        same!(jv(presets::eq_of(&j(&c["in"]))), c["out"], "{c}");
        same!(json!(presets::eq_on(&j(&c["in"]))), c["on"], "{c}");
    }
    for (i, o) in cases(&f, "inputOf") {
        same!(jv(presets::input_of(&j(&i))), o, "{i}");
    }
    for (i, o) in cases(&f, "sceneOf") {
        same!(jv(presets::scene_of(&j(&i))), o, "{i}");
    }
    for (i, o) in cases(&f, "presetOf") {
        same!(jv(presets::preset_of(&j(&i))), o, "{i}");
    }
    for (i, o) in cases(&f, "scenesFrom") {
        same!(list(presets::scenes_from(opt_str(&i))), o, "{i}");
    }
    for (i, o) in cases(&f, "presetsFrom") {
        same!(list(presets::presets_from(opt_str(&i))), o, "{i}");
    }
    for (i, o) in cases(&f, "goneFrom") {
        same!(json!(presets::gone_from(opt_str(&i))), o, "{i}");
    }
    for (i, o) in cases(&f, "goneUnion") {
        same!(json!(presets::gone_union(opt_str(&i[0]), opt_str(&i[1]))), o);
    }
    for (i, o) in cases(&f, "listUnion") {
        let gone: Vec<String> = i[3]
            .as_array()
            .unwrap()
            .iter()
            .map(|g| g.as_str().unwrap().into())
            .collect();
        // the strings are compared as text: the order of keys and the number format are the format
        same!(
            json!(presets::list_union(
                opt_str(&i[0]),
                opt_str(&i[1]),
                i[2].as_str().unwrap(),
                &gone
            )),
            o
        );
    }
    for c in f["mixSig"].as_array().unwrap() {
        let ins: Vec<Json> = c["in"][0].as_array().unwrap().iter().map(j).collect();
        let protect = c["in"][1].as_bool();
        // `protect` is `1` in some cases: JS `!!1` is true
        let protect = protect.or_else(|| c["in"][1].as_f64().map(|n| n != 0.0));
        same!(json!(presets::mix_sig(&ins, protect)), c["out"]);
        same!(list(presets::scene_inputs(&ins)), c["sceneInputs"]);
    }
    for (i, o) in cases(&f, "presetFrom") {
        same!(
            presets::preset_from(&j(&i[0]), i[1].as_bool().unwrap()).to_value(),
            o,
            "{i}"
        );
    }
    for (i, o) in cases(&f, "recallScene") {
        let m = mics(&i[1]["mics"]);
        let with = presets::Recall {
            mics: &m,
            low_ok: i[1]["lowOk"].as_bool().unwrap(),
            apps_ok: i[1]["appsOk"].as_bool().unwrap(),
        };
        let mut n = 0;
        let r = presets::recall_scene(&j(&i[0]), &with, keys_of(&mut n));
        same!(
            json!({"inputs": list(r.inputs), "racks": r.racks, "skipped": r.skipped}),
            o,
            "{i}"
        );
    }
    for (i, o) in cases(&f, "deviceFor") {
        same!(json!(presets::device_for(&j(&i[0]), &mics(&i[1]))), o, "{i}");
    }
    for (i, o) in cases(&f, "presetOnto") {
        let mut n = 0;
        let got = presets::preset_onto(&j(&i[0]), &j(&i[1]), keys_of(&mut n))
            .map_or(Value::Null, |r| json!({"input": r.input.to_value(), "racks": r.racks}));
        same!(got, o, "{i}");
    }
    for c in f["presetFits"].as_array().unwrap() {
        let (p, i) = (j(&c["in"][0]), j(&c["in"][1]));
        same!(json!(presets::preset_fits(&p, &i)), c["out"], "{c}");
        same!(json!(presets::low_of(&p)), c["low"], "{c}");
    }
}

fn pic_json(p: &crate::chat::Pic) -> Value {
    json!({"link": p.link, "src": p.src, "gif": p.gif, "video": p.video, "ask": p.ask, "q": p.q, "host": p.host, "w": p.w, "h": p.h})
}

#[test]
fn pics_match_the_ts() {
    use crate::chat::media;
    let f = load(include_str!("fixtures/pics.json"));
    for (i, o) in cases(&f, "imageOf") {
        let got = media::image_of(i.as_str().unwrap())
            .as_ref()
            .map_or(Value::Null, pic_json);
        same!(got, o, "imageOf {i}");
    }
    for (i, o) in cases(&f, "imagesIn") {
        let got: Vec<Value> = media::images_in(i.as_str().unwrap()).iter().map(pic_json).collect();
        same!(json!(got), o, "imagesIn {i}");
    }
    for (i, o) in cases(&f, "previewHost") {
        assert_eq!(media::preview_host(i.as_str().unwrap()), o.as_bool().unwrap(), "{i}");
    }
}
