//! Mixer scenes (the whole mix) and strip presets (one strip's processing) (`renderer/presets.ts`): what they keep, the
//! checks for anything read back from storage or an account (untrusted: known keys only, numbers clamped, lengths and
//! counts capped), and how a recall maps them onto this computer.
//!
//! Values are [`Json`], which keeps its keys in insertion order: the stored text and the fingerprints are compared as
//! strings, so the order the TS builds objects in is part of the format.

// A port of today's TypeScript, kept close to it so the fixtures match bit for bit.
#![allow(
    clippy::match_same_arms,
    clippy::needless_pass_by_value,
    clippy::nonminimal_bool,
    clippy::type_complexity
)]

use crate::js;
use serde_json::Value;

pub const SCENES_MAX: usize = 12;
pub const PRESETS_MAX: usize = 24;
const SCENE_INPUTS: usize = 24;
pub const SCENES_CHARS: usize = 12288;
pub const PRESETS_CHARS: usize = 6144;
pub const GONE_MAX: usize = 100;

/// JSON with objects in insertion order, as JS keeps them.
#[derive(Clone, Debug, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

use Json::{Arr, Bool, Null, Num, Obj, Str};

impl Json {
    pub fn from_value(v: &Value) -> Json {
        match v {
            Value::Null => Null,
            Value::Bool(b) => Bool(*b),
            Value::Number(n) => Num(n.as_f64().unwrap_or(f64::NAN)),
            Value::String(s) => Str(s.clone()),
            Value::Array(a) => Arr(a.iter().map(Json::from_value).collect()),
            Value::Object(o) => Obj(o.iter().map(|(k, v)| (k.clone(), Json::from_value(v))).collect()),
        }
    }

    pub fn to_value(&self) -> Value {
        match self {
            Null => Value::Null,
            Bool(b) => Value::Bool(*b),
            Num(n) => serde_json::Number::from_f64(*n).map_or(Value::Null, Value::Number),
            Str(s) => Value::String(s.clone()),
            Arr(a) => Value::Array(a.iter().map(Json::to_value).collect()),
            Obj(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), v.to_value())).collect()),
        }
    }

    /// `JSON.stringify`.
    pub fn stringify(&self) -> String {
        match self {
            Null => "null".into(),
            Bool(b) => b.to_string(),
            Num(n) if n.is_finite() => js::num(*n),
            Num(_) => "null".into(),
            Str(s) => serde_json::to_string(s).unwrap_or_default(),
            Arr(a) => format!("[{}]", a.iter().map(Json::stringify).collect::<Vec<_>>().join(",")),
            Obj(o) => format!(
                "{{{}}}",
                o.iter()
                    .map(|(k, v)| format!("{}:{}", serde_json::to_string(k).unwrap_or_default(), v.stringify()))
                    .collect::<Vec<_>>()
                    .join(",")
            ),
        }
    }

    pub fn get(&self, k: &str) -> Option<&Json> {
        match self {
            Obj(o) => o.iter().find(|(key, _)| key == k).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Str(s) => Some(s),
            _ => None,
        }
    }

    fn as_num(&self) -> Option<f64> {
        match self {
            Num(n) if n.is_finite() => Some(*n),
            _ => None,
        }
    }

    /// JS truthiness.
    pub fn truthy(&self) -> bool {
        match self {
            Null => false,
            Bool(b) => *b,
            Num(n) => *n != 0.0 && !n.is_nan(),
            Str(s) => !s.is_empty(),
            Arr(_) | Obj(_) => true,
        }
    }

    fn is_obj(&self) -> bool {
        matches!(self, Obj(_))
    }
}

fn truthy(v: Option<&Json>) -> bool {
    v.is_some_and(Json::truthy)
}

type Fields = Vec<(String, Json)>;

fn set(o: &mut Fields, k: &str, v: Json) {
    match o.iter_mut().find(|(key, _)| key == k) {
        Some(slot) => slot.1 = v,
        None => o.push((k.into(), v)),
    }
}

fn get<'a>(o: &'a Fields, k: &str) -> Option<&'a Json> {
    o.iter().find(|(key, _)| key == k).map(|(_, v)| v)
}

fn remove(o: &mut Fields, k: &str) {
    o.retain(|(key, _)| key != k);
}

/// The kinds of saved field: a string's most characters, a number range, the strings allowed, or a boolean.
enum Kind {
    Chars(usize),
    Range(f64, f64),
    OneOf(&'static [&'static str]),
    Flag,
}
use Kind::{Chars, Flag, OneOf, Range};

