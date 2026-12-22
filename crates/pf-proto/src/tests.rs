//! Every message has a fixture in `fixtures/`; each sample must parse and serialize back to the same JSON.
use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::{
    AccountError, Busy, CLIENT_T as CLIENT, ClientMsg, IdentityAnswer, IdentityPayload, IdentityReq, JAM_DO as JAM,
    LoginAnswer, LoginReq, Peek, SERVER_T as SERVER, ServerMsg, SettingsAnswer, SettingsReq, SignupAnswer, SignupReq,
    UploadAnswer, parse_client, parse_server,
};

const ADMIN: &[&str] = &[
    "kick",
    "ban",
    "unban",
    "admin",
    "unadmin",
    "newchannel",
    "deletechannel",
    "newvoice",
    "deletevoice",
    "topic",
    "open",
    "deleteroom",
    "magic",
    "babytalk",
    "claim",
    "password",
    "access",
    "invites",
    "revoke",
    "revokeall",
    "ee",
    "roomname",
    "roompic",
    "renamechannel",
    "renamevoice",
    "disconnect",
];

/// The kinds of `signal.data`, by the key each has.
const SIGNAL: &[&str] = &["description", "candidate", "reset", "label", "watch", "file"];

fn dir(sub: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures").join(sub)
}

fn samples(sub: &str, name: &str) -> Vec<Value> {
    let path = dir(sub).join(format!("{name}.json"));
    let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    match serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display())) {
        Value::Array(a) => a,
        v => vec![v],
    }
}

/// JS has one number type: 1 and 1.0 are the same on the wire.
fn norm(v: Value) -> Value {
    match v {
        Value::Number(n) => serde_json::json!(n.as_f64()),
        Value::Array(a) => Value::Array(a.into_iter().map(norm).collect()),
        Value::Object(o) => Value::Object(o.into_iter().map(|(k, v)| (k, norm(v))).collect()),
        v => v,
    }
}

fn round_trip<T: Serialize + DeserializeOwned>(what: &str, sample: &Value) -> Value {
    let parsed: T = serde_json::from_value(sample.clone()).unwrap_or_else(|e| panic!("{what}: {e}\n{sample}"));
    let back = serde_json::to_value(&parsed).unwrap_or_else(|e| panic!("{what}: {e}"));
    assert_eq!(norm(back), norm(sample.clone()), "{what} did not round-trip");
    sample.clone()
}

fn files(sub: &str) -> BTreeSet<String> {
    fs::read_dir(dir(sub))
        .unwrap_or_else(|e| panic!("{sub}: {e}"))
        .filter_map(|f| f.ok()?.path().file_stem()?.to_str().map(String::from))
        .collect()
}

fn names(list: &[&str]) -> BTreeSet<String> {
    list.iter().map(|s| (*s).to_string()).collect()
}

fn field(samples: &[Value], key: &str) -> BTreeSet<String> {
    samples
        .iter()
        .filter_map(|s| s[key].as_str().map(String::from))
        .collect()
}

#[test]
fn every_client_message_has_a_fixture() {
    assert_eq!(files("client"), names(CLIENT));
    for t in CLIENT {
        let all = samples("client", t);
        assert!(!all.is_empty(), "{t}");
        for s in &all {
            assert_eq!(s["t"], *t, "{t}.json holds only its own message");
            round_trip::<ClientMsg>(t, s);
        }
    }
}

#[test]
fn every_server_message_has_a_fixture() {
    assert_eq!(files("server"), names(SERVER));
    for t in SERVER {
        let all = samples("server", t);
        assert!(!all.is_empty(), "{t}");
        for s in &all {
            assert_eq!(s["t"], *t, "{t}.json holds only its own message");
            round_trip::<ServerMsg>(t, s);
        }
    }
}

#[test]
fn every_admin_and_jam_request_has_a_sample() {
    assert_eq!(field(&samples("client", "admin"), "do"), names(ADMIN));
    assert_eq!(field(&samples("client", "jam"), "do"), names(JAM));
}

