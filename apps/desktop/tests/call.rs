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
use pf_engine::{InputSpec, MixSpec, Request, StripSpec};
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
    client_with(name, false)
}

/// `hearing_myself`: Hear yourself on (the strip and the monitor), and voice mode cancelling against what the
/// engine plays, as on speakers.
fn client_with(name: &str, hearing_myself: bool) -> Client {
    let (core, task) = spawn(WsSocket, TokioClock);
    tokio::spawn(task);
    let state = std::env::temp_dir().join(format!("pf-desktop-call-{}-{name}", std::process::id()));
    let mut engine = call::start_engine(engine_exe(), &state).unwrap();
    let mut taps = call::Taps::take(&mut engine, false); // the null device: nothing plays
    if hearing_myself {
        engine.send(&Request::Strips {
            strips: vec![StripSpec {
                input: InputSpec::Mono(0),
                mix: MixSpec {
                    listen: true,
                    ..MixSpec::default()
                },
                slots: Vec::new(),
                instrument: false,
                gate: None,
            }],
        });
        engine.send(&Request::Monitor {
            on: true,
            first_output: 0,
        });
        taps = taps.cancelling(&mut engine);
    }
    let view = call::spawn(
        &tokio::runtime::Handle::current(),
        core.calls,
        core.commands.clone(),
        (std::sync::Arc::new(engine), taps),
        |_| {},
        pf_rtc::Mode::Voice,
        pf_desktop::media::CallMedia::new(core.commands.clone()),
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

    // each one's tone reaches the other's engine and is played there: their ring lights, both ways (#1068: one
    // direction stayed silent in 1 run of 3)
    hears(&mut a, &b_id, true, 40, "alice never heard bob").await;
    hears(&mut b, &a_id, true, 40, "bob never heard alice").await;

    // muted, bob sends nothing at all: his ring goes out at alice's, while he still hears her
    let mic = |muted| Command::SetMic { muted, deafened: false };
    b.commands.send(mic(true)).unwrap();
    hears(&mut a, &b_id, false, 10, "alice still hears bob muted").await;
    hears(&mut b, &a_id, true, 2, "bob stopped hearing alice when he muted").await;
    // and back, both ways
    b.commands.send(mic(false)).unwrap();
    hears(&mut a, &b_id, true, 10, "alice never heard bob unmute").await;
    hears(&mut b, &a_id, true, 2, "bob stopped hearing alice when he unmuted").await;

    // leaving voice hangs up: alice stops hearing bob
    b.commands.send(Command::SetVoice(None)).unwrap();
    hears(&mut a, &b_id, false, 10, "alice still hears bob after he left").await;
}

/// #1109: Hear yourself on in voice mode, the echo canceller's reference must not hold our own monitor, or it
/// cancels our voice for friends. Bob stays muted, so alice's reference holds nothing of his.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs wrangler dev (cd server && npm ci) and the engine built"]
async fn hearing_yourself_in_voice_mode_still_reaches_friends() {
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::WARN)
        .with_test_writer()
        .try_init();
    let w = Wrangler::start();
    let room = format!(
        "pfself{}",
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis()
    );
    let mut a = client_with("alice-self", true);
    let mut b = client("bob-self");
    // bob is in voice and muted before alice comes, so no call ever carries his tone
    joined(&mut b, w.1, &room, "bob").await;
    b.commands
        .send(Command::SetMic {
            muted: true,
            deafened: false,
        })
        .unwrap();
    let a_id = joined(&mut a, w.1, &room, "alice").await;
    hears(&mut b, &a_id, true, 40, "bob never heard alice while she hears herself").await;
    // and goes on hearing her once the canceller has had time to adapt
    tokio::time::sleep(Duration::from_secs(5)).await;
    hears(&mut b, &a_id, true, 5, "alice's voice was cancelled for bob").await;
}

/// Waits until `c` hears `who` (or, `on` false, stops hearing them); held a whole second, so a blink doesn't count.
async fn hears(c: &mut Client, who: &MemberId, on: bool, secs: u64, what: &str) {
    let held = async {
        loop {
            c.call.speaking.wait_for(|s| s.contains(who) == on).await.unwrap();
            let flip = c.call.speaking.wait_for(|s| s.contains(who) != on);
            if tokio::time::timeout(Duration::from_secs(1), flip).await.is_err() {
                return;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(secs + 1), held)
        .await
        .unwrap_or_else(|_| panic!("{what} (within {secs} s)"));
}

/// The manual cross-app call (#978): Next as `next` against today's app in a muted headless Chrome (its web build, served
/// by the same local `wrangler dev`), driven from the other side by hand or a CDP script. `PF_CROSS_PORT` is wrangler's
/// port and `PF_CROSS_ROOM` the room. Next hears today's app, follows its Mute (off, then on), then mutes itself for
/// 10 s so the other side can check the same, and leaves.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "manual: today's app on the other side of a local wrangler dev"]
async fn next_calls_todays_app() {
    let port: u16 = std::env::var("PF_CROSS_PORT").unwrap().parse().unwrap();
    let room = std::env::var("PF_CROSS_ROOM").unwrap();
    let mut c = client("next");
    let me = joined(&mut c, port, &room, "next").await;
    let other = |s: &std::collections::BTreeSet<MemberId>| s.iter().any(|m| *m != me);
    until(&mut c.call.speaking, 120, other).await;
    eprintln!("next hears today's app");
    // off for 2 s: a ring may blink while the call starts
    let off = async {
        loop {
            c.call.speaking.wait_for(|s| !other(s)).await.unwrap();
            let back = c.call.speaking.wait_for(other);
            if tokio::time::timeout(Duration::from_secs(2), back).await.is_err() {
                break;
            }
            eprintln!("(a blink)");
        }
    };
    tokio::time::timeout(Duration::from_secs(30), off)
        .await
        .expect("today's Mute never silenced it");
    until(&mut c.call.speaking, 30, other).await;
    eprintln!("next followed today's app's Mute off and on");
    let mic = |muted| Command::SetMic { muted, deafened: false };
    c.commands.send(mic(true)).unwrap();
    tokio::time::sleep(Duration::from_secs(10)).await;
    c.commands.send(mic(false)).unwrap();
    tokio::time::sleep(Duration::from_secs(20)).await;
    c.commands.send(Command::SetVoice(None)).unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
}
