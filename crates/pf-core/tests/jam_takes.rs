//! The take journal and outbox (jam-next.md §2.1): a take survives the core dying mid-upload and goes up on the next
//! launch without a click; a crashed take is placed from its own file; a refusal waits its backoff.
#![cfg(not(target_arch = "wasm32"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::assert_is_empty, missing_docs)]

use std::path::{Path, PathBuf};

use pf_core::jam::files::{bounce_dir, cache_file, sidecar_file, take_file};
use pf_core::jam::pass::Pass;
use pf_core::jam::state::{Effects, JamCmd, JamEvent, JamState};
use pf_core::jam::take::{Sidecar, read_sidecar, write_sidecar};
use pf_core::jam::vm::Layout;
use pf_proto::MemberId;
use serde_json::{Value, json};

const ROOM: &str = "ws://127.0.0.1:8787/room/t";

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("pf-jam-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn song() -> Value {
    json!({ "id": "s1", "name": "Tune", "bpm": 120, "beats": 4, "by": "ann", "ts": 1, "changed": 1, "next": 5,
        "tracks": [{ "id": 1, "name": "Gtr", "by": "ann", "clips": [] }], "mine": ["s1", 1] })
}

/// A launch: the folder, the room, the song open.
fn launch(d: &Path, now: u64) -> (JamState, Effects) {
    let mut jam = JamState::default();
    jam.command(
        JamCmd::Init {
            dir: Some(d.to_owned()),
            layout: Layout::default(),
        },
        now,
    );
    let fx = jam.welcome(MemberId(1), "ann", ROOM, Vec::new(), now);
    (jam, fx)
}

fn sidecar(id: &str, done: bool) -> Sidecar {
    Sidecar {
        id: id.into(),
        room: ROOM.into(),
        song: "s1".into(),
        track: json!(1),
        start: 48_000,
        punch: None,
        strip: "g1".into(),
        ext: "wav".into(),
        dry: None,
        passes: Vec::new(),
        done,
        offline: false,
        join: None,
        ask: None,
    }
}

/// A 16-bit stereo WAV of `frames` frames, its sizes left 0 as a take cut off mid-write leaves them.
fn wav(p: &Path, frames: usize) {
    let mut b = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&[1, 0, 2, 0]);
    b.extend_from_slice(&48_000u32.to_le_bytes());
    b.extend_from_slice(&192_000u32.to_le_bytes());
    b.extend_from_slice(&[4, 0, 16, 0]);
    b.extend_from_slice(b"data\0\0\0\0");
    b.extend(std::iter::repeat_n(0u8, frames * 4));
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, b).unwrap();
}

fn uploads(fx: &Effects) -> Vec<&Value> {
    fx.send.iter().filter(|f| f["do"] == "upload").collect()
}

fn ticket(jam: &mut JamState, req: &Value, now: u64) -> (i64, PathBuf) {
    let fx = jam.frame(
        &json!({ "t": "jamTicket", "req": req, "ticket": "tk" }).to_string(),
        now,
    );
    match &fx.events[..] {
        [
            JamEvent::Upload {
                out,
                ticket,
                path,
                size,
                drive: None,
                url,
            },
        ] => {
            assert_eq!(ticket, "tk");
            assert_eq!(url, "http://127.0.0.1:8787/room/t/jam/tk");
            assert_eq!(*size, std::fs::metadata(path).unwrap().len());
            (*out, path.clone())
        }
        e => panic!("no upload: {e:?}"),
    }
}

/// The entry whose bytes go again with `ticket`, without asking.
fn sent_with(fx: &Effects, ticket: &str) -> (i64, PathBuf) {
    (fx.events.iter())
        .find_map(|e| match e {
            JamEvent::Upload {
                out, ticket: t, path, ..
            } if t == ticket => Some((*out, path.clone())),
            _ => None,
        })
        .unwrap()
}

