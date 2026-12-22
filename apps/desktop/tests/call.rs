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
    chat: watch::Receiver<pf_core::ChatVm>,
    events: tokio::sync::mpsc::UnboundedReceiver<pf_core::Event>,
    call: CallView,
    engine: std::sync::Arc<pf_engine::Client>,
    /// The mixer's view as the calls read it (whether the instrument track carries something).
    mixer: watch::Sender<pf_core::MixerVm>,
    /// What the engine's output played: friends (the monitor is off), voice and instrument tracks alike.
    played: Option<pf_engine::CallReader>,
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
                id: 0,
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
    let played = engine.played_reader();
    let engine = std::sync::Arc::new(engine);
    let (mixer, vm) = watch::channel(pf_core::MixerVm::default());
    let view = call::spawn(
        &tokio::runtime::Handle::current(),
        core.calls,
        core.commands.clone(),
        (engine.clone(), taps),
        |_| {},
        pf_rtc::Mode::Voice,
        pf_desktop::media::CallMedia::new(core.commands.clone()),
        vm,
    );
    Client {
        commands: core.commands,
        room: core.room,
        chat: core.chat,
        events: core.events,
        call: view,
        engine,
        mixer,
        played,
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

/// #1171 Into the call: alice's track bus (a backing track; her voice track silent) reaches bob on her instrument
/// track while its Send is on, and its Send off silences it there.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs wrangler dev (cd server && npm ci) and the engine built"]
async fn the_track_bus_reaches_friends_on_the_instrument_track_and_send_off_silences_it() {
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::WARN)
        .with_test_writer()
        .try_init();
    let w = Wrangler::start();
    let room = format!(
        "pftrack{}",
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis()
    );
    let mut a = client("alice-track");
    let mut b = client("bob-track");
    // alice: no voice strip, a song on the track bus with its Send on
    a.engine.send(&Request::Strips { strips: Vec::new() });
    let wav = std::env::temp_dir().join(format!("pf-desktop-call-{}-song.wav", std::process::id()));
    let tone: Vec<f32> = (0..48_000).map(|i| 0.4 * (i as f32 * 0.0576).sin()).collect();
    std::fs::write(
        &wav,
        pf_files::wav_bytes(&[tone], pf_files::Depth::Int24, 48_000, &mut || 0.0).unwrap(),
    )
    .unwrap();
    a.engine.send(&Request::Backing {
        path: Some(wav.clone()),
    });
    for _ in 0..500 {
        if a.engine.backing().len > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    a.engine.send(&Request::BackingSet {
        playing: true,
        looped: true,
        gain: 1.0,
    });
    a.engine.send(&Request::TrackSend { on: true });
    a.mixer.send_modify(|v| v.instrument_sends = true);
    joined(&mut b, w.1, &room, "bob").await;
    joined(&mut a, w.1, &room, "alice").await;
    let played = b.played.as_mut().unwrap();
    plays(played, true, 40, "bob never heard alice's song").await;
    a.engine.send(&Request::TrackSend { on: false });
    plays(played, false, 10, "bob still hears alice's song with its Send off").await;
    a.engine.send(&Request::TrackSend { on: true });
    plays(played, true, 10, "bob never heard alice's song again").await;
    let _ = std::fs::remove_file(wav);
}

/// Waits until what `played` holds is loud (or, `on` false, silent) for a whole second.
async fn plays(played: &mut pf_engine::CallReader, on: bool, secs: u64, what: &str) {
    let mut buf = vec![0.0; 1 << 14];
    let (end, mut since) = (std::time::Instant::now() + Duration::from_secs(secs + 1), None);
    while std::time::Instant::now() < end {
        tokio::time::sleep(Duration::from_millis(50)).await;
        let n = played.read(&mut buf);
        let loud = buf[..n].iter().any(|s| s.abs() > 0.05);
        if n == 0 || loud != on {
            since = None;
            continue;
        }
        let at = *since.get_or_insert_with(std::time::Instant::now);
        if at.elapsed() >= Duration::from_secs(1) {
            return;
        }
    }
    panic!("{what} (within {secs} s)");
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the engine built"]
async fn a_riff_records_our_mix_out_of_a_call_and_mute_silences_it() {
    let c = client("riff"); // the null device: input 1 is a tone
    let rec = c.call.cues.record().expect("a call bus");
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(rec.frames() >= 48_000, "{} frames in 2 s", rec.frames());
    assert!(rec.level() > 0.1, "level {}", rec.level());
    // the calls' own Mute and Deafen, with no word from the UI
    for deafened in [false, true] {
        let mic = |muted, deafened| c.commands.send(Command::SetMic { muted, deafened }).unwrap();
        mic(!deafened, deafened);
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(
            rec.level() == 0.0,
            "silent (deafened: {deafened}), level {}",
            rec.level()
        );
        mic(false, false);
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(rec.level() > 0.1, "back, level {}", rec.level());
    }
    let samples = rec.finish();
    assert!(samples.len() >= 96_000);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs wrangler dev (cd server && npm ci) and the engine built"]
async fn a_recorded_riff_is_posted_to_the_channel() {
    let w = Wrangler::start();
    let room = format!(
        "pfriff{}",
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis()
    );
    let mut a = client("riffer");
    joined(&mut a, w.1, &room, "alice").await;
    let rec = a.call.cues.record().expect("a call bus");
    tokio::time::sleep(Duration::from_secs(2)).await; // while the call reads the bus too (alone in voice)
    let samples = rec.finish();
    assert!(samples.len() >= 96_000, "{}", samples.len());
    let left: Vec<f32> = samples.iter().copied().step_by(2).collect();
    let length = left.len() as f64 / 48_000.0;
    let mp3 = pf_files::encode_mp3(&[left], 48_000, 192, &mut |_| {}).unwrap();
    let channel = a.chat.borrow().channels[0].name.clone();
    a.commands
        .send(Command::StoreRiff {
            id: "r1".into(),
            channel,
            size: u32::try_from(mp3.len()).unwrap(),
            length,
            peaks: vec![0.5; 100],
        })
        .unwrap();
    let url = loop {
        match tokio::time::timeout(Duration::from_secs(20), a.events.recv())
            .await
            .expect("no ticket")
        {
            Some(pf_core::Event::FileTicket { url, .. }) => break url,
            Some(pf_core::Event::FileRefused { text, .. }) => panic!("{text}"),
            Some(_) => {}
            None => panic!("the core ended"),
        }
    };
    let len = mp3.len() as u64;
    tokio::task::spawn_blocking(move || pf_core::jam::net::post_reader(&url, std::io::Cursor::new(mp3), len, |_| {}))
        .await
        .unwrap()
        .unwrap();
    let chat = until(&mut a.chat, 20, |c| {
        c.channels[0].messages.iter().any(|m| m.riff.is_some())
    })
    .await;
    let riff = chat.channels[0].messages.iter().find_map(|m| m.riff.clone()).unwrap();
    assert_eq!(riff.peaks.len(), 100);
}
