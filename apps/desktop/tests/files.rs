//! Files in chat end to end (#998): two Next clients (pf-core, pf-rtc each) through a local `wrangler dev`. Alice
//! shares a file and posts its message; Bob sees the card, downloads it straight from her over a data channel
//! signalled through the room, byte for byte, into the file he picked; then once more while Alice is in voice
//! (paced), out of voice himself. A name the chat doesn't show is refused. No audio, no engine.
//!
//! `#[ignore]`d: it needs `cd server && npm ci` (and `mkdir -p out/renderer`). Run it with
//! `cargo test -p pf-desktop --test files -- --ignored`.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command as Proc, Stdio};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use pf_core::chat::files as rules;
use pf_core::{ChatVm, Command, JoinRequest, Phase, RoomUrl, TokioClock, WsSocket, spawn};
use pf_desktop::files::{FilesView, Status};
use pf_proto::MemberId;
use pf_rtc::transfer::Failure;
use pf_rtc::{Data, Dest, FileInput, Shared};
use tokio::sync::watch;

struct Wrangler(Child, u16);

impl Wrangler {
    fn start() -> Self {
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let inspector = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let server = concat!(env!("CARGO_MANIFEST_DIR"), "/../../server");
        let state = std::env::temp_dir().join(format!("pf-desktop-files-wrangler-{port}"));
        let npx = if cfg!(windows) { "npx.cmd" } else { "npx" };
        let child = Proc::new(npx)
            .current_dir(server)
            .args([
                "wrangler",
                "dev",
                "--local",
                "--ip",
                "127.0.0.1",
                "--port",
                &port.to_string(),
            ])
            .args(["--inspector-port", &inspector.to_string()])
            .arg("--persist-to")
            .arg(state)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut w = Self(child, port);
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
        for _ in 0..240 {
            if TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_ok() {
                return w;
            }
            assert!(matches!(w.0.try_wait(), Ok(None)), "wrangler dev exited");
            std::thread::sleep(Duration::from_millis(500));
        }
        panic!("wrangler dev did not start");
    }
}

impl Drop for Wrangler {
    fn drop(&mut self) {
        if cfg!(windows) {
            let _ = Proc::new("taskkill")
                .args(["/T", "/F", "/PID", &self.0.id().to_string()])
                .output();
        } else {
            // its workerd child too: the process group
            let _ = Proc::new("pkill").args(["-P", &self.0.id().to_string()]).status();
            let _ = Proc::new("kill").arg(self.0.id().to_string()).status();
            let _ = self.0.wait();
        }
    }
}

struct Client {
    commands: tokio::sync::mpsc::UnboundedSender<Command>,
    room: watch::Receiver<pf_core::RoomVm>,
    chat: watch::Receiver<ChatVm>,
    files: FilesView,
}

fn client() -> Client {
    let (core, task) = spawn(WsSocket, TokioClock);
    tokio::spawn(task);
    let files = pf_desktop::files::spawn(
        &tokio::runtime::Handle::current(),
        core.files,
        core.commands.clone(),
        core.room.clone(),
        true,
    );
    Client {
        commands: core.commands,
        room: core.room,
        chat: core.chat,
        files,
    }
}

async fn until<T: Clone>(rx: &mut watch::Receiver<T>, secs: u64, f: impl FnMut(&T) -> bool) -> T {
    tokio::time::timeout(Duration::from_secs(secs), rx.wait_for(f))
        .await
        .expect("timed out")
        .unwrap()
        .clone()
}

async fn joined(c: &mut Client, port: u16, room: &str, name: &str) -> MemberId {
    let req = JoinRequest {
        url: RoomUrl(format!("ws://127.0.0.1:{port}/room/{room}")),
        name: name.into(),
        password: "pw".into(),
        ..JoinRequest::default()
    };
    c.commands.send(Command::Join(Box::new(req))).unwrap();
    let r = until(&mut c.room, 20, |r| r.phase == Phase::Joined && r.me.is_some()).await;
    r.me.unwrap()
}

