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

/// #676: an undo puts a whole note list back, so it never goes over notes someone else changed since.
#[test]
fn undoing_a_notes_edit_never_overwrites_anothers_notes() {
    let (mut r, _) = Room::new();
    let (old, mine, theirs) = (
        json!([0, 480, 60, 100]),
        json!([0, 480, 62, 100]),
        json!([0, 480, 72, 100]),
    );
    clip_set(&mut r.song, 2, "notes", old.clone());
    clip_set(&mut r.song, 2, "v", json!(1));
    r.jam_song(None, None);
    let a = r.cmd(JamCmd::Op(
        json!({ "do": "clip", "track": 1, "clip": 2, "notes": mine, "ifv": 1 }),
    ));
    clip_set(&mut r.song, 2, "notes", mine.clone());
    clip_set(&mut r.song, 2, "v", json!(2));
    r.jam_song(Some(ME), Some(req_of(&a)));
    // their change may still be on its way: the undo says which notes it was made on, so the room can refuse it
    let u = r.cmd(JamCmd::Undo);
    assert_eq!((&u.send[0]["notes"], &u.send[0]["ifv"]), (&old, &json!(2)));
    let redo_of = req_of(&u);
    clip_set(&mut r.song, 2, "notes", old);
    clip_set(&mut r.song, 2, "v", json!(3));
    r.jam_song(Some(ME), Some(redo_of));
    // once their change is here, redo says so and sends nothing
    clip_set(&mut r.song, 2, "notes", theirs.clone());
    clip_set(&mut r.song, 2, "v", json!(4));
    r.jam_song(Some(ME + 1), None);
    assert!(r.cmd(JamCmd::Redo).send.is_empty());
    assert_eq!(
        status(&r),
        Some("Someone changed that take since: nothing to undo there.")
    );
    assert_eq!(clip(&r.shown(), 2)["notes"], theirs);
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
        json!({ "t": "jam", "do": "lock", "song": "s1", "tracks": [], "takes": 1, "req": 1 })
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
    assert_eq!(back.send[0], json!({ "t": "jam", "do": "open", "song": "s1" }));
    assert_eq!(
        back.send[1]["do"], "lock",
        "the lock, unanswered when we dropped, is asked for again"
    );
    assert_eq!(back.send[2]["t"], "time", "and a round of the room clock starts");
}

#[test]
fn no_takes_ask_for_no_lock() {
    let (mut r, _) = Room::new();
    let l = r.cmd(JamCmd::Lock {
        tracks: vec![],
        takes: 0,
    });
    assert!(l.send.is_empty(), "{:?}", l.send);
}

#[test]
fn a_reconnect_asks_for_our_record_lock_again() {
    let (mut r, _) = Room::new();
    r.cmd(JamCmd::Lock {
        tracks: vec![],
        takes: 2,
    });
    let me: pf_proto::Member =
        serde_json::from_value(json!({ "id": ME, "name": "ann", "admin": false, "voice": false, "rec": "s1" }))
            .unwrap();
    r.jam.roster(&[me], 100);
    r.jam.offline();
    let back = r.jam.welcome(MemberId(ME), "ann", "ws://room", Vec::new(), 500);
    let lock = back.send.iter().find(|m| m["do"] == "lock").expect("asked again");
    assert_eq!((&lock["song"], &lock["takes"]), (&json!("s1"), &json!(2)));
}

#[test]
fn a_lock_lost_over_a_reconnect_leaves_the_take_ours_until_it_stops() {
    let (mut r, _) = Room::new();
    r.cmd(JamCmd::Lock {
        tracks: vec![],
        takes: 1,
    });
    let me = |rec: Value| -> pf_proto::Member {
        serde_json::from_value(json!({ "id": ME, "name": "ann", "admin": false, "voice": false, "rec": rec })).unwrap()
    };
    r.jam.roster(&[me(json!("s1"))], 100);
    r.jam.offline();
    r.jam.welcome(MemberId(ME), "ann", "ws://room", Vec::new(), 500);
    r.jam.roster(&[me(Value::Null)], 600); // refused: someone else has it
    assert_eq!(
        r.jam.my_take().as_deref(),
        Some("s1"),
        "still recording, so still muted"
    );
    r.cmd(JamCmd::Unlock);
    assert_eq!(r.jam.my_take(), None);
}

