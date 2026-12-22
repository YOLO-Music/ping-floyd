//! The take journal and outbox (jam-next.md §2.1): a take survives the core dying mid-upload and goes up on the next
//! launch without a click; a crashed take is placed from its own file; a refusal waits its backoff.
#![cfg(not(target_arch = "wasm32"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::assert_is_empty, missing_docs)]

use std::path::{Path, PathBuf};

use pf_core::jam::files::{cache_file, sidecar_file, take_file};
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
/// A take whose bytes are on their way while I look at another room and come back.
#[test]
fn z_switching_rooms_mid_upload_never_uploads_a_take_twice() {
    let d = dir("zswitch");
    std::fs::create_dir_all(&d).unwrap();
    write_sidecar(&d, &sidecar("t1", false)).unwrap();
    wav(&take_file(&d, "t1", "wav").unwrap(), 96_000);
    let (mut a, fx) = launch(&d, 1_000);
    let (out, _) = ticket(&mut a, &uploads(&fx)[0]["req"].clone(), 1_100);
    // away and back: the old room's state is gone, the app's upload goes on and lands
    drop(a);
    let mut b = JamState::default();
    b.command(JamCmd::Init { dir: Some(d.clone()), layout: Layout::default() }, 2_000);
    b.welcome(MemberId(1), "ann", "ws://127.0.0.1:8787/room/other", Vec::new(), 2_000);
    b.command(JamCmd::Uploaded { out, result: Ok("blob1".into()) }, 2_500);
    drop(b);
    let (_c, fx) = launch(&d, 3_000);
    println!("back in the room: {:?}", uploads(&fx));
    assert!(uploads(&fx).is_empty(), "asked to upload a second time");
}
#[test]
fn z_a_full_song_is_said() {
    let d = dir("zfull");
    std::fs::create_dir_all(&d).unwrap();
    write_sidecar(&d, &sidecar("t1", false)).unwrap();
    wav(&take_file(&d, "t1", "wav").unwrap(), 96_000);
    let (mut a, fx) = launch(&d, 1_000);
    let mut req = uploads(&fx)[0]["req"].clone();
    let mut now = 1_100;
    for _ in 0..6 {
        a.frame(&json!({ "t": "jamTicket", "req": req, "error": "A song holds 16 tracks. Delete one first." }).to_string(), now);
        println!("status {:?} error {:?}", a.vm().status, a.vm().transfers.iter().map(|t| t.error.clone()).collect::<Vec<_>>());
        now = a.wake_at().unwrap();
        req = uploads(&a.tick(now))[0]["req"].clone();
    }
    assert!(a.vm().transfers[0].error.is_some());
}