/// Bob's download of `id` into `to`, to its end.
async fn download(b: &mut Client, from: &MemberId, id: &str, name: &str, to: Dest) -> Status {
    let was = b.files.status.borrow().get(id).cloned();
    b.files
        .inputs
        .send(FileInput::Download {
            id: id.into(),
            from: from.clone(),
            name: name.into(),
            to,
        })
        .unwrap();
    // this one's end, not the last one's (each ends differently here)
    until(&mut b.files.status, 60, |s| {
        s.get(id) != was.as_ref() && matches!(s.get(id), Some(Status::Saved | Status::Fetched | Status::Failed(_)))
    })
    .await
    .remove(id)
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs wrangler dev (cd server && npm ci)"]
async fn a_file_shared_in_chat_downloads_straight_from_its_sender() {
    let w = Wrangler::start();
    let room = format!(
        "pffiles{}",
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis()
    );
    let mut a = client();
    let mut b = client();
    let a_id = joined(&mut a, w.1, &room, "alice").await;
    joined(&mut b, w.1, &room, "bob").await;

    // alice shares a file and posts it, as the paperclip does
    let data: Arc<[u8]> = (0..700_000u32).map(|i| (i * 7 % 253) as u8).collect::<Vec<u8>>().into();
    let id = rules::new_id();
    let share = |name: &str| FileInput::Share {
        id: id.clone(),
        file: Shared {
            name: name.into(),
            size: data.len() as u64,
            kind: "audio/wav".into(),
            data: Data::Bytes(Arc::clone(&data)),
        },
    };
    a.files.inputs.send(share("take one.wav")).unwrap();
    let general = a.chat.borrow().channels[0].name.clone();
    let text = rules::message("take one.wav", data.len() as u64, &id);
    a.commands
        .send(Command::SendChat {
            channel: general,
            text,
            reply: None,
        })
        .unwrap();

    // bob's chat has the card: the name and size from the 📎 line
    let chat = until(&mut b.chat, 20, |c| {
        c.channels.iter().flat_map(|c| &c.messages).any(|m| m.file.is_some())
    })
    .await;
    let card = chat
        .channels
        .iter()
        .flat_map(|c| &c.messages)
        .find_map(|m| m.file.clone())
        .unwrap();
    assert_eq!(
        (card.id.as_str(), card.name.as_str(), card.size.as_str()),
        (id.as_str(), "take one.wav", "700 KB")
    );

    let dir = std::env::temp_dir().join(format!("pf-desktop-files-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("take one.wav");
    let got = download(&mut b, &a_id, &id, &card.name, Dest::Disk(path.clone())).await;
    assert_eq!(got, Status::Saved);
    assert_eq!(std::fs::read(&path).unwrap(), &*data, "byte for byte");

    // alice in voice: paced, still whole
    let voice = a.room.borrow().voice_channels[0].clone();
    a.commands.send(Command::SetVoice(Some(voice))).unwrap();
    until(&mut a.room, 10, |r| r.call.voice.is_some()).await;
    let got = download(&mut b, &a_id, &id, &card.name, Dest::Memory(1 << 20)).await;
    assert_eq!(got, Status::Fetched);
    let held = b.files.fetched.lock().unwrap().remove(&id).unwrap();
    assert_eq!(held, &*data);

    // a name the chat doesn't show is refused
    let other = rules::new_id();
    a.files
        .inputs
        .send(FileInput::Share {
            id: other.clone(),
            file: Shared {
                name: "take one.wav.exe".into(),
                size: 3,
                kind: String::new(),
                data: Data::Bytes(Arc::from(&b"abc"[..])),
            },
        })
        .unwrap();
    let bad = dir.join("bad.wav");
    let got = download(&mut b, &a_id, &other, "take one.wav", Dest::Disk(bad.clone())).await;
    assert_eq!(got, Status::Failed(Failure::Wrong));
    assert!(!bad.exists());
    let _ = std::fs::remove_dir_all(dir);
}