#[test]
fn a_lock_granted_late_or_under_a_new_id_keeps_the_take_and_a_refused_one_never_starts_it() {
    let member = |id: u32, rec: Value| -> pf_proto::Member {
        serde_json::from_value(json!({ "id": id, "name": "ann", "admin": false, "voice": false, "rec": rec })).unwrap()
    };
    let lock = || JamCmd::Lock {
        tracks: vec![],
        takes: 1,
    };
    // refused outright: never ours
    let (mut r, _) = Room::new();
    r.cmd(lock());
    r.jam.roster(&[member(ME, Value::Null)], 100);
    assert_eq!(r.jam.my_take(), None);

    // the socket drops before the answer, and we come back as someone new: asked again, granted late
    r.jam.offline();
    let back = r.jam.welcome(MemberId(ME + 1), "ann", "ws://room", Vec::new(), 500);
    assert!(back.send.iter().any(|m| m["do"] == "lock"), "{:?}", back.send);
    r.jam.roster(&[member(ME + 1, json!("s1"))], 600);
    assert_eq!(r.jam.my_take().as_deref(), Some("s1"));

    // another id again: the roster without our lock doesn't end the take, and it's asked for again
    r.jam.offline();
    let again = r.jam.welcome(MemberId(ME + 2), "ann", "ws://room", Vec::new(), 900);
    assert!(again.send.iter().any(|m| m["do"] == "lock"));
    r.jam.roster(&[member(ME + 2, Value::Null)], 1000);
    assert_eq!(
        r.jam.my_take().as_deref(),
        Some("s1"),
        "no open mic between welcome and grant"
    );
    r.cmd(JamCmd::Unlock);
    assert_eq!(r.jam.my_take(), None);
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

// ---- the #961 review's findings, one test each ----

fn op(clip: u32, k: &str, v: Value) -> JamCmd {
    let mut o = json!({ "do": "clip", "track": 1, "clip": clip });
    o[k] = v;
    JamCmd::Op(o)
}

fn status(r: &Room) -> Option<&str> {
    r.jam.vm().status.as_deref()
}

/// The room echoes req from the first ack on.
fn echoing() -> Room {
    let (mut r, _) = Room::new();
    let a = r.cmd(op(2, "gain", json!(0.5)));
    clip_set(&mut r.song, 2, "gain", json!(0.5));
    r.jam_song(Some(ME), Some(req_of(&a)));
    r
}

/// 1: a relayed song whose take has an empty comp, while my trim of it waits: refused, never a panic.
#[test]
fn a_hostile_comp_refuses_the_trim_instead_of_panicking() {
    let (mut r, _) = Room::new();
    r.cmd(op(2, "gain", json!(0.5)));
    r.cmd(JamCmd::Op(
        json!({ "do": "clip", "track": 1, "clip": 2, "start": 4800, "in": 4800, "length": 48000 }),
    ));
    clip_set(&mut r.song, 2, "comp", json!([]));
    clip_set(
        &mut r.song,
        2,
        "lanes",
        json!([{ "blob": "b1", "start": 0, "length": 96000 }]),
    );
    r.jam_song(Some(2), None);
    assert_eq!(status(&r), Some("Your edit was dropped: That take is gone."));
}

/// 2: the write budget spent: the room refuses an edit with a ticket; it's dropped and the queue moves on.
#[test]
fn an_edit_refused_by_ticket_is_dropped_and_the_next_goes() {
    let (mut r, _) = Room::new();
    let a = r.cmd(op(2, "gain", json!(0.5)));
    assert!(r.cmd(op(3, "gain", json!(0.5))).send.is_empty());
    let words = "Slow down: your connection has saved a lot in this room today.";
    let fx = r.jam.frame(
        &json!({ "t": "jamTicket", "req": a.send[0]["req"], "error": words }).to_string(),
        100,
    );
    assert_eq!(status(&r), Some(words));
    assert_eq!(fx.send.len(), 1, "the next edit goes");
    assert_eq!(fx.send[0]["clip"], 3);
    assert_eq!(clip(&r.shown(), 2).get("gain"), None);
}

/// 3: five nudges, the last four coalesced and unsent: each undo takes back one nudge, never all four.
#[test]
fn undo_of_a_coalesced_nudge_takes_back_only_that_nudge() {
    let (mut r, _) = Room::new();
    for i in 1..=5 {
        r.cmd(op(2, "start", json!(i * 4800)));
    }
    assert_eq!(r.pending(), 2);
    for i in (1..=4).rev() {
        r.cmd(JamCmd::Undo);
        assert_eq!(clip(&r.shown(), 2)["start"], i * 4800, "undo back to nudge {i}");
    }
    assert_eq!(status(&r), None);
}

/// 4: a move then a left-edge trim of the same take stay two ops: merged, the trim would be applied to the unmoved clip.
#[test]
fn a_move_and_a_trim_are_not_merged() {
    let (mut r, _) = Room::new();
    r.cmd(op(3, "gain", json!(0.5)));
    r.cmd(op(2, "start", json!(9600)));
    r.cmd(JamCmd::Op(
        json!({ "do": "clip", "track": 1, "clip": 2, "start": 14400, "in": 4800, "length": 48000 }),
    ));
    assert_eq!(r.pending(), 3);
    // the same fields do merge
    r.cmd(JamCmd::Op(
        json!({ "do": "clip", "track": 1, "clip": 2, "start": 19200, "in": 9600, "length": 43200 }),
    ));
    assert_eq!(r.pending(), 3);
}

/// 5: every jam frame spends the ration, which is counted over 11 s; a "Slow down" puts the op back to go again.
#[test]
fn the_ration_counts_every_jam_frame_with_a_margin_and_slow_down_retries() {
    let (mut r, _) = Room::new();
    r.now = 1_000;
    for _ in 0..19 {
        r.jam.command(JamCmd::Unlock, r.now);
    }
    let a = r.jam.command(op(2, "gain", json!(0.5)), r.now);
    assert_eq!(a.send.len(), 1, "the 20th frame");
    clip_set(&mut r.song, 2, "gain", json!(0.5));
    r.jam_song(Some(ME), Some(req_of(&a)));
    assert!(
        r.jam.command(op(3, "gain", json!(0.5)), r.now).send.is_empty(),
        "the ration is spent"
    );
    assert_eq!(r.jam.wake_at(), Some(12_000), "11 s after the first");
    assert!(r.jam.tick(11_000).send.is_empty(), "not at 10 s: no margin there");
    let b = r.jam.tick(12_000);
    assert_eq!(b.send.len(), 1);
    // the room says slow down anyway: the op waits a second and goes again, same req
    let slow = json!({ "t": "notice", "text": "Slow down: too many jam changes at once.", "req": b.send[0]["req"] });
    assert!(r.jam.frame(&slow.to_string(), 12_100).send.is_empty());
    assert_eq!(r.pending(), 1);
    assert_eq!(r.jam.wake_at(), Some(13_100));
    let again = r.jam.tick(13_100);
    assert_eq!(again.send[0]["req"], b.send[0]["req"]);
    assert_eq!(clip(&r.shown(), 3)["gain"], 0.5, "never dropped");
}

/// 6a: a refused edit's undo step goes: the next undo is the edit before it.
#[test]
fn a_refused_edit_leaves_no_undo_step() {
    let mut r = echoing();
    let b = r.cmd(op(2, "start", json!(4800)));
    r.jam.frame(
        &json!({ "t": "notice", "text": "Nope.", "req": b.send[0]["req"] }).to_string(),
        r.now,
    );
    let u = r.cmd(JamCmd::Undo);
    assert_eq!(u.send[0]["gain"], 1, "the gain edit is undone");
}

/// 6b, 6c: an undo refused here (a friend's lock) or by the room stays undoable.
#[test]
fn a_refused_undo_stays_on_the_undo_stack() {
    let mut r = echoing();
    let bob = |rec: Option<&str>| -> Vec<pf_proto::Member> {
        let mut m = json!({ "id": 2, "name": "bob", "voice": false, "admin": false });
        if let Some(s) = rec {
            m["rec"] = json!(s);
            m["recTracks"] = json!([1]);
        }
        vec![serde_json::from_value(m).unwrap()]
    };
    r.jam.roster(&bob(Some("s1")), r.now);
    assert!(r.cmd(JamCmd::Undo).send.is_empty());
    assert_eq!(status(&r), Some("bob is recording on “Gtr”: wait for the take."));
    assert!(r.jam.vm().open.as_ref().unwrap().can_undo);
    r.jam.roster(&bob(None), r.now);
    let u = r.cmd(JamCmd::Undo);
    assert_eq!(u.send[0]["gain"], 1);
    // the room refuses it: still undoable
    r.jam.frame(
        &json!({ "t": "notice", "text": "Nope.", "req": u.send[0]["req"] }).to_string(),
        r.now,
    );
    assert!(r.jam.vm().open.as_ref().unwrap().can_undo);
    assert_eq!(r.cmd(JamCmd::Undo).send[0]["gain"], 1);
}

/// 7: edits still waiting when the song closes or another opens go anyway, to their own song.
#[test]
fn unsent_edits_go_after_the_song_closes() {
    let (mut r, _) = Room::new();
    let a = r.cmd(op(2, "gain", json!(0.5)));
    r.cmd(op(3, "gain", json!(0.5)));
    r.cmd(JamCmd::Open("s2".into()));
    r.cmd(JamCmd::Close);
    clip_set(&mut r.song, 2, "gain", json!(0.5));
    let fx = r.jam_song(Some(ME), Some(req_of(&a)));
    assert_eq!(fx.send.len(), 1);
    assert_eq!((&fx.send[0]["song"], &fx.send[0]["clip"]), (&json!("s1"), &json!(3)));
}

/// 8: before the room echoes req, a notice that isn't a refusal, or a song from me that isn't my op's change, leaves
/// the op in flight.
#[test]
fn only_refusal_words_and_my_ops_own_change_settle_an_op_before_req() {
    let (mut r, _) = Room::new();
    r.cmd(op(2, "gain", json!(0.5)));
    r.jam.frame(
        &json!({ "t": "notice", "text": "bob turned on the clip buffer." }).to_string(),
        50,
    );
    assert_eq!(r.pending(), 1);
    // my take landed (a new clip): not the gain change
    r.song["tracks"][0]["clips"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "id": 9, "blob": "b9", "ext": "flac", "by": "ann", "size": 1, "ts": 2, "start": 0, "in": 0, "length": 4800 }));
    r.jam_song(Some(ME), None);
    assert_eq!(r.pending(), 1);
    assert_eq!(clip(&r.shown(), 2)["gain"], 0.5);
    // the room's words: its refusal
    r.jam
        .frame(&json!({ "t": "notice", "text": "That take is gone." }).to_string(), 60);
    assert_eq!(r.pending(), 0);
}

