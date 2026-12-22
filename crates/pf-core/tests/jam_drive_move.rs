//! Move N takes to Google Drive (#1007) and a refused take's Save to a file / Discard, through the outbox: one file at a
//! time (ticket, Drive PUT, `uploaded`), the cached file renamed to its Drive id, Cancel after the file under way,
//! takes on someone else's locked track skipped.
#![cfg(not(target_arch = "wasm32"))]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::assert_is_empty,
    clippy::needless_pass_by_value,
    missing_docs
)]

use std::path::{Path, PathBuf};

use pf_core::jam::files::{cache_file, dry_file};
use pf_core::jam::state::{Effects, JamCmd, JamEvent, JamState};
use pf_core::jam::vm::Layout;
use pf_proto::{Member, MemberId};
use serde_json::{Value, json};

const ROOM: &str = "ws://127.0.0.1:8787/room/t";
const DRIVE: &str = "https://www.googleapis.com/upload/drive/v3/files?uploadType=resumable&upload_id=x";

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("pf-move-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn clip(id: u32, blob: &str) -> Value {
    json!({ "id": id, "by": "ann", "blob": blob, "ext": "wav", "start": 0, "in": 0, "length": 4800 })
}

/// Track 1 has two stored takes and one on the Drive; track 2, which bob is recording on, one stored take.
fn song(t1: Vec<Value>) -> Value {
    json!({ "id": "s1", "name": "Tune", "bpm": 120, "beats": 4, "by": "ann", "ts": 1, "changed": 1, "next": 9,
        "tracks": [
            { "id": 1, "name": "Gtr", "by": "ann", "clips": t1 },
            { "id": 2, "name": "Bass", "by": "bob", "clips": [clip(5, "b3")] }
        ], "mine": ["s1", 1] })
}

fn stored() -> Vec<Value> {
    let mut on_drive = clip(4, "d0");
    on_drive["drive"] = json!(true);
    vec![clip(1, "b1"), clip(2, "b2"), on_drive]
}

fn open(d: &Path, song: &Value) -> JamState {
    for b in ["b1", "b2", "b3", "d0"] {
        let f = cache_file(d, b, "wav").unwrap();
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(&f, b.as_bytes()).unwrap();
    }
    let mut jam = JamState::default();
    jam.set_drive_linked(true);
    jam.command(
        JamCmd::Init {
            dir: Some(d.to_owned()),
            layout: Layout::default(),
        },
        1,
    );
    jam.welcome(MemberId(1), "ann", ROOM, Vec::new(), 1);
    let bob: Member = serde_json::from_value(
        json!({ "id": 2, "name": "bob", "voice": false, "admin": false, "rec": "s1", "recTracks": [2] }),
    )
    .unwrap();
    let ann: Member =
        serde_json::from_value(json!({ "id": 1, "name": "ann", "voice": false, "admin": false })).unwrap();
    jam.roster(&[ann, bob], 1);
    jam.command(JamCmd::Open("s1".into()), 1);
    jam.frame(&json!({ "t": "jamSong", "song": song }).to_string(), 1);
    jam
}

fn move_asks(fx: &Effects) -> Vec<&Value> {
    fx.send.iter().filter(|f| f["do"] == "upload").collect()
}

/// The room's ticket for upload `req`: the Drive session the app PUTs to. The outbox entry and its file.
fn drive_ticket(jam: &mut JamState, req: &Value) -> (i64, PathBuf) {
    let fx = jam.frame(
        &json!({ "t": "jamTicket", "req": req, "ticket": "tk", "drive": DRIVE }).to_string(),
        2,
    );
    match &fx.events[..] {
        [
            JamEvent::Upload {
                out,
                drive: Some(d),
                path,
                size,
                ..
            },
        ] => {
            assert_eq!(d, DRIVE);
            assert_eq!(*size, std::fs::metadata(path).unwrap().len(), "the cached file's size");
            (*out, path.clone())
        }
        e => panic!("no Drive upload: {e:?}"),
    }
}

