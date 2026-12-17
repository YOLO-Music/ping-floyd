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

#[test]
fn an_edit_shows_at_once_goes_one_at_a_time_and_coalesces() {
    let (mut r, fx) = Room::new();
    assert_eq!(fx.send, vec![json!({ "t": "jam", "do": "open", "song": "s1" })]);
    assert!(matches!(fx.events[0], JamEvent::Engine(EngineCmd::SongLoad { .. })));

    let a = r.cmd(JamCmd::Op(
        json!({ "do": "clip", "track": 1, "clip": 2, "start": 4800 }),
    ));
    assert_eq!(clip(&r.shown(), 2)["start"], 4800, "predicted at once");
    assert_eq!(a.send.len(), 1);
    assert_eq!(a.send[0]["req"], 1);
    assert_eq!(a.send[0]["song"], "s1");
    assert!(
        matches!(a.events[..], [JamEvent::Engine(EngineCmd::SongPatch { .. })]),
        "a patch, not a reload"
    );

    // two more nudges wait behind it and become one
    assert!(
        r.cmd(JamCmd::Op(
            json!({ "do": "clip", "track": 1, "clip": 2, "start": 9600 })
        ))
        .send
        .is_empty()
    );
    assert!(
        r.cmd(JamCmd::Op(
            json!({ "do": "clip", "track": 1, "clip": 2, "start": 14400 })
        ))
        .send
        .is_empty()
    );
    assert_eq!(r.pending(), 2);
    assert_eq!(clip(&r.shown(), 2)["start"], 14400);

    // an older room: no req, the song from us is the ack; the coalesced op goes next
    clip_set(&mut r.song, 2, "start", json!(4800));
    let b = r.jam_song(Some(ME), None);
    assert_eq!(b.send.len(), 1);
    assert_eq!(b.send[0]["start"], 14400);
    assert_eq!(clip(&r.shown(), 2)["start"], 14400, "rebased on the room's song");
}

#[test]
fn req_echo_pipelines_and_batches_and_a_refusal_drops_its_op() {
    let (mut r, _) = Room::new();
    let a = r.cmd(JamCmd::Op(json!({ "do": "clip", "track": 1, "clip": 2, "gain": 0.5 })));
    clip_set(&mut r.song, 2, "gain", json!(0.5));
    r.jam_song(Some(ME), Some(req_of(&a)));
    // now 3 may fly at once, and several edits are one batch
    let b = r.cmd(JamCmd::Op(
        json!({ "do": "clip", "track": 1, "clip": 2, "fadeIn": 100 }),
    ));
    let c = r.cmd(JamCmd::Op(
        json!({ "do": "clip", "track": 1, "clip": 3, "fadeIn": 100 }),
    ));
    assert_eq!((b.send.len(), c.send.len()), (1, 1));
    let d = r.cmd(JamCmd::Ops(vec![
        json!({ "do": "clip", "track": 1, "clip": 2, "gain": 1 }),
        json!({ "do": "clip", "track": 1, "clip": 3, "gain": 1 }),
    ]));
    assert_eq!(d.send[0]["do"], "batch");
    assert_eq!(d.send[0]["ops"].as_array().unwrap().len(), 2);
    // the room refuses c's: only it goes, with the room's words
    let refusal = json!({ "t": "notice", "text": "Nope.", "req": c.send[0]["req"] });
    r.jam.frame(&refusal.to_string(), 100);
    assert_eq!(r.jam.vm().status.as_deref(), Some("Nope."));
    assert_eq!(r.pending(), 2);
    assert_eq!(clip(&r.shown(), 3).get("fadeIn"), None);
}