/// 9: what my waiting split made is mine: its right half deletes before the room's `mine` says so.
#[test]
fn a_part_my_split_made_is_mine_before_the_ack() {
    let (mut r, _) = Room::new();
    r.cmd(JamCmd::Op(json!({ "do": "split", "track": 1, "clip": 2, "at": 48000 })));
    r.cmd(JamCmd::Op(json!({ "do": "delclip", "track": 1, "clip": 10 })));
    assert_eq!(status(&r), None);
    assert_eq!(r.pending(), 2);
}

/// 11: a relayed song past any room's limits isn't taken.
#[test]
fn a_song_past_the_rooms_limits_is_not_taken() {
    let (mut r, _) = Room::new();
    let clips: Vec<Value> = (0..20_000)
        .map(|i| json!({ "id": 100 + i, "blob": "b1", "ext": "flac", "start": i * 10, "in": 0, "length": 10 }))
        .collect();
    r.song["tracks"][0]["clips"] = Value::Array(clips);
    let fx = r.jam_song(Some(2), None);
    assert!(fx.events.is_empty());
    assert_eq!(
        status(&r),
        Some("This song is bigger than a room lets a song be, so it isn't shown.")
    );
    assert_eq!(r.shown()["tracks"][0]["clips"].as_array().unwrap().len(), 2);
}