/// The app's PUT gave Drive file `id`; the room confirms it.
fn put_and_confirm(jam: &mut JamState, out: i64, id: &str) -> Effects {
    let fx = jam.command(
        JamCmd::Uploaded {
            out,
            result: Ok(id.into()),
        },
        3,
    );
    let ok = fx
        .send
        .iter()
        .find(|f| f["do"] == "uploaded")
        .expect("asks the room to check the file");
    assert_eq!((ok["ticket"].as_str(), ok["file"].as_str()), (Some("tk"), Some(id)));
    let req = ok["req"].clone();
    jam.frame(&json!({ "t": "jamTicket", "req": req, "blob": id }).to_string(), 4)
}

fn fetches(fx: &Effects) -> Vec<String> {
    fx.events
        .iter()
        .filter_map(|e| match e {
            JamEvent::Fetch { file, .. } => Some(file.blob.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn moves_the_stored_takes_one_at_a_time_skipping_a_locked_track() {
    let d = dir("one");
    let mut jam = open(&d, &song(stored()));
    // b1 and b2: b3 is on bob's locked track, d0 on the Drive already
    assert_eq!(jam.vm().open.as_ref().unwrap().movable, 2);

    let fx = jam.command(JamCmd::MoveToDrive, 2);
    let ask = move_asks(&fx);
    assert_eq!(ask.len(), 1, "one at a time");
    assert_eq!(
        (
            ask[0]["song"].as_str(),
            ask[0]["track"].as_i64(),
            ask[0]["clip"].as_i64()
        ),
        (Some("s1"), Some(1), Some(1))
    );
    assert_eq!(
        (ask[0]["blob"].as_str(), ask[0]["name"].as_str()),
        (Some("b1"), Some("Gtr"))
    );
    let m = jam.vm().moving.unwrap();
    assert_eq!((m.at, m.total, m.cancel), (1, 2, false));

    let (out, path) = drive_ticket(&mut jam, &ask[0]["req"]);
    assert_eq!(path, cache_file(&d, "b1", "wav").unwrap());
    let fx = put_and_confirm(&mut jam, out, "D1");
    // renamed to its Drive id: the room's song playing D1 downloads nothing
    assert!(!path.exists() && cache_file(&d, "D1", "wav").unwrap().exists());
    let next = move_asks(&fx);
    assert_eq!(next[0]["blob"].as_str(), Some("b2"), "then the next");
    assert_eq!(jam.vm().moving.unwrap().at, 2);
    let mut moved = clip(1, "D1");
    moved["drive"] = json!(true);
    let mut t1 = stored();
    t1[0] = moved;
    let fx = jam.frame(&json!({ "t": "jamSong", "song": song(t1) }).to_string(), 5);
    assert!(!fetches(&fx).contains(&"D1".to_owned()));

    // the room skips one deleted meanwhile; nothing is left: the move is over
    let fx = jam.frame(
        &json!({ "t": "jamTicket", "req": next[0]["req"], "error": "That take is gone." }).to_string(),
        6,
    );
    assert!(move_asks(&fx).is_empty());
    assert!(jam.vm().moving.is_none() && jam.vm().transfers.is_empty());
    assert_eq!(jam.vm().status, None);
    let _ = std::fs::remove_dir_all(&d); // Windows refuses while the jam still holds a file open
}

/// #476's leftover: an uploaded dry take is offered too, from the copy this computer recorded, which stays.
#[test]
fn an_uploaded_dry_take_moves_and_its_own_file_stays() {
    let d = dir("dry");
    let mut one = clip(1, "b1");
    one["dry"] = json!({ "key": "k1", "blob": "dd", "ext": "flac", "size": 3, "by": "ann" });
    let own = dry_file(&d, "k1", "flac").unwrap();
    std::fs::create_dir_all(own.parent().unwrap()).unwrap();
    std::fs::write(&own, b"dry").unwrap();
    let mut jam = open(&d, &song(vec![one]));
    assert_eq!(jam.vm().open.as_ref().unwrap().movable, 2, "the take and its dry take");

    let fx = jam.command(JamCmd::MoveToDrive, 2);
    let (out, _) = drive_ticket(&mut jam, &move_asks(&fx)[0]["req"]);
    let fx = put_and_confirm(&mut jam, out, "D1");
    let next = move_asks(&fx);
    assert_eq!(next[0]["blob"].as_str(), Some("dd"));
    let (out, path) = drive_ticket(&mut jam, &next[0]["req"]);
    assert_eq!(path, cache_file(&d, "dd", "flac").unwrap());
    put_and_confirm(&mut jam, out, "D2");
    assert!(own.exists() && cache_file(&d, "D2", "flac").unwrap().exists());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_file_that_wont_rename_is_downloaded_again() {
    let d = dir("held");
    let mut jam = open(&d, &song(stored()));
    // something sits where its Drive id goes (on Windows: the engine holding the file open)
    std::fs::create_dir_all(cache_file(&d, "D1", "wav").unwrap().join("held")).unwrap();
    let fx = jam.command(JamCmd::MoveToDrive, 2);
    let (out, path) = drive_ticket(&mut jam, &move_asks(&fx)[0]["req"]);
    put_and_confirm(&mut jam, out, "D1");
    assert!(path.exists(), "left where it was");
    let mut moved = clip(1, "D1");
    moved["drive"] = json!(true);
    let mut t1 = stored();
    t1[0] = moved;
    let fx = jam.frame(&json!({ "t": "jamSong", "song": song(t1) }).to_string(), 5);
    assert!(fetches(&fx).contains(&"D1".to_owned()), "the Drive copy comes down");
    let _ = std::fs::remove_dir_all(&d); // Windows refuses while the jam still holds a file open
}

#[test]
fn cancel_stops_after_the_take_under_way() {
    let d = dir("cancel");
    let mut jam = open(&d, &song(stored()));
    let fx = jam.command(JamCmd::MoveToDrive, 2);
    let (out, _) = drive_ticket(&mut jam, &move_asks(&fx)[0]["req"]);
    jam.command(JamCmd::CancelMove, 3);
    let m = jam.vm().moving.unwrap();
    assert!(m.cancel && m.at == 1);
    let fx = put_and_confirm(&mut jam, out, "D1");
    assert!(move_asks(&fx).is_empty(), "b2 stays in the room");
    assert!(jam.vm().moving.is_none());
    assert_eq!(
        jam.vm().status.as_deref(),
        Some("Stopped: the other takes stay in the room.")
    );
    assert_eq!(
        jam.vm().open.as_ref().unwrap().movable,
        1,
        "b1's cached file is renamed to its Drive id already; the song still lists it until the room's change"
    );
    let _ = std::fs::remove_dir_all(&d); // Windows refuses while the jam still holds a file open
}

#[test]
fn a_refusal_stops_the_move_and_puts_the_file_back() {
    let d = dir("refused");
    let mut jam = open(&d, &song(stored()));
    let fx = jam.command(JamCmd::MoveToDrive, 2);
    let (out, path) = drive_ticket(&mut jam, &move_asks(&fx)[0]["req"]);
    let fx = jam.command(
        JamCmd::Uploaded {
            out,
            result: Ok("D1".into()),
        },
        3,
    );
    let req = fx.send.iter().find(|f| f["do"] == "uploaded").unwrap()["req"].clone();
    let text = "The room's Google Drive is full (10 GB for the room): delete some takes or kept files first.";
    let fx = jam.frame(&json!({ "t": "jamTicket", "req": req, "error": text }).to_string(), 4);
    assert!(path.exists(), "renamed back");
    assert!(move_asks(&fx).is_empty() && jam.vm().moving.is_none() && jam.vm().transfers.is_empty());
    assert_eq!(
        jam.vm().status.as_deref(),
        Some(&*format!("Moving takes to Google Drive stopped: {text}"))
    );
    let _ = std::fs::remove_dir_all(&d); // Windows refuses while the jam still holds a file open
}

#[test]
fn an_import_for_a_song_closed_since_is_never_put_on_another() {
    let d = dir("other-song");
    let mut jam = open(&d, &song(stored()));
    let fx = jam.command(
        JamCmd::Import {
            song: "s0".into(),
            path: d.join("Mixdown.flac"),
            ext: "flac".into(),
            name: "Mixdown".into(),
            start: 0.0,
            length: 4800.0,
            track: None,
        },
        2,
    );
    assert!(move_asks(&fx).is_empty());
    assert_eq!(
        jam.vm().status.as_deref(),
        Some("Mixdown wasn't added: its song was closed first.")
    );
}

#[test]
fn a_refused_take_offers_its_file_then_goes_on_discard() {
    let d = dir("discard");
    let mut jam = open(&d, &song(stored()));
    let take = d.join("takes/t1.wav");
    std::fs::create_dir_all(take.parent().unwrap()).unwrap();
    std::fs::write(&take, b"RIFF").unwrap();
    let fx = jam.command(
        JamCmd::Import {
            song: "s1".into(),
            path: take.clone(),
            ext: "wav".into(),
            name: "t1".into(),
            start: 0.0,
            length: 4800.0,
            track: None,
        },
        2,
    );
    let req = move_asks(&fx)[0]["req"].clone();
    jam.frame(
        &json!({ "t": "jamTicket", "req": req, "error": "That song is gone." }).to_string(),
        3,
    );
    let t = jam.vm().transfers[0].clone();
    assert_eq!(
        (t.path.as_deref(), t.error.as_deref()),
        (Some(take.as_path()), Some("That song is gone."))
    );
    jam.command(JamCmd::Discard(t.id.parse().unwrap()), 4);
    assert!(jam.vm().transfers.is_empty());
    assert!(take.exists(), "an imported file stays the user's");
    let _ = std::fs::remove_dir_all(&d); // Windows refuses while the jam still holds a file open
}

#[test]
fn a_drop_after_the_rename_skips_that_take_and_a_restart_ends_the_move() {
    let d = dir("drop");
    let mut jam = open(&d, &song(stored()));
    let fx = jam.command(JamCmd::MoveToDrive, 2);
    let (out, _) = drive_ticket(&mut jam, &move_asks(&fx)[0]["req"]);
    jam.command(
        JamCmd::Uploaded {
            out,
            result: Ok("D1".into()),
        },
        3,
    );
    // the room's answer is lost with the connection; b1 is D1 on disk now: never asked for again
    let fx = jam.welcome(MemberId(1), "ann", ROOM, Vec::new(), 4);
    let ask = move_asks(&fx);
    assert_eq!(ask.len(), 1);
    assert_eq!(ask[0]["blob"].as_str(), Some("b2"));
    assert_eq!(jam.vm().moving.unwrap().at, 2);

    // a restart: the move (in memory, as today) is over; b2 stays in the room
    drop(jam);
    let jam = open(&d, &song(stored()));
    assert!(jam.vm().moving.is_none() && jam.vm().transfers.is_empty());
    let _ = std::fs::remove_dir_all(&d); // Windows refuses while the jam still holds a file open
}

#[test]
fn a_download_that_stalled_says_so_with_a_retry_and_waits_for_it() {
    let d = dir("fetch-fail");
    let mut jam = open(&d, &song(stored()));
    jam.command(
        JamCmd::FetchFailed {
            blob: "b9".into(),
            why: "The transfer stalled: nothing moved for a while. Retry when your connection is back.".into(),
        },
        5,
    );
    let t = jam.vm().transfers.clone();
    assert_eq!((t.len(), t[0].id.as_str(), t[0].up), (1, "fetch:b9", false));
    assert!(t[0].error.as_deref().is_some_and(|e| e.contains("stalled")));
    jam.command(JamCmd::RetryFetch("b9".into()), 6);
    assert!(
        jam.vm().transfers.is_empty(),
        "Retry clears it, and the download goes again"
    );
    let _ = std::fs::remove_dir_all(&d);
}

/// #1078: a retry sends with the same ticket and Drive session (Google says how much it has; the room answers a used
/// ticket's blob), so a file whose answer was lost never lands twice.
#[test]
fn a_retry_resumes_the_same_ticket_and_session() {
    let d = dir("resume");
    let mut jam = open(&d, &song(vec![clip(1, "b1")])); // one take to move: track 2's is locked
    let fx = jam.command(JamCmd::MoveToDrive, 2);
    let (out, _) = drive_ticket(&mut jam, &move_asks(&fx)[0]["req"]);
    jam.command(
        JamCmd::Uploaded {
            out,
            result: Err("Couldn't reach Google Drive.".into()),
        },
        3,
    );
    let fx = jam.tick(60_000);
    assert!(move_asks(&fx).is_empty(), "no new ticket");
    match &fx.events[..] {
        [
            JamEvent::Upload {
                out: o,
                ticket,
                drive: Some(s),
                ..
            },
        ] => {
            assert_eq!((*o, ticket.as_str(), s.as_str()), (out, "tk", DRIVE));
        }
        e => panic!("no retry: {e:?}"),
    }
    put_and_confirm(&mut jam, out, "D1");
    let _ = std::fs::remove_dir_all(&d);
}