#[test]
fn someone_elses_edit_drops_a_waiting_op_that_no_longer_applies() {
    let (mut r, _) = Room::new();
    r.cmd(JamCmd::Op(json!({ "do": "clip", "track": 1, "clip": 2, "gain": 0.5 })));
    // queued behind it: a move of bob's take
    r.cmd(JamCmd::Op(
        json!({ "do": "clip", "track": 1, "clip": 3, "start": 200_000 }),
    ));
    // bob deletes his take meanwhile
    r.song["tracks"][0]["clips"]
        .as_array_mut()
        .unwrap()
        .retain(|c| c["id"] != 3);
    r.jam_song(Some(2), None);
    assert_eq!(
        r.jam.vm().status.as_deref(),
        Some("Your edit was dropped: That take is gone.")
    );
    assert_eq!(r.pending(), 1);
}

#[test]
fn undo_cancels_an_unsent_edit_and_sends_the_step_for_a_sent_one() {
    let (mut r, _) = Room::new();
    let a = r.cmd(JamCmd::Op(
        json!({ "do": "clip", "track": 1, "clip": 2, "start": 4800 }),
    ));
    r.cmd(JamCmd::Op(json!({ "do": "clip", "track": 1, "clip": 3, "gain": 2 })));
    // the second isn't sent yet: undo takes it back locally
    assert!(r.cmd(JamCmd::Undo).send.is_empty());
    assert_eq!(clip(&r.shown(), 3).get("gain"), None);
    assert!(r.jam.vm().open.as_ref().unwrap().can_redo);
    // the first lands; undo sends the edit back
    clip_set(&mut r.song, 2, "start", json!(4800));
    r.jam_song(Some(ME), Some(req_of(&a)));
    let u = r.cmd(JamCmd::Undo);
    assert_eq!(u.send[0]["do"], "clip");
    assert_eq!(u.send[0]["start"], 0);
    assert_eq!(clip(&r.shown(), 2)["start"], 0);
}

#[test]
fn a_split_undoes_as_a_join_and_redoes_as_a_split() {
    let (mut r, _) = Room::new();
    let s = r.cmd(JamCmd::Op(json!({ "do": "split", "track": 1, "clip": 2, "at": 48000 })));
    assert_eq!(clip(&r.shown(), 10)["start"], 48000);
    r.song = r.shown();
    r.song["mine"] = json!(["s1", 1, 2, 10]);
    r.jam_song(Some(ME), Some(req_of(&s)));
    let u = r.cmd(JamCmd::Undo);
    assert_eq!(u.send[0]["do"], "join");
    assert_eq!(u.send[0]["with"], 10);
    r.song = r.shown();
    r.jam_song(Some(ME), Some(req_of(&u)));
    let d = r.cmd(JamCmd::Redo);
    assert_eq!(d.send[0]["do"], "split");
    assert_eq!(d.send[0]["at"], 48000);
}

#[test]
fn a_lock_always_carries_its_tracks_and_offline_edits_wait() {
    let (mut r, _) = Room::new();
    let l = r.cmd(JamCmd::Lock {
        tracks: vec![],
        takes: 1,
    });
    assert_eq!(
        l.send[0],
        json!({ "t": "jam", "do": "lock", "song": "s1", "tracks": [], "takes": 1 })
    );
    r.jam.offline();
    assert!(
        r.cmd(JamCmd::Op(json!({ "do": "clip", "track": 1, "clip": 2, "gain": 1 })))
            .send
            .is_empty()
    );
    assert_eq!(r.jam.vm().status.as_deref(), Some("Offline: edits wait for the room."));
    assert!(r.jam.vm().open.as_ref().unwrap().offline);
    // back: the song is asked for again
    let back = r.jam.welcome(MemberId(ME), "ann", "ws://room", Vec::new(), 500);
    assert_eq!(back.send, vec![json!({ "t": "jam", "do": "open", "song": "s1" })]);
}

#[test]
fn the_rooms_rules_refuse_before_anything_is_sent() {
    let (mut r, _) = Room::new();
    let fx = r.cmd(JamCmd::Op(json!({ "do": "delclip", "track": 1, "clip": 3 })));
    assert!(fx.send.is_empty());
    assert_eq!(
        r.jam.vm().status.as_deref(),
        Some("Only whoever recorded it (or an admin) can delete a take.")
    );
}