/// The song with a second, empty track (id 4) on top of `song()`.
fn two_tracks(r: &mut Room) {
    r.song["tracks"].as_array_mut().unwrap().push(
        json!({ "id": 4, "name": "Bass", "by": "ann", "gain": 1, "pan": 0, "stereo": true, "mute": false, "clips": [] }),
    );
    r.jam_song(None, None);
}

fn on_track(s: &Value, track: usize) -> Vec<Value> {
    s["tracks"][track]["clips"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].clone())
        .collect()
}

#[test]
fn a_move_to_another_track_undoes_and_redoes_with_its_start() {
    let (mut r, _) = Room::new();
    two_tracks(&mut r);
    let s = r.cmd(JamCmd::Op(
        json!({ "do": "clip", "track": 1, "clip": 2, "start": 48000, "to": 4 }),
    ));
    assert_eq!(on_track(&r.shown(), 0), [json!(3)]);
    assert_eq!(on_track(&r.shown(), 1), [json!(2)]);
    assert_eq!(r.shown()["tracks"][1]["clips"][0]["start"], 48000);
    r.song = r.shown();
    r.jam_song(Some(ME), Some(req_of(&s)));
    let u = r.cmd(JamCmd::Undo);
    assert_eq!(
        (
            u.send[0]["track"].clone(),
            u.send[0]["to"].clone(),
            u.send[0]["start"].clone()
        ),
        (json!(4), json!(1), json!(0))
    );
    r.song = r.shown();
    r.jam_song(Some(ME), Some(req_of(&u)));
    assert_eq!(on_track(&r.shown(), 1), Vec::<Value>::new());
    let d = r.cmd(JamCmd::Redo);
    assert_eq!(
        (
            d.send[0]["track"].clone(),
            d.send[0]["to"].clone(),
            d.send[0]["start"].clone()
        ),
        (json!(1), json!(4), json!(48000))
    );
}

