//! Calls end to end (#978): two Next clients (pf-core, pf-rtc, pf-engine each) through a local `wrangler dev`,
//! audio both ways. Each engine runs on its null device (no hardware, nothing played out loud): its input 1 is a
//! 440 Hz tone, which goes out on the call bus; the friend's tone arriving in an engine slot and played by the
//! engine's callback lights their speaking ring.
//!
//! The wrangler test is `#[ignore]`d: it needs `cd server && npm ci` and the engine built beside the test
//! (`cargo build -p pf-engine`). Run it with `cargo test -p pf-desktop --test call -- --ignored`.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command as Proc, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use pf_core::{Command, JoinRequest, Phase, RoomUrl, TokioClock, WsSocket, spawn};
use pf_desktop::call::{self, CallView};
use pf_proto::MemberId;
use tokio::sync::watch;

struct Wrangler(Child, u16);

impl Wrangler {
    fn start() -> Self {
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let server = concat!(env!("CARGO_MANIFEST_DIR"), "/../../server");
        let state = std::env::temp_dir().join(format!("pf-desktop-wrangler-{port}"));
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
            // (wrangler.toml's assets folder must exist: `mkdir -p out/renderer`, as CI does)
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
            let _ = Proc::new("kill").arg(self.0.id().to_string()).status();
            let _ = self.0.wait();
        }
    }
}

/// `target/<profile>/pf-engine`: the nearest one above this test's own binary.
fn engine_exe() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let name = if cfg!(windows) { "pf-engine.exe" } else { "pf-engine" };
    exe.ancestors()
        .map(|d| d.join(name))
        .find(|p| p.exists())
        .expect("build the engine first: cargo build -p pf-engine")
}

struct Client {
    commands: tokio::sync::mpsc::UnboundedSender<Command>,
    room: watch::Receiver<pf_core::RoomVm>,
    call: CallView,
}

fn client(name: &str) -> Client {
    let (core, task) = spawn(WsSocket, TokioClock);
    tokio::spawn(task);
    let state = std::env::temp_dir().join(format!("pf-desktop-call-{}-{name}", std::process::id()));
    let engine = call::start_engine(engine_exe(), &state, true).unwrap();
    let view = call::spawn(
        &tokio::runtime::Handle::current(),
        core.calls,
        core.commands.clone(),
        engine,
        pf_rtc::Mode::Voice,
    );
    Client {
        commands: core.commands,
        room: core.room,
        call: view,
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
    c.commands
        .send(Command::SetVoice(Some(r.voice_channels[0].clone())))
        .unwrap();
    r.me.unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs wrangler dev (cd server && npm ci) and the engine built"]
async fn two_next_clients_hear_each_other_through_their_engines() {
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::WARN)
        .with_test_writer()
        .try_init();
    let w = Wrangler::start();
    eprintln!("wrangler up on {}", w.1);
    let room = format!(
        "pfcall{}",
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis()
    );
    let mut a = client("alice");
    let mut b = client("bob");
    let a_id = joined(&mut a, w.1, &room, "alice").await;
    let b_id = joined(&mut b, w.1, &room, "bob").await;
    eprintln!("joined: alice {a_id:?}, bob {b_id:?}");

    // each one's tone reaches the other's engine and is played there: their ring lights
    until(&mut a.call.speaking, 40, |s| s.contains(&b_id)).await;
    until(&mut b.call.speaking, 40, |s| s.contains(&a_id)).await;

    // muted, bob sends nothing at all: his ring goes out at alice's
    b.commands
        .send(Command::SetMic {
            muted: true,
            deafened: false,
        })
        .unwrap();
    until(&mut a.call.speaking, 10, |s| !s.contains(&b_id)).await;
    // and back
    b.commands
        .send(Command::SetMic {
            muted: false,
            deafened: false,
        })
        .unwrap();
    until(&mut a.call.speaking, 10, |s| s.contains(&b_id)).await;

    // leaving voice hangs up: alice stops hearing bob
    b.commands.send(Command::SetVoice(None)).unwrap();
    until(&mut a.call.speaking, 10, |s| !s.contains(&b_id)).await;
}
