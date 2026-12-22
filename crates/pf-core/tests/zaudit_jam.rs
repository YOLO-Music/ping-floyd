//! `JamState` against a scripted room: predicted edits, the queue, coalescing, acks with and without `req`, refusals,
//! rebase, undo/redo, locks and the engine plan (jam-next.md §1.2, §2.3).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::many_single_char_names,
    clippy::assert_is_empty,
    missing_docs
)]

use pf_core::jam::engine::EngineCmd;
use pf_core::jam::state::{Effects, JamCmd, JamEvent, JamState};
use pf_proto::MemberId;
use serde_json::{Value, json};

const ME: u32 = 1;

fn song() -> Value {
    json!({
        "id": "s1", "name": "Tune", "bpm": 120, "beats": 4, "by": "ann", "ts": 1, "changed": 1, "next": 10,
        "tracks": [{ "id": 1, "name": "Gtr", "by": "ann", "gain": 1, "pan": 0, "stereo": true, "mute": false, "clips": [
            { "id": 2, "blob": "b1", "ext": "flac", "by": "ann", "size": 1000, "ts": 1, "start": 0, "in": 0, "length": 96000 },
            { "id": 3, "blob": "b2", "ext": "flac", "by": "bob", "size": 1000, "ts": 1, "start": 96000, "in": 0, "length": 48000 },
        ] }],
        "mine": ["s1", 1, 2],
    })
}

fn clip(s: &Value, id: u32) -> &Value {
    s["tracks"][0]["clips"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == id)
        .unwrap()
}

fn clip_set(song: &mut Value, id: u32, k: &str, v: Value) {
    let c = song["tracks"][0]["clips"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|c| c["id"] == id)
        .unwrap();
    c[k] = v;
}

struct Room {
    jam: JamState,
    now: u64,
    /// The room's own copy: what it would answer.
    song: Value,
}

impl Room {
    fn new() -> (Self, Effects) {
        let mut jam = JamState::default();
        jam.welcome(MemberId(ME), "ann", "ws://room", Vec::new(), 0);
        let fx = jam.command(JamCmd::Open("s1".into()), 0);
        let mut r = Self {
            jam,
            now: 0,
            song: song(),
        };
        let fx2 = r.jam_song(None, None);
        (
            r,
            Effects {
                send: [fx.send, fx2.send].concat(),
                events: [fx.events, fx2.events].concat(),
            },
        )
    }

    fn cmd(&mut self, c: JamCmd) -> Effects {
        self.now += 10;
        self.jam.command(c, self.now)
    }

    /// The room's `jamSong` (its song as it is), from someone, with a req echo.
    fn jam_song(&mut self, from: Option<u32>, req: Option<u64>) -> Effects {
        self.now += 10;
        let mut f = json!({ "t": "jamSong", "song": self.song });
        if let Some(id) = from {
            f["from"] = json!(id);
        }
        if let Some(r) = req {
            f["req"] = json!(r);
        }
        self.jam.frame(&f.to_string(), self.now)
    }

    fn shown(&self) -> Value {
        (**self.jam.vm().open.as_ref().unwrap().song.as_ref().unwrap()).clone()
    }

    fn pending(&self) -> usize {
        self.jam.vm().open.as_ref().unwrap().pending
    }
}

fn req_of(fx: &Effects) -> u64 {
    fx.send[0]["req"].as_u64().unwrap()
}

/// My copy is guessed to be region 10; bob's upload takes 10 first; my next edit on "my copy".
#[test]
fn z_an_edit_on_a_guessed_id_never_names_a_friends_region() {
    let (mut r, _) = Room::new();
    let w = r.cmd(JamCmd::Op(json!({ "do": "clip", "track": 1, "clip": 2, "gain": 0.5 })));
    clip_set(&mut r.song, 2, "gain", json!(0.5));
    r.jam_song(Some(ME), Some(req_of(&w)));
    let c = r.cmd(JamCmd::Op(
        json!({ "do": "copy", "track": 1, "clip": 2, "start": 200_000 }),
    ));
    let mv = r.cmd(JamCmd::Op(
        json!({ "do": "clip", "track": 1, "clip": 10, "start": 300_000 }),
    ));
    println!("copy sent {:?}\nmove sent {:?}", c.send, mv.send);
    // the room had bob's take first (10), then my copy (11), then my move of "10"
    let bob = json!({ "id": 10, "blob": "bob", "ext": "flac", "by": "bob", "size": 9, "ts": 2, "start": 500_000, "in": 0, "length": 4800 });
    r.song["tracks"][0]["clips"].as_array_mut().unwrap().push(bob);
    r.song["next"] = json!(11);
    r.jam_song(Some(2), None);
    println!("bob's region now shown at {}", clip(&r.shown(), 10)["start"]);
    assert_eq!(clip(&r.shown(), 10)["start"], 500_000, "bob's take moved by my edit");
}

/// Two copies at once, one id later than guessed: undo takes both back.
#[test]
fn z_undo_of_two_copies_whose_ids_moved_by_one() {
    let (mut r, _) = Room::new();
    let w = r.cmd(JamCmd::Op(json!({ "do": "clip", "track": 1, "clip": 2, "gain": 0.5 })));
    clip_set(&mut r.song, 2, "gain", json!(0.5));
    r.jam_song(Some(ME), Some(req_of(&w)));
    let c = r.cmd(JamCmd::Ops(vec![
        json!({ "do": "copy", "track": 1, "clip": 2, "start": 200_000 }),
        json!({ "do": "copy", "track": 1, "clip": 3, "start": 296_000 }),
    ]));
    let mk = |id: u32, blob: &str, by: &str, start: u32, len: u32| json!({ "id": id, "blob": blob, "ext": "flac", "by": by, "size": 1000, "ts": 1, "start": start, "in": 0, "length": len });
    {
        let l = r.song["tracks"][0]["clips"].as_array_mut().unwrap();
        l.push(mk(10, "bob", "bob", 900_000, 4800));
        let mut a = mk(11, "b1", "ann", 200_000, 96_000);
        a["gain"] = json!(0.5);
        l.push(a);
        l.push(mk(12, "b2", "ann", 296_000, 48_000));
    }
    r.song["next"] = json!(13);
    r.song["mine"] = json!(["s1", 1, 2, 11, 12]);
    r.jam_song(Some(ME), Some(req_of(&c)));
    let u = r.cmd(JamCmd::Undo);
    println!("undo sends {:?}; status {:?}", u.send, r.jam.vm().status);
    assert_eq!(u.send.len(), 1);
    assert!(u.send[0].to_string().contains("11") && u.send[0].to_string().contains("12"));
}