#[test]
fn a_copy_shares_the_file_and_undoes_as_a_delete_and_redoes_as_a_copy() {
    let (mut r, _) = Room::new();
    two_tracks(&mut r);
    let s = r.cmd(JamCmd::Op(
        json!({ "do": "copy", "track": 1, "clip": 2, "start": 200_000, "to": 4 }),
    ));
    let made = r.shown();
    assert_eq!(on_track(&made, 1), [json!(10)]);
    assert_eq!(
        made["tracks"][1]["clips"][0]["blob"], "b1",
        "the same file: nothing uploaded"
    );
    assert_eq!(made["next"], 11);
    r.song = made;
    r.song["mine"] = json!(["s1", 1, 2, 10]); // a copy keeps its maker: deleting it is for them
    r.jam_song(Some(ME), Some(req_of(&s)));
    let u = r.cmd(JamCmd::Undo);
    assert_eq!(
        (
            u.send[0]["do"].clone(),
            u.send[0]["track"].clone(),
            u.send[0]["clip"].clone()
        ),
        (json!("delclip"), json!(4), json!(10))
    );
    r.song = r.shown();
    r.jam_song(Some(ME), Some(req_of(&u)));
    assert_eq!(on_track(&r.shown(), 1), Vec::<Value>::new());
    let d = r.cmd(JamCmd::Redo);
    assert_eq!(d.send[0]["do"], "copy");
    assert_eq!(
        (
            d.send[0]["track"].clone(),
            d.send[0]["clip"].clone(),
            d.send[0]["to"].clone(),
            d.send[0]["start"].clone()
        ),
        (json!(1), json!(2), json!(4), json!(200_000))
    );
}

