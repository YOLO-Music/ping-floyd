//! A real [`Shell`] in a gpui test window, for the paths that only a view runs: its view models and events are the
//! test's to send. With `engine`, a call bus on the null device (nothing plays; needs `cargo build -p pf-engine`).

use std::time::Instant;

use gpui::{TestAppContext, WindowHandle};
use pf_core::{Command, Event, RoomVm};
use tokio::sync::{mpsc, watch};

use super::{Demo, MixerWiring, Shell, Wiring};

pub(super) struct Harness {
    pub window: WindowHandle<Shell>,
    pub room: watch::Sender<RoomVm>,
    pub commands: mpsc::UnboundedReceiver<Command>,
    pub jam: watch::Sender<pf_core::jam::vm::JamVm>,
    _events: mpsc::UnboundedSender<(Option<pf_core::RoomUrl>, Event)>,
    pub apart: watch::Sender<Option<pf_core::Apart>>,
    /// The store (and with it the calls and their engine) ends when this drops.
    _store: mpsc::UnboundedSender<Command>,
    _mixer: watch::Sender<pf_core::MixerVm>,
    pub rt: tokio::runtime::Runtime,
    _dir: std::path::PathBuf,
}

pub(crate) fn engine_exe() -> std::path::PathBuf {
    let exe = std::env::current_exe().unwrap();
    let name = if cfg!(windows) { "pf-engine.exe" } else { "pf-engine" };
    exe.ancestors()
        .map(|d| d.join(name))
        .find(|p| p.is_file()) // cargo's build/pf-engine is a folder
        .expect("build the engine first: cargo build -p pf-engine")
}

/// An engine with one of its stand-ins (`--test-inserts`) in its only strip, and that strip's rack.
pub(crate) fn stand_in(dir: &std::path::Path, class: &str, instrument: bool) -> (pf_engine::Client, pf_engine::Rack) {
    use pf_engine::{Client, Config, InputSpec, InsertSpec, MixSpec, Request, SlotSpec, StripSpec};
    let (engine, _) = Client::start(Config {
        exe: engine_exe(),
        state_dir: dir.into(),
        args: vec!["--test-inserts".into()],
    })
    .unwrap();
    let insert = InsertSpec::Vst3 {
        bundle: "pf-engine:test".into(),
        class: class.into(),
        component: Vec::new(),
        controller: Vec::new(),
        instrument,
    };
    let strip = StripSpec {
        id: 0,
        input: if instrument {
            InputSpec::Jam(0)
        } else {
            InputSpec::Mono(0)
        },
        mix: MixSpec::default(),
        slots: vec![Some(SlotSpec {
            uid: class.into(),
            name: class.into(),
            insert,
            bypass: false,
        })],
        instrument: false,
        gate: None,
    };
    engine.send(&Request::Strips { strips: vec![strip] });
    let rack = engine.jam().rack(0).unwrap();
    (engine, rack)
}

pub(super) fn harness_dir(name: &str) -> std::path::PathBuf {
    // the time too: Windows reuses process ids, and a dir left by an earlier run holds its settings
    static RUN: std::sync::LazyLock<u128> =
        std::sync::LazyLock::new(|| std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_millis()));
    std::env::temp_dir().join(format!("pf-shell-test-{}-{}-{name}", std::process::id(), *RUN))
}

#[allow(clippy::too_many_lines)] // the shell's whole wiring, once
pub(super) fn shell(name: &str, engine: bool, cx: &mut TestAppContext) -> Harness {
    cx.executor().allow_parking(); // the core's and the engine's threads are real
    // the test clock stands still, so what comes in would stay half way (the motion itself is widgets::motion's)
    cx.update(|cx| cx.set_reduce_motion(true));
    crate::platform::TEST_COPY.store(true, std::sync::atomic::Ordering::Relaxed); // no browser, no OS settings
    let dir = harness_dir(name);
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let entered = rt.enter();
    let (command_tx, commands) = mpsc::unbounded_channel();
    let (core, store) = pf_core::spawn_with(pf_core::WsSocket, pf_core::TokioClock, pf_core::NoIdentity);
    rt.spawn(store); // the calls end when the store does
    let (mixer_tx, call_mixer) = watch::channel(pf_core::MixerVm::default());
    let (room, room_rx) = watch::channel(RoomVm::default());
    let (jam, jam_rx) = watch::channel(pf_core::jam::vm::JamVm::default());
    let (events, event_rx) = mpsc::unbounded_channel();
    let (apart, apart_rx) = watch::channel(None);
    let account_store = crate::account_store::SyncStorage::open(dir.clone());
    let (account, _, _) = pf_core::spawn_account(
        "ws://127.0.0.1:1",
        "test",
        pf_core::UreqHttp::default(),
        account_store.clone(),
        pf_core::TokioClock,
    );
    let media = crate::media::CallMedia::new(command_tx.clone());
    let (mixer_engine, _taps) = crate::mixer::engine::Engine::start(
        &dir.join("engine"),
        true,
        pf_core::spawn_mixer(crate::mixer::FileStorage::open(dir.join("engine.json")))
            .0
            .commands,
    );
    let call = engine.then(|| {
        let mut e = crate::call::start_engine(engine_exe(), &dir.join("call")).unwrap();
        let taps = crate::call::Taps::take(&mut e, false);
        crate::call::spawn(
            rt.handle(),
            core.calls,
            command_tx.clone(),
            (std::sync::Arc::new(e), taps),
            |_| {},
            pf_rtc::Mode::Voice,
            media.clone(),
            call_mixer,
        )
    });
    let (capture, previews) = crate::capture::desktop_capture(true, media);
    let (share, sharing) = pf_core::spawn_share(capture);
    rt.spawn(sharing);
    let (mixer_commands, _) = mpsc::unbounded_channel();
    let (_, mixer_vm) = watch::channel(pf_core::MixerVm::default());
    let wiring = Wiring {
        demo: Demo::default(),
        commands: command_tx.clone(),
        room: room_rx,
        chat: core.chat,
        people: core.people.clone(),
        jam: jam_rx,
        events: event_rx,
        apart: apart_rx,
        call,
        files: None,
        mixer: MixerWiring {
            commands: mixer_commands,
            vm: mixer_vm,
            engine: std::sync::Arc::new(mixer_engine),
            mute_audio: true,
            saved: crate::mixer::FileStorage::open(dir.join("mixer.json")),
            friends: crate::mixer::FriendsLink {
                commands: command_tx,
                people: core.people,
                room: room.subscribe(),
                levels: watch::channel(crate::call::FriendLevels::new()).1,
            },
        },
        share,
        previews,
        updater: Box::new(crate::update::FakeUpdater::default()),
        account,
        account_store,
        lite: Box::new(|| unreachable!("no saved rooms here")),
        server: "ws://127.0.0.1:1".into(),
        settings: dir.clone(),
        host: crate::host::Host::new(rt.handle().clone(), dir.join("host"), true),
        started: Instant::now(),
        bench_log: None,
        exit_after_first_frame: false,
    };
    drop(entered);
    let window = cx.add_window(|_, cx| Shell::new(wiring, cx));
    // tests draw the jam room in the main window; the song's own window has its own tests
    window.update(cx, |s, _, _| s.prefs.jam_own_window = false).unwrap();
    Harness {
        window,
        room,
        commands,
        jam,
        _events: events,
        apart,
        _store: core.commands,
        _mixer: mixer_tx,
        rt,
        _dir: dir,
    }
}