#[test]
fn every_signal_kind_has_a_sample() {
    let kinds = |sub: &str| -> BTreeSet<String> {
        samples(sub, "signal")
            .iter()
            .filter_map(|s| s["data"].as_object()?.keys().next().cloned())
            .collect()
    };
    assert_eq!(kinds("client"), names(SIGNAL));
    assert_eq!(kinds("server"), names(SIGNAL));
}

#[test]
fn welcome_comes_in_full_and_lite() {
    let all = samples("server", "welcome");
    let lite = all.iter().filter(|w| w["lite"] == true).count();
    assert_eq!((lite, all.len() - lite), (1, 2));
}

#[test]
fn http_bodies_round_trip() {
    round_trip::<Peek>("peek", &samples("http", "peek")[0]);
    round_trip::<UploadAnswer>("upload", &samples("http", "upload")[0]);
    round_trip::<UploadAnswer>("upload-error", &samples("http", "upload-error")[0]);
    round_trip::<Busy>("busy", &samples("http", "busy")[0]);
    round_trip::<IdentityPayload>("identity", &samples("http", "identity")[0]);
}

#[test]
fn account_bodies_round_trip() {
    fn all<T: Serialize + DeserializeOwned>(name: &str) {
        for s in samples("http", name) {
            round_trip::<T>(name, &s);
        }
    }
    all::<SignupReq>("signup-req");
    all::<SignupAnswer>("signup");
    all::<LoginReq>("login-req");
    all::<LoginAnswer>("login");
    all::<SettingsReq>("settings-req");
    all::<SettingsAnswer>("settings");
    all::<IdentityReq>("identity-req");
    all::<IdentityAnswer>("identity-answer");
    all::<AccountError>("account-error");
}