#[test]
fn a_take_killed_mid_upload_goes_up_on_the_next_launch_without_a_click() {
    let d = dir("kill");
    let (mut a, _) = launch(&d, 1_000);
    a.command(JamCmd::Open("s1".into()), 1_000);
    a.frame(&json!({ "t": "jamSong", "song": song() }).to_string(), 1_000);
    a.command(JamCmd::TakeArmed(sidecar("t1", false)), 1_000);
    wav(&take_file(&d, "t1", "wav").unwrap(), 96_000);
    let fx = a.command(
        JamCmd::TakeDone {
            id: "t1".into(),
            passes: vec![Pass {
                start: 48_000.0,
                at: 0.0,
                length: 96_000.0,
            }],
        },
        2_000,
    );
    let up = uploads(&fx);
    assert_eq!(up.len(), 1, "{fx:?}");
    assert_eq!(
        (&up[0]["song"], &up[0]["track"], &up[0]["start"], &up[0]["length"]),
        (&json!("s1"), &json!(1), &json!(48_000.0), &json!(96_000.0))
    );
    let req = up[0]["req"].clone();
    ticket(&mut a, &req, 2_100);
    // the core dies with the bytes on their way
    drop(a);

    let (mut b, fx) = launch(&d, 9_000);
    assert!(uploads(&fx).is_empty(), "never a second ticket: {fx:?}");
    let (out, path) = sent_with(&fx, "tk");
    // the room took that ticket's bytes already, or forgot it: only then a new one is asked
    let fx = b.command(
        JamCmd::Uploaded {
            out,
            result: Err("That upload ticket was used, or is unknown.".into()),
        },
        9_050,
    );
    assert!(uploads(&fx).is_empty());
    let fx = b.tick(b.wake_at().unwrap());
    let up = uploads(&fx);
    assert_eq!(up.len(), 1, "asked again: {fx:?}");
    let (out2, _) = ticket(&mut b, &up[0]["req"].clone(), 19_100);
    assert_eq!(out2, out);
    assert_eq!(b.vm().transfers.len(), 1);
    b.command(
        JamCmd::Uploaded {
            out,
            result: Ok("blob1".into()),
        },
        9_500,
    );
    assert!(!path.exists());
    assert!(
        cache_file(&d, "blob1", "wav").unwrap().exists(),
        "kept in the cache under its blob"
    );
    assert!(!sidecar_file(&d, "t1").unwrap().exists());
    assert!(b.vm().transfers.is_empty());
    drop(b);

    // and never twice
    let (_c, fx) = launch(&d, 20_000);
    assert!(uploads(&fx).is_empty());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_crashed_take_is_placed_from_its_file_and_a_refusal_waits_its_backoff() {
    let d = dir("crash");
    std::fs::create_dir_all(&d).unwrap();
    // pf-host died mid-take: a sidecar never marked done, a WAV whose sizes were never written
    write_sidecar(&d, &sidecar("t2", false)).unwrap();
    wav(&take_file(&d, "t2", "wav").unwrap(), 24_000);
    let (mut a, fx) = launch(&d, 1_000);
    let up = uploads(&fx);
    assert_eq!(up.len(), 1);
    assert_eq!(
        (&up[0]["start"], &up[0]["length"]),
        (&json!(48_000.0), &json!(24_000.0))
    );
    // the room's upload ration: later, by itself
    let refusal = json!({ "t": "jamTicket", "req": up[0]["req"], "error": "Slow down." });
    assert!(uploads(&a.frame(&refusal.to_string(), 1_100)).is_empty());
    assert_eq!(a.wake_at(), Some(11_100));
    assert!(uploads(&a.tick(5_000)).is_empty());
    assert_eq!(uploads(&a.tick(11_100)).len(), 1);
    // a take stopped in the count-in never goes
    write_sidecar(&d, &sidecar("t3", false)).unwrap();
    wav(&take_file(&d, "t3", "wav").unwrap(), 100);
    drop(a);
    let (b, _) = launch(&d, 30_000);
    assert!(!take_file(&d, "t3", "wav").unwrap().exists());
    assert_eq!(b.vm().status.as_deref(), Some("Stopped before the take began."));
    let _ = std::fs::remove_dir_all(&d);
}

/// More than the room's 10 uploads a minute at once: all wait one minute, not each its own growing backoff.
#[test]
fn takes_over_the_rooms_uploads_a_minute_go_together_a_minute_later() {
    let d = dir("ration");
    std::fs::create_dir_all(&d).unwrap();
    for id in ["r1", "r2", "r3"] {
        write_sidecar(&d, &sidecar(id, false)).unwrap();
        wav(&take_file(&d, id, "wav").unwrap(), 24_000);
    }
    let (mut a, fx) = launch(&d, 1_000);
    let mut req = uploads(&fx)[0]["req"].clone();
    let mut now = 1_100;
    for _ in 0..3 {
        // the ration is spent again and again (a friend at the same address): the wait stays a minute
        let words = "Slow down: too many uploads this minute.";
        let refusal = json!({ "t": "jamTicket", "req": req, "error": words });
        assert!(
            uploads(&a.frame(&refusal.to_string(), now)).is_empty(),
            "the others would be refused too"
        );
        assert_eq!(a.wake_at(), Some(now + 60_000));
        assert!(uploads(&a.tick(now + 59_999)).is_empty());
        now += 60_000;
        req = uploads(&a.tick(now))[0]["req"].clone();
    }
    // then one after another, with no wait between them
    for left in (0..3).rev() {
        let (out, _) = ticket(&mut a, &req, now);
        let result = Ok(format!("blob{left}"));
        let fx = a.command(JamCmd::Uploaded { out, result }, now);
        assert_eq!(uploads(&fx).len(), usize::from(left > 0));
        if left > 0 {
            req = uploads(&fx)[0]["req"].clone();
        }
    }
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_kept_song_opens_offline_read_only_and_says_whats_new_since_you_closed_it() {
    let d = dir("offline");
    let (mut a, _) = launch(&d, 1_000);
    a.command(JamCmd::Open("s1".into()), 1_000);
    a.frame(&json!({ "t": "jamSong", "song": song() }).to_string(), 1_000);
    a.command(JamCmd::Close, 2_000);
    drop(a);

    // no room: this device's copy, read-only
    let mut b = JamState::default();
    b.command(
        JamCmd::Init {
            dir: Some(d.clone()),
            layout: Layout::default(),
        },
        3_000,
    );
    b.welcome(MemberId(1), "ann", ROOM, Vec::new(), 3_000);
    b.offline();
    b.command(JamCmd::Open("s1".into()), 3_000);
    let open = b.vm().open.clone().unwrap();
    assert!(open.offline);
    assert_eq!(open.song.unwrap()["name"], "Tune");
    b.command(JamCmd::Op(json!({ "do": "track", "track": 1, "gain": 0.5 })), 3_100);
    assert_eq!(b.vm().status.as_deref(), Some("Offline: edits wait for the room."));

    // back online, bob had added a take: it's news
    let fx = b.welcome(MemberId(1), "ann", ROOM, Vec::new(), 4_000);
    assert_eq!(fx.send[0], json!({ "t": "jam", "do": "open", "song": "s1" }));
    let mut s = song();
    s["changed"] = json!(3);
    s["tracks"][0]["clips"] = json!([{ "id": 6, "blob": "b9", "ext": "flac", "by": "bob", "size": 9, "ts": 3, "start": 0, "in": 0, "length": 4800 }]);
    let fx = b.frame(&json!({ "t": "jamSong", "song": s }).to_string(), 4_100);
    let news = &b.vm().open.as_ref().unwrap().news;
    assert_eq!(news.len(), 1);
    assert_eq!(news[0].by.as_deref(), Some("bob"));
    // and its file is fetched into the cache
    assert!(
        fx.events
            .iter()
            .any(|e| matches!(e, JamEvent::Fetch { file, url, .. } if file.blob == "b9" && url == "http://127.0.0.1:8787/room/t/jam/blob/b9?key=")),
        "{fx:?}"
    );
    // until it lands the view model says so (the screen looks at no disk), then not
    let coming = |b: &JamState| b.vm().open.as_ref().unwrap().coming.iter().cloned().collect::<Vec<_>>();
    assert_eq!(coming(&b), ["b9"]);
    let landed = cache_file(&d, "b9", "flac").unwrap();
    std::fs::create_dir_all(landed.parent().unwrap()).unwrap();
    std::fs::write(landed, b"x").unwrap();
    b.command(
        JamCmd::Fetched {
            blob: "b9".into(),
            ok: true,
        },
        4_200,
    );
    assert_eq!(coming(&b), Vec::<String>::new());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_song_never_opened_is_news_until_you_close_it() {
    let d = dir("never-opened");
    let (mut jam, _) = launch(&d, 1_000);
    let list = json!([{ "id": "s1", "name": "Tune", "bpm": 120, "beats": 4, "by": "bob",
        "ts": 1, "changed": 2, "trackCount": 0 }]);
    jam.list(serde_json::from_value(list.clone()).unwrap());
    assert!(jam.vm().songs[0].news);
    jam.command(JamCmd::Open("s1".into()), 1_000);
    let mut s = song();
    s["changed"] = json!(2);
    jam.frame(&json!({ "t": "jamSong", "song": s }).to_string(), 1_000);
    assert!(!jam.vm().songs[0].news, "the open one");
    jam.command(JamCmd::Close, 2_000);
    jam.list(serde_json::from_value(list).unwrap());
    assert!(!jam.vm().songs[0].news);
    let _ = std::fs::remove_dir_all(&d);
}

/// The cache keeps its cap on every write, not only on a room switch: a download past it evicts what no song open needs.
#[test]
fn a_download_past_the_cap_evicts_at_once() {
    let d = dir("cap");
    for b in ["old1", "old2"] {
        let p = cache_file(&d, b, "wav").unwrap();
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, vec![0u8; 600]).unwrap();
    }
    let (mut jam, _) = launch(&d, 0);
    jam.set_cache_cap(1_000);
    std::fs::write(cache_file(&d, "new", "wav").unwrap(), vec![0u8; 600]).unwrap();
    jam.command(
        JamCmd::Fetched {
            blob: "new".into(),
            ok: true,
        },
        10,
    );
    let left = ["old1", "old2", "new"]
        .iter()
        .filter(|b| cache_file(&d, b, "wav").unwrap().exists())
        .count();
    assert_eq!(left, 1, "back under 1,000 bytes");
    let _ = std::fs::remove_dir_all(&d);
}

/// #1245: a take onto a new track cut by a device reopen goes on in pieces; the piece after it waits for the take
/// before it to land, then for the room to show that take's new track, and goes onto it: one track, not two.
#[test]
fn a_piece_after_a_reopen_lands_on_the_new_track_the_take_before_it_made() {
    let d = dir("join");
    let (mut a, _) = launch(&d, 1_000);
    a.command(JamCmd::Open("s1".into()), 1_000);
    a.frame(&json!({ "t": "jamSong", "song": song() }).to_string(), 1_000);
    let piece = |id: &str, join: Option<&str>| Sidecar {
        track: Value::Null,
        join: join.map(str::to_owned),
        ask: None,
        ..sidecar(id, false)
    };
    let pass = |start: f64| {
        vec![Pass {
            start,
            at: 0.0,
            length: 48_000.0,
        }]
    };
    a.command(JamCmd::TakeArmed(piece("p1", None)), 1_000);
    a.command(JamCmd::TakeArmed(piece("p2", Some("p1"))), 1_000);
    for id in ["p1", "p2"] {
        wav(&take_file(&d, id, "wav").unwrap(), 48_000);
    }
    let fx = a.command(
        JamCmd::TakeDone {
            id: "p1".into(),
            passes: pass(48_000.0),
        },
        2_000,
    );
    let up = uploads(&fx);
    assert_eq!(
        (up.len(), up[0].get("track")),
        (1, None),
        "the first makes the new track: {fx:?}"
    );
    let req = up[0]["req"].clone();
    let fx = a.command(
        JamCmd::TakeDone {
            id: "p2".into(),
            passes: pass(144_000.0),
        },
        2_000,
    );
    assert!(uploads(&fx).is_empty(), "one at a time");
    let (out, _) = ticket(&mut a, &req, 2_100);
    let fx = a.command(
        JamCmd::Uploaded {
            out,
            result: Ok("b1".into()),
        },
        2_200,
    );
    assert!(uploads(&fx).is_empty(), "the room hasn't shown its track yet: {fx:?}");
    let mut s = song();
    s["tracks"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "id": 7, "name": "ann", "by": "ann", "clips": [{ "id": 8, "blob": "b1", "ext": "wav", "start": 48_000, "in": 0, "length": 48_000 }] }));
    a.frame(&json!({ "t": "jamSong", "song": s }).to_string(), 2_300);
    let fx = a.tick(3_200);
    let up = uploads(&fx);
    assert_eq!(up.len(), 1, "{fx:?}");
    assert_eq!((&up[0]["track"], &up[0]["start"]), (&json!(7), &json!(144_000.0)));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_take_recorded_over_a_take_goes_into_its_folder() {
    // also with its song left (← mid-take) before the take is written: this computer's copy has the folder
    for closed in [false, true] {
        let d = dir(if closed { "over-closed" } else { "over" });
        let (mut a, _) = launch(&d, 1_000);
        a.command(JamCmd::Open("s1".into()), 1_000);
        let mut s = song();
        s["tracks"][0]["clips"] = json!([
            { "id": 8, "blob": "b1", "ext": "wav", "start": 0, "in": 0, "length": 96_000 },
            { "id": 9, "blob": "b2", "ext": "wav", "start": 500_000, "in": 0, "length": 96_000 }
        ]);
        let track = s["tracks"][0]["id"].clone();
        a.frame(&json!({ "t": "jamSong", "song": s }).to_string(), 1_000);
        a.command(
            JamCmd::TakeArmed(Sidecar {
                track,
                ..sidecar("p1", false)
            }),
            1_000,
        );
        wav(&take_file(&d, "p1", "wav").unwrap(), 48_000);
        let passes = vec![Pass {
            start: 48_000.0,
            at: 0.0,
            length: 48_000.0,
        }];
        if closed {
            a.command(JamCmd::Close, 1_500);
        }
        let fx = a.command(
            JamCmd::TakeDone {
                id: "p1".into(),
                passes,
            },
            2_000,
        );
        assert_eq!(uploads(&fx)[0]["into"], json!(8), "{fx:?}");
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// A FLAC of `frames` frames as the engine leaves it cut off: STREAMINFO's length at byte 18, whole frames after.
fn flac(p: &Path, frames: u64) {
    let mut b = vec![0u8; 18];
    b.extend_from_slice(&((48_000u64 << 44) | (1 << 41) | (23 << 36) | frames).to_be_bytes());
    b.extend(std::iter::repeat_n(0u8, 64));
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, b).unwrap();
}

fn beside(p: &Path, ext: &str) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(format!(".{ext}"));
    s.into()
}

/// #1363's review: a take whose length can't be read was deleted as "Stopped before the take began."
#[test]
fn a_take_whose_length_cant_be_read_is_never_deleted() {
    let d = dir("unreadable");
    std::fs::create_dir_all(&d).unwrap();
    let take = |id: &str, ext: &str| {
        let s = Sidecar {
            ext: ext.into(),
            ..sidecar(id, false)
        };
        write_sidecar(&d, &s).unwrap();
        take_file(&d, id, ext).unwrap()
    };
    // no `.done` and no `.rec`, but its header says how long it is: placed where it started
    let plain = take("t7", "flac");
    flac(&plain, 30_000);
    // seconds of audio whose header says 0, with the engine's `.rec`; and a WAV with no header
    let zero = take("t8", "flac");
    flac(&zero, 0);
    let mut b = std::fs::read(&zero).unwrap();
    b.resize(200_000, 1);
    std::fs::write(&zero, b).unwrap();
    let rec =
        json!({ "at": 48_480, "head": 0, "frames": 0, "latency": 480.0, "cycle": null, "dropped": 0, "error": null });
    std::fs::write(beside(&zero, "rec"), rec.to_string()).unwrap();
    let junk = take("t9", "wav");
    std::fs::write(&junk, vec![1u8; 5_000]).unwrap();
    // and an armed take whose file never got past its header goes, as before
    let empty = take("ta", "flac");
    flac(&empty, 0);

    let (b, fx) = launch(&d, 1_000);
    let up = uploads(&fx);
    assert_eq!(
        (up.len(), &up[0]["start"], &up[0]["length"]),
        (1, &json!(48_000.0), &json!(30_000.0)),
        "{fx:?}"
    );
    for (id, p) in [("t8", &zero), ("t9", &junk)] {
        assert!(p.exists() && sidecar_file(&d, id).unwrap().exists(), "{id} is kept");
    }
    assert!(beside(&zero, "rec").exists(), "with its place");
    assert!(!empty.exists());
    drop(b);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_flac_take_cut_off_with_the_app_is_placed_by_what_the_engine_kept() {
    let d = dir("flac-quit");
    std::fs::create_dir_all(&d).unwrap();
    let flac_take = |id: &str| {
        let s = Sidecar {
            ext: "flac".into(),
            ..sidecar(id, false)
        };
        write_sidecar(&d, &s).unwrap();
        take_file(&d, id, "flac").unwrap()
    };
    // open (its `.rec`): tapped at 48 000 with 480 of latency, 30 000 whole frames on disk
    let open = flac_take("t4");
    flac(&open, 30_000);
    let rec =
        json!({ "at": 48_480, "head": 0, "frames": 0, "latency": 480.0, "cycle": null, "dropped": 0, "error": null });
    std::fs::write(beside(&open, "rec"), rec.to_string()).unwrap();
    // closed (its `.done`), but the app quit before landing it
    let closed = flac_take("t5");
    flac(&closed, 99);
    let done = json!({ "at": 96_000, "head": 0, "frames": 24_000, "latency": 0.0, "cycle": null, "dropped": 0, "error": null });
    std::fs::write(beside(&closed, "done"), done.to_string()).unwrap();
    // never tapped (`null`): dropped
    let never = flac_take("t6");
    flac(&never, 30_000);
    std::fs::write(beside(&never, "rec"), "null").unwrap();

    let (b, fx) = launch(&d, 1_000);
    let up = uploads(&fx); // one at a time: the first, then the next once it lands
    assert_eq!(
        (&up[0]["start"], &up[0]["length"]),
        (&json!(48_000.0), &json!(30_000.0)),
        "{fx:?}"
    );
    let s = read_sidecar(&sidecar_file(&d, "t5").unwrap()).unwrap();
    assert!(s.done);
    assert_eq!(
        s.passes,
        vec![Pass {
            start: 96_000.0,
            at: 0.0,
            length: 24_000.0
        }]
    );
    assert!(!never.exists());
    assert_eq!(b.vm().status.as_deref(), Some("Stopped before the take began."));
    for p in [&open, &closed] {
        assert!(!beside(p, "rec").exists() && !beside(p, "done").exists());
    }
    let _ = std::fs::remove_dir_all(&d);
}

fn fetched(fx: &Effects) -> Vec<String> {
    let blob = |e: &JamEvent| match e {
        JamEvent::Fetch { file, .. } => Some(file.blob.clone()),
        _ => None,
    };
    fx.events.iter().filter_map(blob).collect()
}

/// A region with an uploaded dry take (#476) flipped to Dry on a computer that never had it: the take as it is plays
/// until the dry file has downloaded, then the dry one does. The dry file isn't fetched with the song.
#[test]
fn an_uploaded_dry_take_downloads_when_first_asked_for() {
    let d = dir("drydown");
    let (mut a, _) = launch(&d, 1_000);
    a.command(JamCmd::Open("s1".into()), 1_000);
    let mut s = song();
    s["tracks"][0]["clips"] = json!([{ "id": 2, "blob": "wet", "ext": "wav", "by": "bob", "start": 0, "in": 0,
        "length": 480, "dry": { "key": "k", "blob": "drb", "ext": "flac", "size": 9, "by": "bob" } }]);
    let fx = a.frame(&json!({ "t": "jamSong", "song": s }).to_string(), 1_000);
    assert_eq!(fetched(&fx), ["wet"]);
    let fx = a.command(
        JamCmd::Fetched {
            blob: "wet".into(),
            ok: true,
        },
        1_100,
    );
    assert!(fetched(&fx).is_empty(), "never with the song");
    let fx = a.command(JamCmd::Dry(vec![json!(2)]), 1_200);
    assert_eq!(fetched(&fx), ["drb"]);
    let fx = a.command(
        JamCmd::Fetched {
            blob: "drb".into(),
            ok: true,
        },
        1_300,
    );
    let plan = format!("{:?}", fx.events);
    let cached = cache_file(&d, "drb", "flac").unwrap();
    assert!(
        plan.contains(&format!("{:?}", cached.to_string_lossy())),
        "the plan follows: {plan}"
    );
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_dry_take_uploads_once_and_its_file_stays() {
    let d = dir("dryup");
    let (mut a, _) = launch(&d, 1_000);
    a.command(JamCmd::Open("s1".into()), 1_000);
    a.frame(&json!({ "t": "jamSong", "song": song() }).to_string(), 1_000);
    let fx = a.command(JamCmd::UploadDry("k".into()), 1_100);
    assert!(fx.send.is_empty());
    assert_eq!(a.vm().status.as_deref(), Some("That dry take isn't on this computer."));
    let dry = pf_core::jam::files::dry_file(&d, "k", "flac").unwrap();
    std::fs::create_dir_all(dry.parent().unwrap()).unwrap();
    std::fs::write(&dry, b"fLaC-bytes").unwrap();
    let fx = a.command(JamCmd::UploadDry("k".into()), 1_200);
    let ask = fx.send.iter().find(|f| f["do"] == "dry").expect("asked");
    assert_eq!(
        (&ask["song"], &ask["key"], &ask["ext"], &ask["size"]),
        (&json!("s1"), &json!("k"), &json!("flac"), &json!(10))
    );
    assert!(a.command(JamCmd::UploadDry("k".into()), 1_300).send.is_empty(), "once");
    let (out, path) = ticket(&mut a, &ask["req"].clone(), 1_400);
    assert_eq!(path, dry);
    a.command(
        JamCmd::Uploaded {
            out,
            result: Ok("blob1".into()),
        },
        1_500,
    );
    assert!(dry.exists(), "the local dry take stays");
    assert!(a.vm().transfers.is_empty());
    // a refusal is final: no row left to ask again
    let fx = a.command(JamCmd::UploadDry("k".into()), 2_000);
    let req = fx.send.iter().find(|f| f["do"] == "dry").expect("asked")["req"].clone();
    a.frame(
        &json!({ "t": "jamTicket", "req": req, "error": "That dry take is uploaded already." }).to_string(),
        2_100,
    );
    assert!(a.vm().transfers.is_empty() && dry.exists());
    let _ = std::fs::remove_dir_all(&d);
}

/// Bounce files are named by ids that count from 1 in each song: an older one goes only from this room's and song's
/// own folder, and only once it no longer waits to upload.
#[test]
fn a_new_bounce_clears_only_its_own_songs_older_ones_that_dont_wait() {
    let d = dir("bounces");
    let (mut a, _) = launch(&d, 1_000);
    a.command(JamCmd::Open("s1".into()), 1_000);
    a.frame(&json!({ "t": "jamSong", "song": song() }).to_string(), 1_000);
    let mine = bounce_dir(&d, ROOM, "s1");
    let other = bounce_dir(&d, ROOM, "s2");
    assert_ne!(mine, bounce_dir(&d, "ws://127.0.0.1:8787/room/u", "s1"));
    let made = |folder: &Path, name: &str| {
        std::fs::create_dir_all(folder).unwrap();
        std::fs::write(folder.join(name), b"x").unwrap();
        folder.join(name)
    };
    let (theirs, gone) = (made(&other, "1_1.1.a.wav"), made(&mine, "1_1.1.a.wav"));
    let another_region = made(&mine, "1_11.1.a.wav");
    let bounce = |jam: &mut JamState, path: &Path, v: f64| {
        let job = pf_core::jam::pass::BounceJob {
            track: json!(1),
            clip: json!(1),
            v,
            name: "Bass".into(),
            kind: "bass".into(),
            notes: Vec::new(),
            length: 48_000.0,
        };
        let path = path.to_owned();
        jam.command(
            JamCmd::Bounce {
                path,
                job,
                tail: 0.0,
                end: 48_000.0,
            },
            2_000,
        );
    };
    let first = made(&mine, "1_1.2.b.wav");
    bounce(&mut a, &first, 2.0);
    assert!(!gone.exists(), "an older one of this region that waits for nothing");
    assert!(theirs.exists() && another_region.exists());
    let second = made(&mine, "1_1.3.c.wav");
    bounce(&mut a, &second, 3.0);
    assert!(first.exists(), "it still waits to upload");
    assert!(second.exists() && theirs.exists());
    let _ = std::fs::remove_dir_all(&d);
}

// ---- "Upload takes: ask each time" (#1515) ----

/// A finished take of the recording `rec` on track 1, with a dry copy, its files on disk.
fn asked(d: &Path, jam: &mut JamState, id: &str, rec: &str, now: u64) -> Effects {
    let mut s = sidecar(id, false);
    s.ask = Some(rec.into());
    s.dry = Some(id.into());
    jam.command(JamCmd::TakeArmed(s), now);
    wav(&take_file(d, id, "wav").unwrap(), 96_000);
    wav(&dry(d, id), 96_000);
    finished(jam, id, now)
}

fn finished(jam: &mut JamState, id: &str, now: u64) -> Effects {
    let passes = vec![Pass {
        start: 48_000.0,
        at: 0.0,
        length: 96_000.0,
    }];
    jam.command(JamCmd::TakeDone { id: id.into(), passes }, now)
}

fn dry(d: &Path, id: &str) -> PathBuf {
    pf_core::jam::files::dry_file(d, id, "flac").unwrap()
}

fn open(d: &Path, now: u64, song: &Value) -> JamState {
    let (mut jam, _) = launch(d, now);
    jam.command(JamCmd::Open("s1".into()), now);
    jam.frame(&json!({ "t": "jamSong", "song": song }).to_string(), now);
    jam
}

fn answer(jam: &mut JamState, rec: &str, upload: bool, now: u64) -> Effects {
    let recording = rec.into();
    jam.command(JamCmd::Answer { recording, upload }, now)
}

/// The take's file, its dry copy and its sidecar.
fn files(d: &Path, id: &str) -> [bool; 3] {
    [
        take_file(d, id, "wav").unwrap().exists(),
        dry(d, id).exists(),
        sidecar_file(d, id).unwrap().exists(),
    ]
}

/// The bytes of the upload just asked for land as `blob`; what goes next.
fn land(jam: &mut JamState, fx: &Effects, blob: &str, now: u64) -> Effects {
    let ask = fx.send.iter().find(|f| f["do"] == "upload" || f["do"] == "dry");
    let (out, _) = ticket(jam, &ask.expect("asked")["req"].clone(), now);
    let result = Ok(blob.into());
    jam.command(JamCmd::Uploaded { out, result }, now)
}

/// The room refuses what was just asked for with `error`.
fn refuse(jam: &mut JamState, fx: &Effects, error: &str, now: u64) -> Effects {
    let req = uploads(fx)[0]["req"].clone();
    jam.frame(
        &json!({ "t": "jamTicket", "req": req, "error": error }).to_string(),
        now,
    )
}

#[test]
#[allow(clippy::many_single_char_names)] // dir, launch, effects: as the tests above
fn an_asked_take_waits_through_a_restart_and_nothing_goes_up() {
    let d = dir("ask-wait");
    let mut a = open(&d, 1_000, &song());
    let fx = asked(&d, &mut a, "t1", "r1", 2_000);
    assert!(
        fx.send.iter().all(|f| f["do"] != "upload" && f["do"] != "dry"),
        "{fx:?}"
    );
    let fx = a.command(JamCmd::Unlock, 2_000);
    assert!(
        fx.send.iter().any(|f| f["do"] == "unlock"),
        "the lock is let go: {fx:?}"
    );
    assert!(uploads(&a.tick(10_000_000)).is_empty());
    assert!(a.vm().transfers.is_empty(), "not on its way up");
    let w = &a.vm().waiting;
    assert_eq!((w.len(), w[0].id.as_str(), w[0].song.as_str()), (1, "r1", "s1"));
    let t = &w[0].takes[0];
    assert_eq!((&t.track, t.start, t.length), (&Some(json!(1)), 48_000.0, 96_000.0));
    assert!(
        std::path::Path::new(&t.path) == take_file(&d, "t1", "wav").unwrap() && !t.over,
        "it plays from its file: {t:?}"
    );
    // a second strip of the same recording, cut off by a crash before it was finished: still one question
    let mut s = sidecar("t2", false);
    s.ask = Some("r1".into());
    s.track = json!(null);
    a.command(JamCmd::TakeArmed(s), 3_000);
    wav(&take_file(&d, "t2", "wav").unwrap(), 96_000);
    drop(a);

    let (mut b, fx) = launch(&d, 9_000);
    assert!(uploads(&fx).is_empty(), "{fx:?}");
    assert!(uploads(&b.tick(20_000_000)).is_empty());
    assert_eq!(b.vm().waiting.len(), 1);
    assert_eq!(b.vm().waiting[0].takes.len(), 2);
    assert_eq!(files(&d, "t1"), [true, true, true]);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn upload_sends_the_take_and_then_its_dry_copy() {
    let d = dir("ask-up");
    let mut a = open(&d, 1_000, &song());
    asked(&d, &mut a, "t1", "r1", 2_000);
    drop(a);
    let mut b = open(&d, 3_000, &song());
    let fx = answer(&mut b, "r1", true, 4_000);
    let up = uploads(&fx);
    assert_eq!(up.len(), 1, "{fx:?}");
    assert_eq!((&up[0]["track"], &up[0]["dry"]), (&json!(1), &json!({ "key": "t1" })));
    assert!(b.vm().waiting.is_empty());
    let fx = land(&mut b, &fx, "blob1", 5_000);
    let next = fx.send.iter().find(|f| f["do"] == "dry").expect("the dry copy follows");
    assert_eq!((&next["key"], &next["song"]), (&json!("t1"), &json!("s1")));
    land(&mut b, &fx, "blob2", 6_000);
    assert!(b.vm().transfers.is_empty());
    assert!(cache_file(&d, "blob1", "wav").unwrap().exists());
    assert_eq!(
        files(&d, "t1"),
        [false, true, false],
        "the local dry file stays, as ever"
    );
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn discard_removes_the_recording_and_only_that_one() {
    let d = dir("ask-discard");
    let mut a = open(&d, 1_000, &song());
    asked(&d, &mut a, "t1", "r1", 2_000);
    asked(&d, &mut a, "t2", "r2", 2_000);
    assert_eq!(a.vm().waiting.len(), 2);
    let fx = answer(&mut a, "r1", false, 3_000);
    assert!(uploads(&fx).is_empty());
    assert_eq!(files(&d, "t1"), [false, false, false]);
    assert_eq!(files(&d, "t2"), [true, true, true]);
    drop(a);
    let (b, fx) = launch(&d, 9_000);
    assert!(uploads(&fx).is_empty());
    assert_eq!(b.vm().waiting.len(), 1);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn an_old_outbox_entry_and_an_old_sidecar_still_upload() {
    let d = dir("ask-old");
    drop(launch(&d, 1_000));
    let path = take_file(&d, "t1", "wav").unwrap();
    wav(&path, 96_000);
    wav(&take_file(&d, "t2", "wav").unwrap(), 96_000);
    let old = json!({ "take": "t1", "song": "s1", "ext": "wav", "path": path,
        "msg": { "start": 0.0, "in": 0.0, "length": 96000.0, "ext": "wav", "size": 384_044 } });
    pf_core::jam::db::JamDb::open(Some(&d.join("jam.db")))
        .unwrap()
        .push_out(ROOM, "take", &old, 0)
        .unwrap();
    let side = json!({ "id": "t2", "room": ROOM, "song": "s1", "track": 1, "start": 0, "punch": null, "strip": "g1",
        "ext": "wav", "dry": null, "passes": [], "done": false, "offline": false });
    std::fs::write(sidecar_file(&d, "t2").unwrap(), side.to_string()).unwrap();
    let (mut a, fx) = launch(&d, 9_000);
    assert_eq!(uploads(&fx).len(), 1, "{fx:?}");
    let fx = land(&mut a, &fx, "blob1", 9_100);
    assert_eq!(uploads(&fx).len(), 1, "{fx:?}");
    assert!(a.vm().waiting.is_empty());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_take_recorded_without_asking_goes_while_an_older_one_still_waits() {
    let d = dir("ask-back");
    let mut a = open(&d, 1_000, &song());
    asked(&d, &mut a, "t1", "r1", 2_000);
    a.command(JamCmd::TakeArmed(sidecar("t2", false)), 3_000);
    wav(&take_file(&d, "t2", "wav").unwrap(), 96_000);
    let fx = finished(&mut a, "t2", 3_000);
    assert_eq!(uploads(&fx).len(), 1, "{fx:?}");
    land(&mut a, &fx, "blob2", 3_100);
    assert_eq!(a.vm().waiting.len(), 1);
    assert_eq!(files(&d, "t1"), [true, true, true]);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_waiting_take_whose_track_went_lands_on_a_new_one_and_says_so() {
    let d = dir("ask-track");
    let mut a = open(&d, 1_000, &song());
    asked(&d, &mut a, "t1", "r1", 2_000);
    let fx = answer(&mut a, "r1", true, 3_000);
    let fx = refuse(&mut a, &fx, "That track is gone.", 3_100);
    assert_eq!(uploads(&fx).len(), 1, "{fx:?}");
    assert_eq!(uploads(&fx)[0].get("track"), None);
    let said = a.vm().status.clone().unwrap();
    assert!(said.contains("onto a new one"), "{said}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_waiting_take_never_folds_into_what_was_recorded_there_since() {
    let d = dir("ask-over");
    let mut a = open(&d, 1_000, &song());
    asked(&d, &mut a, "t1", "r1", 2_000);
    let mut since = song();
    since["tracks"][0]["clips"] =
        json!([{ "id": 4, "by": "bob", "start": 48_000, "length": 96_000, "in": 0, "blob": "b" }]);
    a.frame(&json!({ "t": "jamSong", "song": since }).to_string(), 3_000);
    let fx = answer(&mut a, "r1", true, 4_000);
    assert_eq!(uploads(&fx)[0].get("into"), None, "a region of its own");
    // one recorded over a region that was already there joins its folder, unless that's gone
    let d2 = dir("ask-into");
    let mut b = open(&d2, 1_000, &since);
    asked(&d2, &mut b, "t1", "r1", 2_000);
    let fx = answer(&mut b, "r1", true, 3_000);
    assert_eq!(uploads(&fx)[0]["into"], json!(4));
    let fx = refuse(&mut b, &fx, "That take is gone.", 3_100);
    assert_eq!(uploads(&fx)[0].get("into"), None, "{fx:?}");
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(&d2);
}

#[test]
fn a_waiting_take_whose_song_went_is_kept_and_says_so() {
    let d = dir("ask-song");
    let mut a = open(&d, 1_000, &song());
    asked(&d, &mut a, "t1", "r1", 2_000);
    let fx = answer(&mut a, "r1", true, 3_000);
    refuse(&mut a, &fx, "That song is gone.", 3_100);
    let said = a.vm().status.clone().unwrap();
    assert!(said.starts_with("Your take wasn't saved"), "{said}");
    assert_eq!(a.vm().transfers.len(), 1, "with Retry, Save to a file and Discard");
    assert_eq!(files(&d, "t1"), [true, true, true]);
    let id = a.vm().transfers[0].id.parse().unwrap();
    a.command(JamCmd::Discard(id), 4_000);
    assert_eq!(files(&d, "t1"), [false, false, false], "its dry copy goes with it");
    let _ = std::fs::remove_dir_all(&d);
}

/// #672: making, filling and moving a group's volume are each one undo step, sent as the room's ops.
#[test]
fn group_changes_undo_and_redo_as_one_step_each() {
    let d = dir("groups");
    let (mut a, _) = launch(&d, 1_000);
    a.command(JamCmd::Open("s1".into()), 1_000);
    let t = |id: u32| json!({ "id": id, "name": "t", "gain": 1, "clips": [] });
    let s = json!({ "id": "s1", "next": 4, "tracks": [t(1), t(2), t(3)], "mine": [] });
    a.frame(&json!({ "t": "jamSong", "song": s }).to_string(), 1_000);
    let song = |a: &JamState| {
        serde_json::from_str::<Value>(&a.vm().open.as_ref().unwrap().song.as_ref().unwrap().to_string()).unwrap()
    };
    let ids = |v: &Value| {
        v["tracks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["id"].clone())
            .collect::<Vec<_>>()
    };
    a.command(JamCmd::Op(json!({ "do": "group", "tracks": [3, 1] })), 1_100);
    let made = song(&a);
    assert_eq!(
        made["groups"],
        json!([{ "id": 4, "name": "Group", "color": 0, "tracks": [1, 3] }])
    );
    assert_eq!(ids(&made), [json!(1), json!(3), json!(2)]);
    a.command(JamCmd::Undo, 1_200);
    assert!(song(&a).get("groups").is_none());
    assert_eq!(ids(&song(&a)), [json!(1), json!(2), json!(3)]);
    a.command(JamCmd::Redo, 1_300);
    assert_eq!(song(&a)["groups"], made["groups"]);
    let vol = |g: f64| {
        JamCmd::Ops(vec![
            json!({ "do": "track", "track": 1, "gain": g, "group": 4 }),
            json!({ "do": "track", "track": 3, "gain": g, "group": 4 }),
        ])
    };
    a.command(vol(0.5), 5_000);
    a.command(vol(0.25), 5_100);
    let gains = |v: &Value| {
        v["tracks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["gain"].as_f64().unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(gains(&song(&a)), [0.25, 0.25, 1.0]);
    a.command(JamCmd::Undo, 5_200);
    assert_eq!(gains(&song(&a)), [1.0, 1.0, 1.0], "one drag, one step");
    a.command(JamCmd::Undo, 5_300);
    assert!(song(&a).get("groups").is_none(), "then the group itself");
    let _ = std::fs::remove_dir_all(&d);
}

/// `t1` recorded and waiting in the jam folder `d`, before a launch.
fn recorded(d: &Path) {
    std::fs::create_dir_all(d).unwrap();
    write_sidecar(d, &sidecar("t1", false)).unwrap();
    wav(&take_file(d, "t1", "wav").unwrap(), 96_000);
}

/// Another room: its own state, over the same jam folder.
fn other_room(d: &Path, now: u64) -> JamState {
    let mut b = JamState::default();
    b.command(
        JamCmd::Init {
            dir: Some(d.to_owned()),
            layout: Layout::default(),
        },
        now,
    );
    b.welcome(MemberId(1), "ann", "ws://127.0.0.1:8787/room/other", Vec::new(), now);
    b
}

/// A take whose bytes are on their way while I look at another room and come back: it lands once.
#[test]
fn a_take_that_lands_while_im_in_another_room_never_goes_again() {
    let d = dir("switch");
    recorded(&d);
    let (mut a, fx) = launch(&d, 1_000);
    let (out, _) = ticket(&mut a, &uploads(&fx)[0]["req"].clone(), 1_100);
    // the old room's state is gone, the app's upload goes on and lands
    drop(a);
    let mut b = other_room(&d, 2_000);
    let result = Ok("blob1".into());
    b.command(JamCmd::Uploaded { out, result }, 2_500);
    assert!(cache_file(&d, "blob1", "wav").unwrap().exists());
    drop(b);
    let (c, fx) = launch(&d, 3_000);
    assert!(fx.send.iter().all(|f| f["do"] != "upload"), "{fx:?}");
    assert!(!fx.events.iter().any(|e| matches!(e, JamEvent::Upload { .. })));
    assert!(c.vm().transfers.is_empty());
    let _ = std::fs::remove_dir_all(&d);
}

/// Back in the room while the first upload is still going: the same ticket again, so the room keeps one copy.
#[test]
fn a_take_still_on_its_way_after_a_room_switch_goes_with_the_same_ticket() {
    let d = dir("switch-back");
    recorded(&d);
    let (mut a, fx) = launch(&d, 1_000);
    ticket(&mut a, &uploads(&fx)[0]["req"].clone(), 1_100);
    drop(a);
    let mut b = other_room(&d, 2_000);
    // a failure there says nothing of ours is in the room
    let result = Err("Couldn't reach the room.".into());
    b.command(JamCmd::Uploaded { out: 1, result }, 2_500);
    drop(b);
    let (mut c, fx) = launch(&d, 3_000);
    assert!(uploads(&fx).is_empty(), "no second ticket: {fx:?}");
    let (out, _) = sent_with(&fx, "tk");
    let result = Err("That upload is still on its way.".into());
    c.command(JamCmd::Uploaded { out, result }, 3_100);
    let fx = c.tick(c.wake_at().unwrap());
    sent_with(&fx, "tk");
    let _ = std::fs::remove_dir_all(&d);
}

/// A Drive upload that ended elsewhere isn't the room's until it confirms it: the row and its session stay.
#[test]
#[allow(clippy::many_single_char_names)]
fn a_drive_upload_that_ends_in_another_room_is_still_confirmed() {
    let d = dir("switch-drive");
    recorded(&d);
    let (mut a, fx) = launch(&d, 1_000);
    let req = uploads(&fx)[0]["req"].clone();
    let t = json!({ "t": "jamTicket", "req": req, "ticket": "tk", "drive": "https://drive/session" });
    let fx = a.frame(&t.to_string(), 1_100);
    let (out, path) = sent_with(&fx, "tk");
    drop(a);
    let mut b = other_room(&d, 2_000);
    let result = Ok("driveid".into());
    b.command(JamCmd::Uploaded { out, result }, 2_500);
    assert!(path.exists(), "kept until the room has it");
    drop(b);
    let (_c, fx) = launch(&d, 3_000);
    assert!(fx.events.iter().any(|e| matches!(
        e,
        JamEvent::Upload { ticket, drive: Some(s), .. } if ticket == "tk" && s == "https://drive/session"
    )));
    let _ = std::fs::remove_dir_all(&d);
}

/// The track went while the bytes were on their way: the ticket was for that place, so a new one is asked.
#[test]
fn a_take_whose_track_went_asks_a_new_ticket() {
    let d = dir("track-gone");
    recorded(&d);
    let (mut a, fx) = launch(&d, 1_000);
    let (out, _) = ticket(&mut a, &uploads(&fx)[0]["req"].clone(), 1_100);
    let result = Err("That track is gone.".into());
    let fx = a.command(JamCmd::Uploaded { out, result }, 1_200);
    let up = uploads(&fx);
    assert_eq!(up.len(), 1, "{fx:?}");
    assert!(up[0].get("track").is_none());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_full_song_is_said_at_once_and_retry_sends_the_take_again() {
    let d = dir("full");
    recorded(&d);
    let (mut a, fx) = launch(&d, 1_000);
    let words = "A song holds 16 tracks. Delete one first.";
    refuse(&mut a, &fx, words, 1_100);
    assert_eq!(a.vm().transfers[0].error.as_deref(), Some(words));
    assert!(a.vm().status.as_deref().unwrap().contains("kept on this computer"));
    let out = a.vm().transfers[0].id.parse().unwrap();
    assert_eq!(uploads(&a.command(JamCmd::Retry(out), 2_000)).len(), 1);
    assert!(a.vm().transfers[0].error.is_none());
    let _ = std::fs::remove_dir_all(&d);
}

/// Any other refusal shows after a few tries and still goes again; the room's rations never do.
#[test]
fn a_refusal_that_keeps_coming_is_said() {
    for (i, (words, says)) in [
        ("Audio goes on an audio track: this one plays an instrument.", true),
        ("Slow down.", false),
    ]
    .into_iter()
    .enumerate()
    {
        let d = dir(&format!("again{i}"));
        recorded(&d);
        let (mut a, mut fx) = launch(&d, 1_000);
        let mut now = 1_100;
        for n in 1..=5 {
            refuse(&mut a, &fx, words, now);
            let error = a.vm().transfers[0].error.clone();
            assert_eq!(error.as_deref(), (says && n > 2).then_some(words), "try {n}");
            now = a.wake_at().unwrap();
            fx = a.tick(now);
        }
        // the user's Retry doesn't wait the backoff out
        refuse(&mut a, &fx, words, now);
        let out = a.vm().transfers[0].id.parse().unwrap();
        assert_eq!(uploads(&a.command(JamCmd::Retry(out), now + 1)).len(), 1);
        let _ = std::fs::remove_dir_all(&d);
    }
}

#[test]
fn an_upload_that_cant_be_read_is_kept_and_said_and_the_others_go() {
    let d = dir("bad-row");
    recorded(&d);
    let (a, _) = launch(&d, 1_000);
    drop(a);
    let sql = rusqlite::Connection::open(d.join("jam.db")).unwrap();
    let bad = "INSERT INTO jam_outbox (room, kind, payload, tries, next_at) VALUES ('r', 'file', '{half', 0, 0)";
    sql.execute(bad, []).unwrap();
    drop(sql);
    let (a, fx) = launch(&d, 2_000);
    assert_eq!(uploads(&fx).len(), 1, "{fx:?}");
    assert!(
        a.vm().status.as_deref().unwrap().contains("1 upload(s)"),
        "{:?}",
        a.vm().status
    );
    drop(a);
    let db = pf_core::jam::db::JamDb::open(Some(&d.join("jam.db"))).unwrap();
    assert_eq!(db.unread_out().unwrap(), 1, "never deleted");
    let _ = std::fs::remove_dir_all(&d);
}

/// A file dropped on a track the room hasn't answered for yet waits for its id, which a friend's may have taken; and if
/// the track never comes, the file goes on a new one.
#[test]
fn a_file_for_a_track_still_on_its_way_waits_for_its_real_id() {
    for refused in [false, true] {
        let d = dir(&format!("guess-{refused}"));
        let mut s = song();
        let mut a = open(&d, 1_000, &s);
        let fx = a.command(JamCmd::Op(json!({ "do": "addtrack" })), 2_000);
        let req = fx.send[0]["req"].clone();
        let path = d.join("riff.wav");
        wav(&path, 48_000);
        let import = JamCmd::Import {
            song: "s1".into(),
            path,
            ext: "wav".into(),
            name: "Riff".into(),
            start: 0.0,
            length: 48_000.0,
            track: Some(json!(5)),
        };
        assert!(uploads(&a.command(import, 2_100)).is_empty(), "5 is a guess");
        let track = |id: u32, by: &str| json!({ "id": id, "name": "T", "by": by, "clips": [] });
        let tracks = s["tracks"].as_array_mut().unwrap();
        tracks.push(track(5, "bob"));
        let fx = if refused {
            let no = json!({ "t": "notice", "req": req, "text": "A song holds 16 tracks. Delete one first." });
            a.frame(&no.to_string(), 2_200)
        } else {
            tracks.push(track(6, "ann"));
            s["next"] = json!(7);
            let ack = json!({ "t": "jamSong", "song": s, "from": 1, "req": req });
            a.frame(&ack.to_string(), 2_200)
        };
        let up = uploads(&fx);
        assert_eq!(up.len(), 1, "{fx:?}");
        assert_eq!(up[0].get("track"), (!refused).then_some(&json!(6)));
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// Quit while a file waits for a track the room hasn't answered for.
#[test]
fn a_quit_before_the_track_is_answered_never_puts_the_file_on_a_friends() {
    let d = dir("guess-quit");
    let mut s = song();
    let mut a = open(&d, 1_000, &s);
    a.command(JamCmd::Op(json!({ "do": "addtrack" })), 2_000);
    let path = d.join("riff.wav");
    wav(&path, 48_000);
    let import = JamCmd::Import {
        song: "s1".into(),
        path,
        ext: "wav".into(),
        name: "Riff".into(),
        start: 0.0,
        length: 48_000.0,
        track: Some(json!(5)),
    };
    assert!(uploads(&a.command(import, 2_100)).is_empty());
    drop(a);
    s["tracks"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "id": 5, "name": "T", "by": "bob", "clips": [] }));
    s["next"] = json!(6);
    let (_b, fx) = launch(&d, 9_000);
    let up = uploads(&fx);
    assert_ne!(up[0].get("track"), Some(&json!(5)), "bob's track");
}

/// A take armed on a guessed track (the view waits, so none should be): never on a friend's.
#[test]
fn a_take_armed_on_a_guess_goes_on_a_new_track() {
    let d = dir("guess-take");
    let mut s = song();
    let mut a = open(&d, 1_000, &s);
    let fx = a.command(JamCmd::Op(json!({ "do": "addtrack" })), 2_000);
    let req = fx.send[0]["req"].clone();
    let mut sc = sidecar("t1", false);
    sc.track = json!(5);
    a.command(JamCmd::TakeArmed(sc), 2_100);
    wav(&take_file(&d, "t1", "wav").unwrap(), 96_000);
    let tracks = s["tracks"].as_array_mut().unwrap();
    tracks.push(json!({ "id": 5, "name": "T", "by": "bob", "clips": [] }));
    tracks.push(json!({ "id": 6, "name": "T", "by": "ann", "clips": [] }));
    s["next"] = json!(7);
    a.frame(
        &json!({ "t": "jamSong", "song": s, "from": 1, "req": req }).to_string(),
        2_200,
    );
    let fx = finished(&mut a, "t1", 3_000);
    assert_eq!(uploads(&fx)[0].get("track"), None);
}

/// The room left (not the app quit) while a file waits for a guessed track, and joined again.
#[test]
fn a_room_left_before_the_track_is_answered_never_puts_the_file_on_a_friends() {
    let d = dir("guess-leave");
    let s = song();
    let mut a = open(&d, 1_000, &s);
    a.command(JamCmd::Op(json!({ "do": "addtrack" })), 2_000);
    let path = d.join("riff.wav");
    wav(&path, 48_000);
    let import = JamCmd::Import {
        song: "s1".into(),
        path,
        ext: "wav".into(),
        name: "Riff".into(),
        start: 0.0,
        length: 48_000.0,
        track: Some(json!(5)),
    };
    assert!(uploads(&a.command(import, 2_100)).is_empty());
    a.reset();
    let fx = a.welcome(MemberId(1), "ann", ROOM, Vec::new(), 3_000);
    let up = uploads(&fx);
    assert_eq!((up.len(), up[0].get("track")), (1, None));
}

/// A rebounce of a region that's gone has no place any more: it isn't tried for ever.
#[test]
fn a_rebounce_of_a_region_thats_gone_is_dropped() {
    let d = dir("rebounce-gone");
    let mut a = open(&d, 1_000, &song());
    let path = d.join("re.wav");
    wav(&path, 48_000);
    let re = JamCmd::Rebounce {
        song: "s1".into(),
        path,
        track: json!(1),
        into: json!(77),
        start: 0.0,
        length: 48_000.0,
        dry: None,
    };
    let req = uploads(&a.command(re, 2_000))[0]["req"].clone();
    let no = json!({ "t": "jamTicket", "req": req, "error": "That take is gone." });
    a.frame(&no.to_string(), 2_100);
    assert_eq!(a.vm().transfers, []);
    assert!(uploads(&a.tick(9_000_000)).is_empty());
}