/// #1387: an empty region drawn on is two steps, each back and again, though a friend's region took the guessed id.
#[test]
fn an_empty_midi_region_undoes_as_a_delete_and_redoes_with_its_notes() {
    let (mut r, _) = Room::new();
    let track = json!({ "id": 4, "name": "Keys", "by": "ann", "gain": 1, "pan": 0, "stereo": true, "mute": false,
        "sound": { "kind": "keys" }, "clips": [] });
    r.song["tracks"].as_array_mut().unwrap().push(track);
    r.jam_song(None, None);
    let make = json!({ "do": "midi", "track": 4, "start": 96_000, "length": 96_000, "notes": [] });
    let s = r.cmd(JamCmd::Op(make));
    let region = |id: u32, by: &str| json!({ "id": id, "by": by, "ts": 1, "start": 96_000, "in": 0, "length": 96_000, "notes": [], "v": 1, "stale": true });
    // bob's landed first
    r.song["tracks"][1]["clips"] = json!([region(10, "bob")]);
    r.song["next"] = json!(11);
    r.jam_song(Some(2), None);
    r.song["tracks"][1]["clips"] = json!([region(10, "bob"), region(11, "ann")]);
    r.song["next"] = json!(12);
    r.song["mine"] = json!(["s1", 1, 2, 11]);
    r.jam_song(Some(ME), Some(req_of(&s)));
    let draw = json!({ "do": "clip", "track": 4, "clip": 11, "notes": [0, 480, 60, 100], "ifv": 1 });
    let mut last = r.cmd(JamCmd::Op(draw));
    let mut acked = |r: &mut Room, c: JamCmd| {
        r.song = r.shown();
        r.jam_song(Some(ME), Some(req_of(&last)));
        last = r.cmd(c);
        last.send[0].clone()
    };
    let u = acked(&mut r, JamCmd::Undo);
    assert_eq!(
        (&u["do"], &u["clip"], &u["notes"]),
        (&json!("clip"), &json!(11), &json!([]))
    );
    let u = acked(&mut r, JamCmd::Undo);
    assert_eq!((&u["do"], &u["clip"]), (&json!("delclip"), &json!(11)));
    assert_eq!(on_track(&r.shown(), 1), [json!(10)], "bob's stays");
    let d = acked(&mut r, JamCmd::Redo);
    assert_eq!(
        (&d["do"], &d["track"], &d["start"]),
        (&json!("midi"), &json!(4), &json!(96_000))
    );
    r.song = r.shown();
    r.song["mine"] = json!(["s1", 1, 2, 12]);
    r.jam_song(Some(ME), Some(d["req"].as_u64().unwrap()));
    let d = r.cmd(JamCmd::Redo).send[0].clone();
    assert_eq!(
        (&d["do"], &d["clip"], &d["notes"]),
        (&json!("clip"), &json!(12), &json!([0, 480, 60, 100]))
    );
}

#[test]
fn a_take_that_ends_offline_leaves_no_lock_behind() {
    let (mut r, _) = Room::new();
    r.cmd(JamCmd::Lock {
        tracks: vec![],
        takes: 1,
    });
    let me = |rec: Value| -> pf_proto::Member {
        serde_json::from_value(json!({ "id": ME, "name": "ann", "admin": false, "voice": false, "rec": rec })).unwrap()
    };
    r.jam.roster(&[me(json!("s1"))], 100);
    assert_eq!(r.jam.my_take().as_deref(), Some("s1"));
    r.jam.offline();
    r.cmd(JamCmd::Unlock);
    assert_eq!(r.jam.vm().status, None, "nothing over what the take itself says");
    assert_eq!(
        r.jam.my_take(),
        None,
        "let go here at once: a take's voice mute ends with it"
    );
    // the room may have carried the old lock over: it's told again, and never asked for it
    let back = r.jam.welcome(MemberId(ME), "ann", "ws://room", Vec::new(), 500);
    assert!(back.send.iter().any(|m| m["do"] == "unlock"));
    assert!(!back.send.iter().any(|m| m["do"] == "lock"));
    // once a roster shows it gone, it isn't sent again
    r.jam.roster(&[me(Value::Null)], 600);
    r.jam.offline();
    let again = r.jam.welcome(MemberId(ME), "ann", "ws://room", Vec::new(), 900);
    assert!(!again.send.iter().any(|m| m["do"] == "unlock"));
}

