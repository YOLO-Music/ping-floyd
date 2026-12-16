//! Every message has a fixture in `fixtures/`; each sample must parse and serialize back to the same JSON.
use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::{Busy, ClientMsg, IdentityPayload, Peek, ServerMsg, UploadAnswer, parse_client, parse_server};

const CLIENT: &[&str] = &[
    "join", "chat", "forward", "react", "edit", "delete", "pin", "vote", "pins", "search", "typing", "read", "dm",
    "rename", "avatar", "profile", "status", "leave", "voice", "mic", "clip", "signal", "ring", "sound", "time",
    "click", "play", "sounds", "board", "emoji", "event", "gifs", "preview", "grant", "drive", "admin", "jam",
];

const SERVER: &[&str] = &[
    "welcome",
    "members",
    "error",
    "notice",
    "key",
    "peek",
    "offline",
    "moved",
    "open",
    "babytalk",
    "channels",
    "voiceChannels",
    "jams",
    "chat",
    "update",
    "dm",
    "pins",
    "search",
    "typing",
    "read",
    "avatar",
    "profile",
    "click",
    "play",
    "time",
    "signal",
    "ring",
    "sound",
    "sounds",
    "board",
    "emoji",
    "events",
    "gifs",
    "preview",
    "drive",
    "magic",
    "access",
    "jamChat",
    "jamSong",
    "jamTicket",
];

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
];

const JAM: &[&str] = &[
    "open", "new", "dupsong", "edit", "delsong", "addtrack", "track", "deltrack", "order", "clip", "split", "join",
    "delclip", "dellane", "midi", "marker", "comment", "lock", "unlock", "upload", "riff", "file", "uploaded",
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