const NS: &[&str] = &["off", "standard", "strong"];
/// An input's saved fields (mixer.js), in the order the TS keeps them. Listen and Solo are never kept.
const INPUT: &[(&str, Kind)] = &[
    ("id", Chars(200)),
    ("label", Chars(200)),
    ("app", Chars(200)),
    ("cable", Chars(200)), // Next only: a DAW strip's virtual cable, by device id
    ("name", Chars(24)),
    ("color", Chars(12)),
    ("type", OneOf(&["guitar"])),
    ("key", Chars(64)),
    ("arm", Chars(64)), // Next only: the strip's lasting name, which the jam room's arms are saved under
    ("gain", Range(0.0, 8.0)),
    ("channel", Range(0.0, 63.0)),
    ("threshold", Range(-100.0, 0.0)),
    ("trim", Range(-24.0, 24.0)),
    ("pan", Range(-1.0, 1.0)),
    ("ns", OneOf(NS)),
    ("nsMusic", OneOf(NS)),
    ("muted", Flag),
    ("send", Flag),
    ("music", Flag),
    ("gate", Flag),
    ("agc", Flag),
    ("recordDry", Flag),
    ("vocal", Flag),
];
const NATIVE: &[(&str, Kind)] = &[
    ("type", Chars(40)),
    ("device", Chars(200)),
    ("output", Chars(200)),
    ("buffer", Range(64.0, 256.0)),
    ("shared", Flag),
];

/// A strip preset keeps the processing, never the source (device, app, channel, interface).
const PROCESSING: &[&str] = &[
    "type",
    "vocal",
    "music",
    "trim",
    "ns",
    "nsMusic",
    "gate",
    "threshold",
    "agc",
    "eq",
    "recordDry",
];
/// Where it sits in the mix (fader, pan) goes with the looks.
const LOOKS: &[&str] = &["gain", "pan", "name", "color"];
const EQ_HP: [f64; 3] = [0.0, 80.0, 120.0];