#[test]
fn a_track_move_is_one_undo_step() {
    let (mut r, _) = Room::new();
    two_tracks(&mut r);
    let ids = |s: &Value| {
        s["tracks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["id"].clone())
            .collect::<Vec<_>>()
    };
    let was = ids(&r.shown());
    let mut moved = was.clone();
    let last = moved.pop().unwrap();
    moved.insert(0, last);
    let s = r.cmd(JamCmd::Op(json!({ "do": "order", "tracks": moved })));
    r.song = r.shown();
    r.jam_song(Some(ME), Some(req_of(&s)));
    let u = r.cmd(JamCmd::Undo);
    assert_eq!((u.send[0]["do"].as_str(), ids(&r.shown())), (Some("order"), was));
    r.song = r.shown();
    r.jam_song(Some(ME), Some(req_of(&u)));
    r.cmd(JamCmd::Redo);
    assert_eq!(ids(&r.shown()), moved);
}

#[test]
fn a_friends_drag_is_drawn_until_they_let_go_leave_or_go_quiet() {
    let (mut r, _) = Room::new();
    let ann: pf_proto::Member =
        serde_json::from_value(json!({ "id": 2, "name": "bob", "admin": false, "voice": false })).unwrap();
    r.jam.roster(std::slice::from_ref(&ann), 100);
    let at = json!([{ "track": 1, "start": 48_000, "length": 96_000 }]);
    let drag = |r: &mut Room, song: &str, at: &Value, now: u64| {
        let f = json!({ "t": "jamDrag", "id": 2, "song": song, "at": at });
        r.jam.frame(&f.to_string(), now);
        r.jam
            .vm()
            .drags
            .iter()
            .map(|d| (d.name.clone(), d.at.len()))
            .collect::<Vec<_>>()
    };
    let one = vec![("bob".to_owned(), 1)];
    assert_eq!(drag(&mut r, "s2", &at, 1_000), [], "another song's");
    assert_eq!(drag(&mut r, "s1", &at, 1_000), one);
    assert_eq!(drag(&mut r, "s1", &json!([]), 1_100), [], "let go");
    assert_eq!(drag(&mut r, "s1", &at, 2_000), one);
    assert!(r.jam.wake_at().is_some_and(|t| t <= 4_000));
    r.jam.tick(3_999);
    assert_eq!(r.jam.vm().drags.len(), 1);
    r.jam.tick(4_000);
    assert!(r.jam.vm().drags.is_empty(), "2 s of silence");
    drag(&mut r, "s1", &at, 5_000);
    r.jam.roster(&[], 5_100);
    assert!(r.jam.vm().drags.is_empty(), "they left");
    // ours go out for the open song
    let fx = r.cmd(JamCmd::Drag(vec![pf_proto::JamDragAt {
        track: 1,
        start: 0,
        length: 5,
    }]));
    assert_eq!(
        fx.send,
        [json!({ "t": "jamDrag", "song": "s1", "at": [{ "track": 1, "start": 0, "length": 5 }] })]
    );
}

/// #1589: an older room's songs carry no `req`, and with the song closed my own landing take was taken for the answer to
/// the edit still in flight.
#[test]
fn with_the_song_closed_an_older_rooms_landing_take_is_not_my_edits_answer() {
    let (mut r, _) = Room::new();
    r.cmd(JamCmd::Op(
        json!({ "do": "clip", "track": 1, "clip": 2, "start": 4800 }),
    ));
    assert!(
        r.cmd(JamCmd::Op(json!({ "do": "clip", "track": 1, "clip": 2, "gain": 0.5 })))
            .send
            .is_empty()
    );
    r.cmd(JamCmd::Close);
    // my take lands before the room has my move
    let mut take = r.song["tracks"][0]["clips"][1].clone();
    take["id"] = json!(900);
    r.song["tracks"][0]["clips"].as_array_mut().unwrap().push(take);
    assert!(r.jam_song(Some(ME), None).send.is_empty(), "not the move's answer");
    // the real one is: the next edit goes, also with the song open again meanwhile
    r.cmd(JamCmd::Open("s1".into()));
    clip_set(&mut r.song, 2, "start", json!(4800));
    let b = r.jam_song(Some(ME), None);
    assert_eq!(b.send.len(), 1);
    assert_eq!(b.send[0]["gain"], 0.5);
}