#[test]
fn unknown_types_are_ignored_and_junk_is_not() {
    assert!(matches!(parse_server(r#"{"t":"fromTheFuture","x":1}"#), Ok(None)));
    assert!(matches!(parse_client(r#"{"t":"jam","do":"fromTheFuture"}"#), Ok(None)));
    assert!(matches!(
        parse_client(r#"{"t":"typing","channel":"general","extra":1}"#),
        Ok(Some(ClientMsg::Typing { .. }))
    ));
    assert!(parse_client(r#"{"t":"typing","channel":7}"#).is_err());
    assert!(parse_client("ping").is_err());
    assert!(parse_server("[]").is_err());
}

#[test]
fn a_roster_voice_is_a_channel_or_false() {
    let m = |v: &str| {
        parse_server(&format!(
            r#"{{"t":"members","members":[{{"id":1,"name":"a","voice":{v},"admin":false}}]}}"#
        ))
    };
    assert!(m("false").is_ok() && m(r#""lounge""#).is_ok());
    assert!(m("true").is_err());
}

/// Each frame is a real one from the #910 review (#928): it must parse and, where it is a message we send, round-trip.
#[test]
fn review_928_frames_parse_and_round_trip() {
    let server = [
        r#"{"t":"click","bpm":70,"beats":4,"at":1765900000428.5714,"id":3}"#,
        r#"{"t":"jamSong","song":{"id":"s1","name":"x","bpm":90,"beats":4,"by":"a","ts":1,"changed":1,"next":2,"tracks":[],"comments":[{"id":3,"by":"a","ts":1,"at":-24000,"clip":2,"text":"hi"}]}}"#,
        r#"{"t":"gifs","q":"cat","pos":"","results":[{"title":"x","preview":"https://a/b.gif","url":"https://a/c.gif"}]}"#,
        r#"{"t":"ee","ee":["a","b"]}"#,
    ];
    for f in server {
        let m = parse_server(f)
            .unwrap_or_else(|e| panic!("{e}: {f}"))
            .unwrap_or_else(|| panic!("ignored: {f}"));
        let back = serde_json::to_value(&m).expect("serialize");
        assert_eq!(norm(back), norm(serde_json::from_str(f).expect("json")), "{f}");
    }
    let client = [
        r#"{"t":"voice","joined":true,"channel":"lounge","click":{"bpm":70,"beats":4,"id":3,"at":1765900000428.5714}}"#,
        r#"{"t":"jam","do":"marker","song":"s1","marker":4,"name":"Chorus"}"#,
        r#"{"t":"jam","do":"marker","song":"s1","marker":4,"del":true}"#,
        r#"{"t":"admin","do":"ee","op":"add","phrase":"hello"}"#,
        r#"{"t":"jam","do":"clip","song":"s1","track":1,"clip":2,"lane":1,"comp":null}"#,
        r#"{"t":"jam","do":"comment","song":"s1","comment":2,"color":null}"#,
        r#"{"t":"jam","do":"edit","song":"s1","bpm":120.5}"#,
    ];
    for f in client {
        let m = parse_client(f)
            .unwrap_or_else(|e| panic!("{e}: {f}"))
            .unwrap_or_else(|| panic!("ignored: {f}"));
        let back = serde_json::to_value(&m).expect("serialize");
        assert_eq!(norm(back), norm(serde_json::from_str(f).expect("json")), "{f}");
    }
    // a comp that is absent stays absent
    let m = parse_client(r#"{"t":"jam","do":"clip","song":"s1","track":1,"clip":2,"lane":1}"#)
        .unwrap()
        .unwrap();
    assert!(!serde_json::to_string(&m).unwrap().contains("comp"));
    let m = parse_server(r#"{"t":"preview","url":"u","preview":{"provider":"gif","thumb":"a.mp4","video":true}}"#);
    assert!(m.is_ok(), "{m:?}");
}

#[test]
fn a_newer_rooms_extras_leave_an_older_app_alone() {
    // what an app from before them does with #621/#622: an unknown message is skipped, unknown welcome fields ignored
    assert!(matches!(parse_server(r#"{"t":"somethingNewer","name":"x"}"#), Ok(None)));
    assert!(matches!(
        parse_server(r#"{"t":"moved","somethingNewer":"x"}"#),
        Ok(Some(ServerMsg::Moved { by: None }))
    ));
    let mut w = samples("server", "welcome").remove(0);
    w["somethingNewer"] = "x".into();
    assert!(matches!(parse_server(&w.to_string()), Ok(Some(ServerMsg::Welcome(_)))));
}

#[test]
fn review_928_junk_is_an_error_not_a_silent_skip() {
    // an unknown signal shape is not "end of candidates"
    assert!(parse_server(r#"{"t":"signal","from":3,"data":{"label":{"stream":"x","kind":"screen"}}}"#).is_err());
    assert!(parse_server(r#"{"t":"signal","from":3,"data":{}}"#).is_err());
    // an unknown value inside a known message
    assert!(parse_server(r#"{"t":"error","msg":"nope","code":"somethingNew"}"#).is_err());
    assert!(matches!(parse_server("pong"), Ok(None)));
}

/// One entry this version can't read (a stored message from elsewhere) is left out; the welcome and its other entries stay.
#[test]
fn an_unreadable_entry_does_not_cost_the_message() {
    let w = samples("server", "welcome")
        .into_iter()
        .find(|w| w["lite"] != true)
        .unwrap();
    let odd = serde_json::json!({"id": 1, "channel": "general", "text": "x", "reply": {"id": 5_000_000_000_u64}});
    let mut bad = w.clone();
    bad["history"] = serde_json::json!({"general": [odd]});
    let good = w["history"]
        .as_object()
        .unwrap()
        .values()
        .find_map(|v| v.as_array().unwrap().first())
        .unwrap();
    bad["history"]["general"].as_array_mut().unwrap().push(good.clone());
    bad["jams"] = serde_json::json!([7]);
    let got: ServerMsg = serde_json::from_value(bad).unwrap();
    let back = serde_json::to_value(got).unwrap();
    assert_eq!(
        norm(back["history"]["general"].clone()),
        norm(serde_json::json!([good]))
    );
    assert_eq!(back["jams"], serde_json::json!([]));
    let chat: ServerMsg = serde_json::from_str(r#"{"t":"jamChat","channel":"jam:x","msgs":[7],"mine":[]}"#).unwrap();
    assert_eq!(serde_json::to_value(chat).unwrap()["msgs"], serde_json::json!([]));
}