fn is_uuid(v: Option<&Json>) -> bool {
    let Some(s) = v.and_then(Json::as_str) else {
        return false;
    };
    let groups: Vec<&str> = s.split('-').collect();
    groups.len() == 5
        && groups
            .iter()
            .zip([8, 4, 4, 4, 12])
            .all(|(g, n)| g.len() == n && g.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}

/// A browser strip's built-in EQ: bands in dB (±12 in half-dB steps), the mid's frequency, and a high-pass (0 is off,
/// 80 or 120 Hz). `None`: not an object.
pub fn eq_of(e: &Json) -> Option<Json> {
    if !e.is_obj() {
        return None;
    }
    let db = |k: &str| {
        e.get(k)
            .and_then(Json::as_num)
            .map_or(0.0, |v| (js::round(v * 2.0) / 2.0).clamp(-12.0, 12.0))
    };
    let freq = e
        .get("freq")
        .and_then(Json::as_num)
        .map_or(1000.0, |v| js::round(v).clamp(40.0, 10000.0));
    let hp = e
        .get("hp")
        .and_then(Json::as_num)
        .filter(|h| EQ_HP.contains(h))
        .unwrap_or(0.0);
    Some(Obj(vec![
        ("low".into(), Num(db("low"))),
        ("mid".into(), Num(db("mid"))),
        ("freq".into(), Num(freq)),
        ("high".into(), Num(db("high"))),
        ("hp".into(), Num(hp)),
    ]))
}

/// Any band off flat.
pub fn eq_on(e: &Json) -> bool {
    e.is_obj() && ["low", "mid", "high", "hp"].iter().any(|k| truthy(e.get(k)))
}

fn clean_fields(o: &Json, schema: &[(&str, Kind)]) -> Fields {
    let mut out = Fields::new();
    for (k, kind) in schema {
        let v = o.get(k);
        match (kind, v) {
            (Flag, Some(Bool(b))) => out.push(((*k).into(), Bool(*b))),
            (Chars(n), Some(Str(s))) => out.push(((*k).into(), Str(js::slice_units(s, *n)))),
            (OneOf(list), Some(Str(s))) if list.contains(&s.as_str()) => out.push(((*k).into(), Str(s.clone()))),
            (Range(..), Some(Null)) if *k == "channel" => out.push(((*k).into(), Null)), // null: In 1 + 2
            (Range(lo, hi), Some(n)) => {
                if let Some(v) = n.as_num() {
                    let v = if *k == "channel" || *k == "buffer" {
                        js::round(v)
                    } else {
                        v
                    };
                    out.push(((*k).into(), Num(v.max(*lo).min(*hi))));
                }
            }
            _ => {}
        }
    }
    out
}

/// An input as kept (INPUT's fields, cleaned): `None` when not an object.
pub fn input_of(i: &Json) -> Option<Json> {
    if !i.is_obj() {
        return None;
    }
    let mut out = clean_fields(i, INPUT);
    let key_ok = |k: &str| k.len() <= 64 && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if let Some(Str(k)) = get(&out, "key")
        && !k.is_empty()
        && !key_ok(k)
    {
        remove(&mut out, "key"); // a rack key (native-host.ts RACK_KEY)
    }
    if truthy(get(&out, "type")) && i.get("native").is_some_and(Json::is_obj) {
        out.push((
            "native".into(),
            Obj(clean_fields(i.get("native").unwrap_or(&Null), NATIVE)),
        ));
    }
    if let Some(eq) = i.get("eq").and_then(eq_of).filter(eq_on) {
        out.push(("eq".into(), eq));
    }
    Some(Obj(out))
}

pub(crate) fn scene_name(s: Option<&Json>) -> String {
    s.and_then(Json::as_str)
        .map_or(String::new(), |s| js::slice_units(js::trim(s), 40))
}

fn scene_at(t: Option<&Json>) -> f64 {
    t.and_then(Json::as_num).map_or(0.0, |t| js::round(t).max(0.0))
}

/// A scene as kept, or `None`.
pub fn scene_of(s: &Json) -> Option<Json> {
    let Some(Arr(raw)) = s.get("inputs") else { return None };
    if !s.is_obj() || !is_uuid(s.get("id")) || scene_name(s.get("name")).is_empty() {
        return None;
    }
    let inputs: Vec<Json> = raw.iter().take(SCENE_INPUTS).filter_map(input_of).collect();
    if inputs.is_empty() {
        return None;
    }
    let mut out: Fields = vec![
        ("id".into(), s.get("id").cloned().unwrap_or(Null)),
        ("name".into(), Str(scene_name(s.get("name")))),
        ("at".into(), Num(scene_at(s.get("at")))),
        ("inputs".into(), Arr(inputs)),
    ];
    if let Some(Bool(p)) = s.get("protect") {
        out.push(("protect".into(), Bool(*p)));
    }
    Some(Obj(out))
}

/// A strip preset as kept, or `None`.
pub fn preset_of(p: &Json) -> Option<Json> {
    if !p.is_obj() || !is_uuid(p.get("id")) || scene_name(p.get("name")).is_empty() {
        return None;
    }
    let s = input_of(p.get("strip").unwrap_or(&Null))?;
    Some(Obj(vec![
        ("id".into(), p.get("id").cloned().unwrap_or(Null)),
        ("name".into(), Str(scene_name(p.get("name")))),
        ("at".into(), Num(scene_at(p.get("at")))),
        ("strip".into(), preset_strip(&s, true)),
    ]))
}

/// localStorage.scenes / stripPresets (or an account's copy) → the good ones, ids unique, capped.
fn saved_list(text: Option<&str>, check: fn(&Json) -> Option<Json>, max: usize) -> Vec<Json> {
    let Ok(Value::Array(a)) = serde_json::from_str::<Value>(text.unwrap_or("[]")) else {
        return vec![];
    };
    let mut seen: Vec<String> = vec![];
    let mut out = vec![];
    for x in a.iter().filter_map(|x| check(&Json::from_value(x))) {
        let id = x.get("id").and_then(Json::as_str).unwrap_or("").to_string();
        if !seen.contains(&id) {
            seen.push(id);
            out.push(x);
        }
    }
    out.truncate(max);
    out
}

pub fn scenes_from(text: Option<&str>) -> Vec<Json> {
    saved_list(text, scene_of, SCENES_MAX)
}

pub fn presets_from(text: Option<&str>) -> Vec<Json> {
    saved_list(text, preset_of, PRESETS_MAX)
}

/// The ids deleted on any device (synced), so a sync never brings one back.
pub fn gone_from(text: Option<&str>) -> Vec<String> {
    let ids = saved_list(text, check_id, GONE_MAX);
    let mut out: Vec<String> = vec![];
    for x in ids {
        if let Some(id) = x.get("id").and_then(Json::as_str)
            && !out.iter().any(|o| o == id)
        {
            out.push(id.into());
        }
    }
    out
}

fn check_id(x: &Json) -> Option<Json> {
    is_uuid(Some(x)).then(|| Obj(vec![("id".into(), x.clone())]))
}

/// Two devices' tombstones (this device's first), as JSON.
pub fn gone_union(remote: Option<&str>, local: Option<&str>) -> String {
    let mut all = gone_from(local);
    for id in gone_from(remote) {
        if !all.contains(&id) {
            all.push(id);
        }
    }
    all.truncate(GONE_MAX);
    Arr(all.into_iter().map(Str).collect()).stringify()
}

/// The account's scenes (or presets: `kind` "stripPresets") and this device's, united so a sync never loses one: the
/// account's first, then this device's that it lacks, minus the deleted ids, within the caps; as JSON.
pub fn list_union(remote: Option<&str>, local: Option<&str>, kind: &str, gone: &[String]) -> String {
    let (from, max, chars): (fn(Option<&str>) -> Vec<Json>, usize, usize) = if kind == "scenes" {
        (scenes_from, SCENES_MAX, SCENES_CHARS)
    } else {
        (presets_from, PRESETS_MAX, PRESETS_CHARS)
    };
    let id = |x: &Json| x.get("id").and_then(Json::as_str).unwrap_or("").to_string();
    let mut all = from(remote);
    for x in from(local) {
        if !all.iter().any(|y| id(y) == id(&x)) {
            all.push(x);
        }
    }
    all.retain(|x| !gone.contains(&id(x)));
    all.truncate(max);
    loop {
        let text = Arr(all.clone()).stringify();
        if all.is_empty() || js::len16(&text) <= chars {
            return text;
        }
        all.pop();
    }
}

/// What a scene keeps of the live inputs (the key: its rack in main's copy).
pub fn scene_inputs(inputs: &[Json]) -> Vec<Json> {
    inputs.iter().take(SCENE_INPUTS).filter_map(input_of).collect()
}

/// A fingerprint of the mix without the keys: the same mix as a saved scene, so a recall over it loses nothing.
pub fn mix_sig(inputs: &[Json], protect: Option<bool>) -> String {
    let without_key = |x: Json| match x {
        Obj(mut o) => {
            remove(&mut o, "key");
            remove(&mut o, "arm"); // which strip it is, not how it sounds
            Obj(o)
        }
        other => other,
    };
    Arr(vec![
        Arr(scene_inputs(inputs).into_iter().map(without_key).collect()),
        Bool(protect.unwrap_or(false)),
    ])
    .stringify()
}

/// A strip preset from a saved input: its processing (a Low latency one's rack key too), and its looks when asked.
pub fn preset_strip(s: &Json, looks: bool) -> Json {
    let Obj(fields) = s else { return Obj(vec![]) };
    let mut out: Fields = fields
        .iter()
        .filter(|(k, _)| PROCESSING.contains(&k.as_str()) || (looks && LOOKS.contains(&k.as_str())))
        .cloned()
        .collect();
    if truthy(s.get("type")) && truthy(s.get("key")) {
        set(&mut out, "key", s.get("key").cloned().unwrap_or(Null));
    }
    Obj(out)
}

/// A strip preset from a live input.
pub fn preset_from(input: &Json, looks: bool) -> Json {
    preset_strip(&input_of(input).unwrap_or(Obj(vec![])), looks)
}

/// A Low latency preset: its rack goes only onto a Low latency strip.
pub fn low_of(preset: &Json) -> bool {
    preset.get("strip").and_then(|s| s.get("type")).and_then(Json::as_str) == Some("guitar")
}

pub fn preset_fits(preset: &Json, input: &Json) -> bool {
    low_of(preset) == (input.get("type").and_then(Json::as_str) == Some("guitar")) && !truthy(input.get("app"))
}

/// A saved device on this computer: by its id, else by its name (another port or computer), else the saved id.
pub fn device_for(input: &Json, mics: &[(String, String)]) -> String {
    let id = input.get("id").and_then(Json::as_str).unwrap_or("");
    if id.is_empty() || mics.iter().any(|(device_id, _)| device_id == id) {
        return id.into();
    }
    let label = input.get("label").and_then(Json::as_str).unwrap_or("");
    mics.iter()
        .find(|(_, l)| !label.is_empty() && l == label)
        .map_or(id, |(d, _)| d)
        .into()
}

/// What [`recall_scene`] needs from this computer.
pub struct Recall<'a> {
    /// Devices as (`deviceId`, `label`).
    pub mics: &'a [(String, String)],
    /// Low latency where there is a pf-host.
    pub low_ok: bool,
    /// App strips where they can be captured.
    pub apps_ok: bool,
}

