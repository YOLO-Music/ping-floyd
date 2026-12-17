//! Files in chat, headless: two `Files` in one process on localhost, signalled through each other as the room relays
//! them (the wrangler run is pf-desktop's `tests/files.rs`). A file arrives byte for byte, a name that isn't the
//! chat's is refused and leaves nothing behind, a gone file says so, and a transfer in a call is paced.
#![cfg(any(windows, target_os = "macos"))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use pf_proto::{ClientMsg, MemberId, Signal};
use pf_rtc::transfer::Failure;
use pf_rtc::{Data, Dest, FileInput, FileOutput, Files, Shared};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

/// Relays one side's signals to the other, as the room would; everything else goes to `rest`.
fn relay(from: u32, mut out: UnboundedReceiver<FileOutput>, to: Arc<Files>, rest: UnboundedSender<FileOutput>) {
    tokio::spawn(async move {
        while let Some(o) = out.recv().await {
            match o {
                FileOutput::Send(ClientMsg::Signal {
                    data: Signal::File { file },
                    ..
                }) => {
                    let _ = to.send(FileInput::Signal {
                        from: MemberId(from),
                        file,
                    });
                }
                o => drop(rest.send(o)),
            }
        }
    });
}

struct Pair {
    a: Arc<Files>,
    b: Arc<Files>,
    /// What B (the asker) hears.
    b_out: UnboundedReceiver<FileOutput>,
}

fn pair() -> Pair {
    let (a, a_out) = Files::start(true);
    let (b, b_out) = Files::start(true);
    let (a, b) = (Arc::new(a), Arc::new(b));
    let (a_rest, _a_rest) = unbounded_channel();
    let (b_rest, b_rest_rx) = unbounded_channel();
    std::mem::forget(_a_rest); // keeps A's channel open
    relay(1, a_out, Arc::clone(&b), a_rest);
    relay(2, b_out, Arc::clone(&a), b_rest);
    Pair { a, b, b_out: b_rest_rx }
}

fn bytes(n: usize) -> Arc<[u8]> {
    (0..n).map(|i| (i * 31 % 251) as u8).collect::<Vec<u8>>().into()
}

fn share(files: &Files, id: &str, name: &str, data: &Arc<[u8]>) {
    files
        .send(FileInput::Share {
            id: id.into(),
            file: Shared {
                name: name.into(),
                size: data.len() as u64,
                kind: "application/octet-stream".into(),
                data: Data::Bytes(Arc::clone(data)),
            },
        })
        .unwrap();
}

/// B's last word on file `id`: its bytes (or `None`, saved to disk), or why it failed.
async fn outcome(out: &mut UnboundedReceiver<FileOutput>) -> Result<Option<Vec<u8>>, Failure> {
    tokio::time::timeout(Duration::from_secs(40), async {
        loop {
            match out.recv().await.expect("files task ended") {
                FileOutput::Done { bytes, .. } => return Ok(bytes),
                FileOutput::Failed { why, .. } => return Err(why),
                _ => {}
            }
        }
    })
    .await
    .expect("no outcome")
}

fn temp_dir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("pf-rtc-files-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_arrives_byte_for_byte_and_a_wrong_name_or_gone_one_is_refused() {
    let mut p = pair();
    let data = bytes(1_300_000); // more than one 1 MiB read
    share(&p.a, "file-0001", "song.wav", &data);
    let dir = temp_dir("disk");
    let path = dir.join("song.wav");
    p.b.send(FileInput::Download {
        id: "file-0001".into(),
        from: MemberId(1),
        name: "song.wav".into(),
        to: Dest::Disk(path.clone()),
    })
    .unwrap();
    assert_eq!(outcome(&mut p.b_out).await, Ok(None));
    assert_eq!(std::fs::read(&path).unwrap(), &*data);
    assert!(!dir.join("song.wav.part").exists());

    // the chat says song.wav, the sender says otherwise: refused, nothing left on disk
    share(&p.a, "file-0002", "song.wav.exe", &data);
    let wrong = dir.join("other.wav");
    p.b.send(FileInput::Download {
        id: "file-0002".into(),
        from: MemberId(1),
        name: "song.wav".into(),
        to: Dest::Disk(wrong.clone()),
    })
    .unwrap();
    assert_eq!(outcome(&mut p.b_out).await, Err(Failure::Wrong));
    assert!(!wrong.exists() && !dir.join("other.wav.part").exists());

    // not shared (any more): gone
    p.b.send(FileInput::Download {
        id: "file-9999".into(),
        from: MemberId(1),
        name: "x".into(),
        to: Dest::Memory(1 << 20),
    })
    .unwrap();
    assert_eq!(outcome(&mut p.b_out).await, Err(Failure::Gone));

    // into memory, under the player's cap; over it, refused
    p.b.send(FileInput::Download {
        id: "file-0001".into(),
        from: MemberId(1),
        name: "song.wav".into(),
        to: Dest::Memory(2 << 20),
    })
    .unwrap();
    assert_eq!(outcome(&mut p.b_out).await, Ok(Some(data.to_vec())));
    p.b.send(FileInput::Download {
        id: "file-0001".into(),
        from: MemberId(1),
        name: "song.wav".into(),
        to: Dest::Memory(1000),
    })
    .unwrap();
    assert_eq!(outcome(&mut p.b_out).await, Err(Failure::TooBig));
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn in_a_call_a_transfer_is_paced_by_its_pings() {
    let mut p = pair();
    let data = bytes(200_000);
    share(&p.a, "file-0003", "take.wav", &data);
    p.a.send(FileInput::Voice(true)).unwrap();
    let t = Instant::now();
    p.b.send(FileInput::Download {
        id: "file-0003".into(),
        from: MemberId(1),
        name: "take.wav".into(),
        to: Dest::Memory(1 << 20),
    })
    .unwrap();
    assert_eq!(outcome(&mut p.b_out).await, Ok(Some(data.to_vec())));
    // from 64 KB/s, ×1.25 per ping 4 times a second on a clear line: about 1.4 s, where loopback alone takes ms
    let took = t.elapsed();
    assert!(took > Duration::from_millis(900), "not paced: {took:?}");
}
