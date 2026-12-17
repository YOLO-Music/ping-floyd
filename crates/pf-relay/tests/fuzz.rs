//! Fuzzes the parse path: whatever a stranger sends, the room never panics and keeps answering. The room is driven
//! directly (no sockets), as the actor does. `PF_FUZZ_CASES` sets the cases (the CI run is short; 60 s is about 200000).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use pf_relay::room::{Config, Out, Room};
use proptest::prelude::*;
use serde_json::{Value, json};
use tokio::sync::mpsc;

fn room() -> (Room, mpsc::UnboundedReceiver<Out>) {
    let dir = std::env::temp_dir().join(format!("pf-fuzz-{}", std::process::id()));
    let mut r = Room::new(
        &Config {
            password: "pw".into(),
            data_file: dir.join("chat.json"),
        },
        None,
    );
    let (tx, rx) = mpsc::unbounded_channel();
    r.open_conn(1, "127.0.0.1".into(), "127.0.0.1:1".into(), tx);
    r.frame(1, &json!({"t": "join", "name": "fuzz", "password": "pw"}).to_string());
    (r, rx)
}

const TYPES: &[&str] = &[
    "join", "chat", "forward", "react", "edit", "delete", "pin", "vote", "pins", "search", "typing", "read", "dm",
    "rename", "avatar", "profile", "status", "leave", "voice", "mic", "clip", "signal", "ring", "sound", "time",
    "click", "play", "sounds", "board", "emoji", "event", "gifs", "preview", "grant", "drive", "admin", "jam", "nope",
];
const KEYS: &[&str] = &[
    "t", "do", "channel", "text", "id", "to", "name", "emoji", "pinned", "option", "q", "reads", "pic", "profile",
    "status", "presence", "joined", "muted", "deafened", "on", "data", "url", "c", "bpm", "beats", "at", "song",
    "from", "loop", "title", "when", "going", "src", "reply", "poll", "tracks", "clips", "ext", "size", "req",
    "upload", "ticket", "file", "op", "phrase", "word", "style", "password", "open", "image", "w", "h",
];

fn json_value() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::from),
        any::<i64>().prop_map(Value::from),
        any::<f64>()
            .prop_filter("finite", |f| f.is_finite())
            .prop_map(|f| json!(f)),
        "[ -~]{0,12}".prop_map(Value::from),
        prop::sample::select(&["general", "random", "lounge", "jam:x", "", "{\"toString\":1}"][..])
            .prop_map(Value::from),
    ];
    leaf.prop_recursive(3, 24, 4, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..4).prop_map(Value::Array),
            prop::collection::vec((prop::sample::select(KEYS), inner), 0..5)
                .prop_map(|kv| Value::Object(kv.into_iter().map(|(k, v)| (k.to_string(), v)).collect()))
        ]
    })
}

fn message() -> impl Strategy<Value = String> {
    (
        prop::sample::select(TYPES),
        prop::collection::vec((prop::sample::select(KEYS), json_value()), 0..8),
    )
        .prop_map(|(t, kv)| {
            let mut o: serde_json::Map<String, Value> = kv.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
            o.insert("t".into(), t.into());
            Value::Object(o).to_string()
        })
}

fn cases() -> u32 {
    std::env::var("PF_FUZZ_CASES")
        .ok()
        .and_then(|c| c.parse().ok())
        .unwrap_or(400)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    #[test]
    fn structured_messages_never_panic(msgs in prop::collection::vec(message(), 1..12)) {
        let (mut r, mut rx) = room();
        for m in &msgs {
            r.frame(1, m);
        }
        // the room still answers
        while rx.try_recv().is_ok() {}
        r.frame(1, &json!({"t": "time", "c": 1.0}).to_string());
        r.sweep();
        let _ = r.snapshot();
    }

    #[test]
    fn arbitrary_text_never_panics(frames in prop::collection::vec(".{0,300}", 1..16)) {
        let (mut r, _rx) = room();
        for f in &frames {
            r.frame(1, f);
        }
        // and before joining
        let (tx, _rx2) = mpsc::unbounded_channel();
        r.open_conn(2, "10.0.0.2".into(), String::new(), tx);
        for f in &frames {
            r.frame(2, f);
        }
    }

    #[test]
    fn jam_do_junk_never_panics(d in prop::sample::select(&["open", "new", "dupsong", "edit", "delsong", "addtrack", "track", "deltrack", "order", "clip", "split", "join", "delclip", "dellane", "midi", "marker", "comment", "lock", "unlock", "upload", "riff", "file", "uploaded"][..]), kv in prop::collection::vec((prop::sample::select(KEYS), json_value()), 0..10)) {
        let (mut r, _rx) = room();
        r.frame(1, &json!({"t": "jam", "do": "new", "name": "S"}).to_string());
        let mut o: serde_json::Map<String, Value> = kv.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
        o.insert("t".into(), "jam".into());
        o.insert("do".into(), d.into());
        r.frame(1, &Value::Object(o).to_string());
        let _ = r.snapshot();
    }
}