/// A scene's inputs for this computer, the rack pairs to copy (saved key, new key), and what had to be left out.
pub struct Recalled {
    pub inputs: Vec<Json>,
    pub racks: Vec<(String, String)>,
    pub skipped: Vec<String>,
}

pub fn recall_scene(scene: &Json, with: &Recall, mut new_key: impl FnMut() -> String) -> Recalled {
    let mut out = Recalled {
        inputs: vec![],
        racks: vec![],
        skipped: vec![],
    };
    let Some(Arr(inputs)) = scene.get("inputs") else {
        return out;
    };
    for saved in inputs {
        let (ty, app) = (truthy(saved.get("type")), truthy(saved.get("app")));
        if (ty && !with.low_ok) || (app && !with.apps_ok) {
            let text = |v: Option<&Json>| v.and_then(Json::as_str).filter(|s| !s.is_empty()).map(String::from);
            out.skipped.push(
                text(saved.get("name"))
                    .or_else(|| text(saved.get("app")))
                    .or_else(|| text(saved.get("native").and_then(|n| n.get("device"))))
                    .or_else(|| text(saved.get("label")))
                    .unwrap_or_else(|| "Input".into()),
            );
            continue;
        }
        let Obj(fields) = saved else { continue };
        let mut input: Fields = fields.iter().filter(|(k, _)| k != "key").cloned().collect(); // none of the live strips' keys can repeat
        set(&mut input, "id", Str(device_for(saved, with.mics)));
        set(
            &mut input,
            "gain",
            Num(saved.get("gain").and_then(Json::as_num).unwrap_or(1.0)),
        );
        set(&mut input, "muted", Bool(truthy(saved.get("muted"))));
        if ty {
            let fresh = new_key();
            if let Some(Str(old)) = saved.get("key").filter(|k| k.truthy()) {
                out.racks.push((old.clone(), fresh.clone()));
            }
            set(&mut input, "key", Str(fresh));
        }
        out.inputs.push(Obj(input));
    }
    out
}

/// A strip preset onto a live input: the input's source stays, the preset's processing replaces its own (and its looks
/// when the preset has them). A Low latency rack gets a fresh key; `racks` has [preset's key, new key, the input's old key].
pub struct Onto {
    pub input: Json,
    pub racks: Vec<(String, String, Option<String>)>,
}

pub fn preset_onto(input: &Json, preset: &Json, mut new_key: impl FnMut() -> String) -> Option<Onto> {
    if !preset_fits(preset, input) {
        return None;
    }
    let Some(Obj(strip_all)) = preset.get("strip") else {
        return None;
    };
    let key = strip_all.iter().find(|(k, _)| k == "key").map(|(_, v)| v.clone());
    let strip: Fields = strip_all.iter().filter(|(k, _)| k != "key").cloned().collect();
    // a preset with looks (its fader) puts the strip where it sat: no pan saved means centre, so the strip's own pan goes too
    let has = |k: &str| strip.iter().any(|(key, _)| key == k);
    let Obj(fields) = input else { return None };
    let mut out: Fields = fields
        .iter()
        .filter(|(k, _)| !PROCESSING.contains(&k.as_str()) && !has(k) && !(k == "pan" && has("gain")))
        .cloned()
        .collect();
    for (k, v) in &strip {
        set(&mut out, k, v.clone());
    }
    let mut racks = vec![];
    if let Some(Str(old)) = key.filter(Json::truthy) {
        let fresh = new_key(); // a voice strip keeps its own
        set(&mut out, "key", Str(fresh.clone()));
        racks.push((old, fresh, input.get("key").and_then(Json::as_str).map(String::from)));
    }
    Some(Onto { input: Obj(out), racks })
}

#[cfg(test)]
mod arm_tests {
    use super::*;

    /// #1372 review 6: a mix equal to a scene but for which strip is which asked before loading.
    #[test]
    fn a_strips_arm_is_no_part_of_how_a_mix_sounds() {
        let strip = |arm: &str| Obj(vec![("arm".into(), Str(arm.into())), ("gain".into(), Num(1.0))]);
        assert_eq!(mix_sig(&[strip("a")], None), mix_sig(&[strip("b")], None));
    }
}

#[cfg(test)]
// Tests may unwrap: a bad fixture should fail loudly.
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use crate::presets::{self, Json};
    use crate::testing::ts::same;
    use crate::testing::ts::{cases, load, opt_str};
    use serde_json::{Value, json};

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
        let f = load(include_str!("../fixtures/presets.json"));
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
}
