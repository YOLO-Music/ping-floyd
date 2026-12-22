//! The engine as a real process on the null device: no hardware, no sound (#947's "done when").
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::float_cmp, clippy::print_stdout)]

use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use pf_engine::{
    AuxSource, BackendKind, CallReader, Client, Config, DeviceSpec, EngineEvent, InputPick, InputSpec, InsertSpec,
    JamArmTake, JamPiece, JamTakeDone, JamTrack, Kind, MixSpec, Notice, OutputSpec, Request, SlotSpec, StripSpec,
};

/// The null device's tone on input 1 is 0.25 (−12 dBFS); through a strip at 0 dB it reaches the call bus as is.
const TONE: f32 = 0.25;

/// A test's engine; its state folder is deleted once the engine is gone (#1206: they piled up in the temp folder).
struct Engine(Option<Client>, std::path::PathBuf);

impl std::ops::Deref for Engine {
    type Target = Client;
    fn deref(&self) -> &Client {
        self.0.as_ref().unwrap()
    }
}

impl std::ops::DerefMut for Engine {
    fn deref_mut(&mut self) -> &mut Client {
        self.0.as_mut().unwrap()
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        drop(self.0.take()); // waits for the engine to quit: its files close
        let _ = std::fs::remove_dir_all(&self.1);
    }
}

fn start(test: &str, args: &[&str]) -> (Engine, Receiver<Notice>, CallReader) {
    // a folder left by an earlier run under this pid (Windows reuses them) holds its files: a stale take's .done
    let _ = std::fs::remove_dir_all(state_dir(test));
    let config = Config {
        exe: env!("CARGO_BIN_EXE_pf-engine").into(),
        state_dir: state_dir(test),
        args: args.iter().map(|a| (*a).to_owned()).collect(),
    };
    let (mut client, notices) = Client::start(config).unwrap();
    let reader = client.call_reader().unwrap();
    (Engine(Some(client), state_dir(test)), notices, reader)
}

fn strip(slots: Vec<Option<SlotSpec>>) -> StripSpec {
    StripSpec {
        id: 0,
        input: InputSpec::Mono(0),
        mix: MixSpec::default(),
        slots,
        instrument: false,
        gate: None,
    }
}

fn open_null(client: &Client) {
    open(client, "null");
}

fn open(client: &Client, id: &str) {
    client.send(&Request::Open {
        device: DeviceSpec {
            backend: BackendKind::Null,
            id: id.into(),
            sample_rate: 48_000,
            buffer: 128,
            inputs: 2,
            outputs: 2,
        },
    });
}

/// The loudest call-bus sample read over `time`, draining the ring as the app's call thread would.
fn call_peak(reader: &mut CallReader, time: Duration) -> f32 {
    let mut buf = vec![0.0; 4_096];
    let (mut peak, end) = (0.0_f32, Instant::now() + time);
    while Instant::now() < end {
        let n = reader.read(&mut buf);
        peak = buf[..n].iter().fold(peak, |m, s| m.max(s.abs()));
        std::thread::sleep(Duration::from_millis(5));
    }
    peak
}

/// How long until the call has been silent for 100 ms of frames in a row (no frames at all isn't silence), if within
/// `time`.
fn hushed(reader: &mut CallReader, time: Duration) -> Option<Duration> {
    let (mut buf, mut quiet, start) = (vec![0.0; 4_096], 0, Instant::now());
    while start.elapsed() < time {
        let n = reader.read(&mut buf);
        for s in &buf[..n] {
            quiet = if *s == 0.0 { quiet + 1 } else { 0 };
        }
        if quiet >= 9_600 {
            return Some(start.elapsed());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    None
}

/// Waits for a notice `want` accepts, failing on a give-up; returns the notices seen on the way.
fn wait_for(notices: &Receiver<Notice>, time: Duration, want: impl Fn(&Notice) -> bool) -> Vec<Notice> {
    let (mut seen, end) = (Vec::new(), Instant::now() + time);
    loop {
        let left = end.saturating_duration_since(Instant::now());
        let n = notices
            .recv_timeout(left)
            .unwrap_or_else(|_| panic!("timed out; saw {seen:?}"));
        assert_ne!(n, Notice::GaveUp, "saw {seen:?}");
        let done = want(&n);
        seen.push(n);
        if done {
            return seen;
        }
    }
}

fn kill(pid: u32) {
    let status = if cfg!(windows) {
        std::process::Command::new("taskkill")
            .args(["/F", "/PID", &pid.to_string()])
            .output()
    } else {
        std::process::Command::new("kill")
            .args(["-9", &pid.to_string()])
            .output()
    };
    assert!(status.unwrap().status.success());
}

/// The jam Console and the mixer each see a strip's peak (#1298's follow-up: one read used to take the other's),
/// and `--null-silent` takes the tone away while its file exists and gives it back after (the jam's No signal).
#[test]
fn the_mixer_and_the_jam_each_see_a_peak_and_the_null_device_goes_silent_on_ask() {
    let quiet = state_dir("silent").join("quiet"); // goes with the engine's folder
    let (client, notices, _reader) = start("silent", &["--null-silent", quiet.to_str().unwrap()]);
    let jam = client.jam();
    client.send(&Request::Strips {
        strips: vec![strip(vec![])],
    });
    open_null(&client);
    wait_for(&notices, Duration::from_secs(10), |n| {
        matches!(n, Notice::Engine(EngineEvent::Opened { .. }))
    });
    std::thread::sleep(Duration::from_millis(200));
    let (mixer, console) = (client.strip_level(0).unwrap(), jam.strip_level(0).unwrap());
    assert!((mixer.peak - TONE).abs() < 0.01, "the mixer: {mixer:?}");
    assert!((console.peak - TONE).abs() < 0.01, "the Console too: {console:?}");
    let level = |want: fn(f32) -> bool| {
        let end = Instant::now() + Duration::from_secs(5);
        while !want(jam.strip_rms(0).unwrap()) {
            assert!(Instant::now() < end, "rms stuck at {:?}", jam.strip_rms(0));
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    std::fs::write(&quiet, b"").unwrap();
    level(|r| r < 1e-4);
    std::fs::remove_file(&quiet).unwrap();
    level(|r| r > 0.1);
}

#[test]
fn a_strip_on_the_null_device_reaches_the_call_bus_and_meters_through_shared_memory() {
    let (client, notices, mut reader) = start("pcm", &[]);
    client.send(&Request::Strips {
        strips: vec![strip(vec![])],
    });
    open_null(&client);
    wait_for(&notices, Duration::from_secs(10), |n| {
        matches!(n, Notice::Engine(EngineEvent::Opened { .. }))
    });
    let peak = call_peak(&mut reader, Duration::from_millis(400));
    assert!((peak - TONE).abs() < 0.01, "call bus peak {peak}");
    let level = client.strip_level(0).unwrap();
    assert!((level.input_peak - TONE).abs() < 0.01, "{level:?}");
    assert!((level.peak - TONE).abs() < 0.01, "{level:?}");
    assert!(level.rms > 0.1, "{level:?}");
    assert!(client.call_peak() > 0.2);
    assert_eq!(client.monitor_peak(), 0.0, "Listen is off: the monitor is silent");
}

#[test]
fn a_killed_engine_restarts_with_its_strip_and_the_call_bus_resumes_within_a_second_and_a_half() {
    let (client, notices, mut reader) = start("kill", &[]);
    client.send(&Request::Strips {
        strips: vec![strip(vec![])],
    });
    open_null(&client);
    wait_for(&notices, Duration::from_secs(10), |n| {
        matches!(n, Notice::Engine(EngineEvent::Opened { .. }))
    });
    assert!(call_peak(&mut reader, Duration::from_millis(200)) > 0.2);

    kill(client.engine_pid().unwrap());
    let (mut buf, mut last, mut gap) = (vec![0.0; 4_096], Instant::now(), Duration::ZERO);
    let end = Instant::now() + Duration::from_secs(5);
    let mut flowing_since = None;
    while Instant::now() < end {
        let n = reader.read(&mut buf);
        let now = Instant::now();
        if buf[..n].iter().any(|s| s.abs() > 0.2) {
            gap = gap.max(now - last);
            last = now;
            let since = *flowing_since.get_or_insert(now);
            if gap > Duration::from_millis(100) && now - since > Duration::from_millis(300) {
                break; // the gap is behind us and the tone is back
            }
        } else {
            flowing_since = None;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(gap > Duration::from_millis(100), "the kill made no gap: was it killed?");
    assert!(gap < Duration::from_millis(1_500), "a {gap:?} gap in the call bus");
    let seen = wait_for(&notices, Duration::from_secs(1), |n| *n == Notice::Restarted);
    assert!(seen.contains(&Notice::Restarting), "{seen:?}");
}

#[test]
fn a_plugin_running_at_two_crashes_in_a_minute_is_bypassed_and_the_engine_runs_on() {
    let (client, notices, mut reader) = start("marker", &["--test-inserts"]);
    let crasher = SlotSpec {
        uid: "test:abort".into(),
        name: "Crasher".into(),
        insert: InsertSpec::TestAbort,
        bypass: false,
    };
    let mut slots = vec![None; 3];
    slots.push(Some(crasher));
    client.send(&Request::Strips {
        strips: vec![strip(slots)],
    });
    open_null(&client);
    let seen = wait_for(&notices, Duration::from_secs(15), |n| {
        matches!(n, Notice::Bypassed { .. })
    });
    assert_eq!(
        seen.iter().filter(|n| **n == Notice::Restarting).count(),
        1,
        "one plain restart before the bypass: {seen:?}"
    );
    assert!(matches!(
        seen.last(),
        Some(Notice::Bypassed { strip: 0, slot: 3, name, .. }) if name == "Crasher"
    ));
    wait_for(&notices, Duration::from_secs(10), |n| *n == Notice::Restarted);
    wait_for(&notices, Duration::from_secs(10), |n| {
        matches!(n, Notice::Engine(EngineEvent::Opened { .. }))
    });
    let peak = call_peak(&mut reader, Duration::from_millis(400));
    assert!((peak - TONE).abs() < 0.01, "the strip runs on without it: {peak}");
}

/// A VST3 (`NeuralAmpModeler`, MIT) and an Audio Unit (Apple's `AUDelay`) in the engine on the null device, each
/// editor opened by the engine as its own window on its main thread. Nothing plays: the null device discards its
/// output. Run alone: `cargo test -p pf-engine --test process -- --ignored editors_open`.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "opens windows; needs NeuralAmpModeler.vst3 installed"]
fn editors_open_in_the_engine_process_for_a_vst3_and_an_audio_unit() {
    let bundle = std::path::Path::new("/Library/Audio/Plug-Ins/VST3/NeuralAmpModeler.vst3");
    let class = pf_plugins::Module::load(bundle).unwrap().plugins()[0].class.to_string();
    let vst3 = SlotSpec {
        uid: "vst3:nam".into(),
        name: "NeuralAmpModeler".into(),
        insert: InsertSpec::Vst3 {
            bundle: bundle.into(),
            class,
            component: Vec::new(),
            controller: Vec::new(),
            instrument: false,
        },
        bypass: false,
    };
    let code = |s: &[u8; 4]| u32::from_be_bytes(*s);
    let au = SlotSpec {
        uid: "au:dely".into(),
        name: "AUDelay".into(),
        insert: InsertSpec::Au {
            component_type: code(b"aufx"),
            sub_type: code(b"dely"),
            manufacturer: code(b"appl"),
            state: Vec::new(),
        },
        bypass: false,
    };
    let (client, notices, _reader) = start("editors", &[]);
    client.send(&Request::Strips {
        strips: vec![strip(vec![Some(vst3), Some(au), None])],
    });
    open_null(&client);
    wait_for(&notices, Duration::from_secs(20), |n| {
        matches!(n, Notice::Engine(EngineEvent::Opened { .. }))
    });
    for slot in 0..3 {
        client.send(&Request::OpenEditor { strip: 0, slot });
    }
    // The empty slot's refusal comes after both editors were opened (one thread, in order): any failure is seen.
    let seen = wait_for(&notices, Duration::from_secs(20), |n| {
        matches!(n, Notice::Engine(EngineEvent::Failed { at: Some((0, 2)), .. }))
    });
    let failed: Vec<_> = seen
        .iter()
        .filter(|n| matches!(n, Notice::Engine(EngineEvent::Failed { .. })))
        .collect();
    assert_eq!(failed.len(), 1, "only the empty slot fails: {failed:?}");
    // No sound check here: NeuralAmpModeler with no model loaded is silent.
    if let Ok(shot) = std::env::var("PF_EDITOR_SHOT") {
        let _ = std::process::Command::new("screencapture").args(["-x", &shot]).status();
    }
}

/// macOS asks for the mic on behalf of the *responsible* process: the engine must inherit the app's (no disclaim),
/// so the prompt and the grant are the app's own, through its `NSMicrophoneUsageDescription`, as for pf-host.
/// Here the test binary stands in for the app. Nothing is opened: TCC is never asked.
#[cfg(target_os = "macos")]
#[test]
#[allow(unsafe_code)] // dlsym and a call through it
fn the_engine_answers_to_the_app_for_the_mic_permission() {
    // SAFETY: a NUL-terminated name looked up in the loaded images; libsystem has exported it since macOS 10.14.
    let found = unsafe {
        libc::dlsym(
            libc::RTLD_DEFAULT,
            c"responsibility_get_pid_responsible_for_pid".as_ptr(),
        )
    };
    assert!(!found.is_null(), "macOS's responsibility lookup is missing");
    // SAFETY: its signature, `pid_t (pid_t)`.
    let responsible: extern "C" fn(libc::pid_t) -> libc::pid_t = unsafe { std::mem::transmute(found) };
    let (client, notices, _reader) = start("tcc", &[]);
    wait_for(&notices, Duration::from_secs(10), |n| {
        *n == Notice::Engine(EngineEvent::Ready)
    });
    let engine = libc::pid_t::try_from(client.engine_pid().unwrap()).unwrap();
    let app = responsible(libc::pid_t::try_from(std::process::id()).unwrap());
    assert!(app > 0);
    assert_eq!(
        responsible(engine),
        app,
        "the engine disclaimed the app's responsibility"
    );
}

/// The engine on real Core Audio through #967's shared memory, VB-Cable only: a friend's 0.25 tone goes out on
/// VB-Cable's pair, back in on its input 1, through a strip onto the call ring. Then the engine is killed: the
/// restart reopens VB-Cable and the call ring resumes. Nothing reaches speakers. Refuses while another app runs
/// VB-Cable unless `PF_VB_SHARED=1`. Run alone: `cargo test -p pf-engine --test process -- --ignored core_audio`.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "needs VB-Cable, idle, at 48 kHz"]
fn core_audio_through_shared_memory_on_vb_cable_survives_an_engine_restart() {
    use pf_audio_io::Backend;
    let vb = pf_audio_io::mac::CoreAudio
        .devices()
        .unwrap()
        .into_iter()
        .find(|d| d.name.contains("VB-Cable"))
        .expect("VB-Cable installed"); // never any other device: speakers and headphones stay closed
    // PF_VB_SHARED=1 runs it anyway: the control at the end (silence once the tone stops) shows the audio was ours.
    assert!(
        std::env::var_os("PF_VB_SHARED").is_some() || !pf_audio_io::mac::running_somewhere(&vb.id).unwrap(),
        "another app is running VB-Cable; close it first (or PF_VB_SHARED=1)"
    );
    assert_eq!(
        vb.sample_rates,
        [pf_audio::SampleRate::ENGINE],
        "VB-Cable must already run at 48 kHz"
    );

    let (client, notices, mut reader) = start("coreaudio", &[]);
    let slots = client.friends();
    let mut friends = slots.claim().unwrap();
    slots.set_gain(friends.slot(), 1.0); // a claimed slot plays silent until its gain is set
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let feeding = {
        let stop = std::sync::Arc::clone(&stop);
        std::thread::spawn(move || {
            let chunk = vec![TONE; 2 * 240]; // 5 ms of stereo, a DC "tone": exact through VB-Cable
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                while friends.queued() < 2 * 2_400 && friends.write(&chunk) {}
                std::thread::sleep(Duration::from_millis(5));
            }
        })
    };
    client.send(&Request::Strips {
        strips: vec![strip(vec![])],
    });
    client.send(&Request::Open {
        device: DeviceSpec {
            backend: BackendKind::CoreAudio,
            id: vb.id.0.clone(),
            sample_rate: 48_000,
            buffer: 128,
            inputs: 2,
            outputs: 2,
        },
    });
    wait_for(&notices, Duration::from_secs(10), |n| {
        matches!(n, Notice::Engine(EngineEvent::Opened { .. }))
    });
    let before = call_peak(&mut reader, Duration::from_millis(600));
    assert!(
        before > 0.15,
        "the friend's tone back through VB-Cable reaches the call ring: {before}"
    );

    kill(client.engine_pid().unwrap());
    wait_for(&notices, Duration::from_secs(10), |n| *n == Notice::Restarted);
    wait_for(&notices, Duration::from_secs(10), |n| {
        matches!(n, Notice::Engine(EngineEvent::Opened { .. }))
    });
    let after = call_peak(&mut reader, Duration::from_millis(600));
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    feeding.join().unwrap();
    call_peak(&mut reader, Duration::from_millis(300)); // drains what was queued: the friends ring, VB-Cable's loop
    let control = call_peak(&mut reader, Duration::from_millis(400));
    eprintln!("Core Audio on VB-Cable: call ring {before} before the kill, {after} after, {control} with the tone off");
    assert!(after > 0.15, "the call ring resumes after the restart: {after}");
    assert!(
        control < 0.01,
        "with the tone off the call ring is quiet, so the audio was ours: {control}"
    );
}

// ---- #967's review and #979 ----

fn state_dir(test: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("pf-engine-test-{}-{test}", std::process::id()))
}

/// A test stand-in for a plug-in (`--test-inserts`), misbehaving as its class says; `state` is its saved state.
fn test_plugin(class: &str, state: &[u8]) -> SlotSpec {
    SlotSpec {
        uid: format!("test:{class}"),
        name: class.into(),
        insert: InsertSpec::Vst3 {
            bundle: "pf-engine:test".into(),
            class: class.into(),
            component: state.to_vec(),
            controller: Vec::new(),
            instrument: false,
        },
        bypass: false,
    }
}

fn opened(n: &Notice) -> bool {
    matches!(n, Notice::Engine(EngineEvent::Opened { .. }))
}

fn latency_of(n: &Notice, strip: usize, frames: usize) -> bool {
    *n == Notice::Engine(EngineEvent::Latency { strip, frames })
}

/// Review finding 1: plug-ins print, and the engine's stdout once carried the events. Now they go to a capped
/// log, read all the while, and the events keep coming on their own pipe.
#[test]
fn a_plugins_stdout_line_doesnt_end_the_apps_event_stream() {
    let (client, notices, mut reader) = start("stdout", &["--test-inserts"]);
    client.send(&Request::Strips {
        strips: vec![strip(vec![Some(test_plugin("print", &[]))])],
    });
    open_null(&client);
    wait_for(&notices, Duration::from_secs(10), opened);
    for _ in 0..3 {
        client.send(&Request::Devices {
            backend: BackendKind::Null,
        });
        wait_for(&notices, Duration::from_secs(5), |n| {
            matches!(n, Notice::Engine(EngineEvent::Devices { .. }))
        });
    }
    assert!((call_peak(&mut reader, Duration::from_millis(300)) - TONE).abs() < 0.01);
    let log = std::fs::read_to_string(state_dir("stdout").join("engine.log")).unwrap();
    assert!(log.contains("plug-in says"), "the log has what it printed");
    assert!(log.len() as u64 <= (1 << 20) + 100, "capped: {} bytes", log.len());
    assert!(client.engine_pid().is_some());
}

/// Review findings 2 and 6, and #968's ask: a knob turned in a plug-in's editor (lookahead on) re-activates it
/// with its new latency, which reaches the strip's compensation; its state is read on the engine's main thread
/// (a stand-in that answers only there, as JUCE plug-ins do), reaches the app, and a restart brings it back.
#[test]
fn a_plugins_state_and_latency_round_trip_through_the_main_thread_and_a_restart() {
    let (client, notices, _reader) = start("state", &["--test-inserts"]);
    client.send(&Request::Strips {
        strips: vec![strip(vec![Some(test_plugin("latency", &0_u32.to_le_bytes()))])],
    });
    open_null(&client);
    wait_for(&notices, Duration::from_secs(10), opened);
    client.send(&Request::OpenEditor { strip: 0, slot: 0 });
    wait_for(&notices, Duration::from_secs(5), |n| latency_of(n, 0, 64));
    let seen = wait_for(&notices, Duration::from_secs(5), |n| {
        matches!(n, Notice::Engine(EngineEvent::State { .. }))
    });
    assert_eq!(
        seen.last(),
        Some(&Notice::Engine(EngineEvent::State {
            strip: 0,
            slot: 0,
            uid: "test:latency".into(),
            component: 64_u32.to_le_bytes().to_vec(),
            controller: Vec::new(),
        }))
    );

    kill(client.engine_pid().unwrap());
    wait_for(&notices, Duration::from_secs(10), |n| *n == Notice::Restarted);
    wait_for(&notices, Duration::from_secs(10), opened);
    wait_for(&notices, Duration::from_secs(5), |n| latency_of(n, 0, 64));
}

/// Review finding 2 (#979): adding a strip above keeps the others' plug-ins running, state and all, instead of
/// reloading them from what the app last sent.
#[test]
fn a_strips_change_carries_the_running_plugins_instead_of_reloading_them() {
    let (client, notices, _reader) = start("carry", &["--test-inserts"]);
    let amp = || strip(vec![Some(test_plugin("latency", &0_u32.to_le_bytes()))]);
    client.send(&Request::Strips { strips: vec![amp()] });
    open_null(&client);
    wait_for(&notices, Duration::from_secs(10), opened);
    client.send(&Request::OpenEditor { strip: 0, slot: 0 });
    wait_for(&notices, Duration::from_secs(5), |n| latency_of(n, 0, 64));
    // the app's own copy of the strip, as it had it: the plug-in's state from before the knob
    client.send(&Request::Strips {
        strips: vec![strip(vec![]), amp()],
    });
    let seen = wait_for(&notices, Duration::from_secs(5), |n| {
        matches!(n, Notice::Engine(EngineEvent::State { strip: 1, .. }))
    });
    assert!(
        seen.contains(&Notice::Engine(EngineEvent::State {
            strip: 1,
            slot: 0,
            uid: "test:latency".into(),
            component: 64_u32.to_le_bytes().to_vec(),
            controller: Vec::new(),
        })),
        "the running plug-in moved to strip 2 with its own state: {seen:?}"
    );
    assert!(
        !seen.iter().any(|n| latency_of(n, 1, 0)),
        "not reloaded at its old state: {seen:?}"
    );
}

/// #979: a slot moved to another strip takes its plug-in, and its latency, along.
#[test]
fn a_moved_slot_takes_its_running_plugin_and_latency_to_the_other_strip() {
    let (client, notices, _reader) = start("move", &["--test-inserts"]);
    client.send(&Request::Strips {
        strips: vec![
            strip(vec![Some(test_plugin("latency", &96_u32.to_le_bytes()))]),
            strip(vec![]),
        ],
    });
    open_null(&client);
    wait_for(&notices, Duration::from_secs(10), |n| latency_of(n, 0, 96));
    client.send(&Request::Move {
        from: (0, 0),
        to: (1, 4),
    });
    let seen = wait_for(&notices, Duration::from_secs(5), |n| latency_of(n, 1, 96));
    assert!(seen.iter().any(|n| latency_of(n, 0, 0)), "{seen:?}");
}

/// Review finding 8: a plug-in deadlocked in its processing is found (the audio thread stops while the marker
/// names it), killed and blamed like a crash: twice in a minute and it's bypassed.
#[test]
fn a_plugin_hung_in_its_processing_is_killed_and_bypassed_on_its_second_hang() {
    let (client, notices, mut reader) = start("hang-audio", &["--test-inserts"]);
    client.send(&Request::Strips {
        strips: vec![strip(vec![None, Some(test_plugin("hang-audio", &[]))])],
    });
    open_null(&client);
    let seen = wait_for(&notices, Duration::from_secs(20), |n| {
        matches!(n, Notice::Bypassed { .. })
    });
    assert!(matches!(
        seen.last(),
        Some(Notice::Bypassed { strip: 0, slot: 1, name, .. }) if name == "hang-audio"
    ));
    wait_for(&notices, Duration::from_secs(10), opened);
    assert!((call_peak(&mut reader, Duration::from_millis(400)) - TONE).abs() < 0.01);
}

/// Review finding 8: a main thread stuck in a plug-in (its editor deadlocked) stops beating and is restarted.
#[test]
fn an_engine_whose_main_thread_hangs_is_restarted() {
    let (client, notices, mut reader) = start("hang-editor", &["--test-inserts"]);
    client.send(&Request::Strips {
        strips: vec![strip(vec![Some(test_plugin("hang-editor", &[]))])],
    });
    open_null(&client);
    wait_for(&notices, Duration::from_secs(10), opened);
    let pid = client.engine_pid();
    client.send(&Request::OpenEditor { strip: 0, slot: 0 });
    // 2 s; on a loaded machine the editor can open before the first beat, which has the start-up's 20 s
    wait_for(&notices, Duration::from_secs(25), |n| *n == Notice::Restarting);
    wait_for(&notices, Duration::from_secs(10), opened);
    assert_ne!(client.engine_pid(), pid);
    assert!((call_peak(&mut reader, Duration::from_millis(300)) - TONE).abs() < 0.01);
}

/// Review finding 4: a plug-in that crashes in its load is the one blamed (not the one running meanwhile), and
/// the strip keeps its other plug-in.
#[test]
fn a_plugin_that_crashes_while_loading_is_bypassed_and_the_others_kept() {
    let (client, notices, _reader) = start("abort-load", &["--test-inserts"]);
    client.send(&Request::Strips {
        strips: vec![strip(vec![Some(test_plugin("latency", &32_u32.to_le_bytes()))])],
    });
    open_null(&client);
    wait_for(&notices, Duration::from_secs(10), |n| latency_of(n, 0, 32));
    client.send(&Request::Place {
        strip: 0,
        slot: 1,
        insert: Some(test_plugin("abort-load", &[])),
    });
    let seen = wait_for(&notices, Duration::from_secs(15), |n| {
        matches!(n, Notice::Bypassed { .. })
    });
    assert!(matches!(
        seen.last(),
        Some(Notice::Bypassed { strip: 0, slot: 1, name, .. }) if name == "abort-load"
    ));
    wait_for(&notices, Duration::from_secs(10), |n| latency_of(n, 0, 32));
}

/// Review finding 5: a request too big for the pipe is refused with a `Failed`, not sent into a crash loop.
#[test]
fn an_oversized_plugin_state_is_refused_with_a_failed_and_the_engine_runs_on() {
    let (client, notices, mut reader) = start("oversized", &["--test-inserts"]);
    client.send(&Request::Strips {
        strips: vec![strip(vec![])],
    });
    open_null(&client);
    wait_for(&notices, Duration::from_secs(10), opened);
    client.send(&Request::Place {
        strip: 0,
        slot: 0,
        insert: Some(test_plugin("latency", &vec![0; 50 << 20])),
    });
    wait_for(
        &notices,
        Duration::from_secs(5),
        |n| matches!(n, Notice::Engine(EngineEvent::Failed { what, at: Some((0, 0)), .. }) if what == "request"),
    );
    let pid = client.engine_pid();
    assert!((call_peak(&mut reader, Duration::from_millis(500)) - TONE).abs() < 0.01);
    assert_eq!(client.engine_pid(), pid, "no restart");
}

/// #979: a Low latency strip goes to friends on the instrument track, the voice track keeps the rest.
#[test]
fn a_low_latency_strip_reaches_the_instrument_track_and_not_the_voice_track() {
    let (mut client, notices, mut voice) = start("instrument", &[]);
    let mut instrument = client.instrument_reader().unwrap();
    let mut guitar = strip(vec![]);
    guitar.instrument = true;
    client.send(&Request::Strips { strips: vec![guitar] });
    open_null(&client);
    wait_for(&notices, Duration::from_secs(10), opened);
    std::thread::sleep(Duration::from_millis(100));
    let mut buf = vec![0.0; 1 << 15];
    let _ = (voice.read(&mut buf), instrument.read(&mut buf));
    assert!((call_peak(&mut instrument, Duration::from_millis(300)) - TONE).abs() < 0.01);
    assert_eq!(call_peak(&mut voice, Duration::from_millis(100)), 0.0);
}

/// #1171 Into the call: the track bus (the backing track here) reaches friends on the instrument track while its
/// Send is on, and Send off silences it there; never on the voice track.
#[test]
fn the_track_bus_reaches_the_instrument_track_while_sent_and_send_off_silences_it() {
    let (mut client, notices, mut voice) = start("track-send", &[]);
    let mut instrument = client.instrument_reader().unwrap();
    let wav = state_dir("track-send").join("song.wav");
    std::fs::create_dir_all(wav.parent().unwrap()).unwrap();
    std::fs::write(
        &wav,
        pf_files::wav_bytes(&[vec![0.5_f32; 48_000]], pf_files::Depth::Int24, 48_000, &mut || 0.0).unwrap(),
    )
    .unwrap();
    client.send(&Request::TrackSend { on: true });
    open_null(&client);
    wait_for(&notices, Duration::from_secs(10), opened);
    client.send(&Request::Backing { path: Some(wav) });
    let end = Instant::now() + Duration::from_secs(5);
    while client.backing().len == 0 && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
    }
    client.send(&Request::BackingSet {
        playing: true,
        looped: true,
        gain: 1.0,
    });
    std::thread::sleep(Duration::from_millis(100));
    let mut buf = vec![0.0; 1 << 15];
    let _ = (voice.read(&mut buf), instrument.read(&mut buf));
    let peak = call_peak(&mut instrument, Duration::from_millis(300));
    assert!((peak - 0.5).abs() < 0.01, "sent: {peak} {:?}", client.backing());
    assert_eq!(
        call_peak(&mut voice, Duration::from_millis(100)),
        0.0,
        "not on the voice track"
    );
    client.send(&Request::TrackSend { on: false });
    std::thread::sleep(Duration::from_millis(100));
    let _ = instrument.read(&mut buf);
    assert_eq!(
        call_peak(&mut instrument, Duration::from_millis(300)),
        0.0,
        "Send off silences it"
    );
}

/// Review finding 7 (Windows): an editor's modal loop (a window drag, a file dialog) doesn't hold up the mix.
#[cfg(windows)]
#[test]
fn a_mute_lands_while_an_editor_runs_a_modal_loop() {
    let (client, notices, mut reader) = start("modal", &["--test-inserts"]);
    client.send(&Request::Strips {
        strips: vec![strip(vec![Some(test_plugin("modal", &[]))])],
    });
    open_null(&client);
    wait_for(&notices, Duration::from_secs(10), opened);
    assert!(call_peak(&mut reader, Duration::from_millis(200)) > 0.2);
    client.send(&Request::OpenEditor { strip: 0, slot: 0 }); // a 1.5 s modal loop starts on its next pump
    std::thread::sleep(Duration::from_millis(200));
    client.send(&Request::Mix {
        strip: 0,
        mix: MixSpec {
            send: false,
            ..MixSpec::default()
        },
    });
    let sent = Instant::now();
    let mut buf = vec![0.0; 4_096];
    let mut quiet_at = None;
    while sent.elapsed() < Duration::from_millis(1_200) {
        let n = reader.read(&mut buf);
        if n > 0 && buf[..n].iter().all(|s| s.abs() < 1e-4) {
            quiet_at = Some(sent.elapsed());
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let quiet = quiet_at.expect("Send off never landed during the modal loop");
    assert!(quiet < Duration::from_millis(400), "Send off took {quiet:?}");
}

/// The app's side of the orphan test, run by it in its own process.
#[test]
#[ignore = "run by an_engine_goes_with_its_app"]
fn orphan_app() {
    if std::env::var_os("PF_ORPHAN_APP").is_none() {
        return;
    }
    let (client, notices, _reader) = start("orphan", &[]);
    open_null(&client);
    wait_for(&notices, Duration::from_secs(10), opened);
    println!("ENGINE {}", client.engine_pid().unwrap());
    for _ in 0..30 {
        // never outlives a failed test by long
        std::thread::sleep(Duration::from_secs(1));
    }
}

fn alive(pid: u32) -> bool {
    if cfg!(windows) {
        let out = std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).contains("pf-engine")
    } else {
        std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .output()
            .unwrap()
            .status
            .success()
    }
}

/// Review finding 8: an app killed outright never leaves its engine holding the interface (a job on Windows,
/// the stdin pipe's end elsewhere).
#[test]
fn an_engine_goes_with_its_app() {
    use std::io::BufRead;
    let mut app = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "orphan_app", "--ignored", "--nocapture", "--test-threads=1"])
        .env("PF_ORPHAN_APP", "1")
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let lines = std::io::BufReader::new(app.stdout.take().unwrap()).lines();
    let engine: u32 = lines
        .map_while(Result::ok)
        .find_map(|l| l.split("ENGINE ").nth(1).and_then(|p| p.trim().parse().ok())) // after libtest's "test … "
        .expect("the app said its engine");
    assert!(alive(engine));
    app.kill().unwrap();
    app.wait().unwrap();
    let end = Instant::now() + Duration::from_secs(6);
    while alive(engine) {
        assert!(Instant::now() < end, "the engine outlived its app");
        std::thread::sleep(Duration::from_millis(100));
    }
}

// ---- the mixer's asks (#979, #996) ----

/// The call bus's loudest sample once whatever came before has played out.
fn settled_peak(reader: &mut CallReader) -> f32 {
    let _ = call_peak(reader, Duration::from_millis(450)); // the gate's hold and release
    call_peak(reader, Duration::from_millis(300))
}

fn gate(strip: usize, on: bool, threshold_db: f32) -> Request {
    Request::Gate {
        strip,
        gate: pf_engine::GateSpec {
            on,
            threshold_db,
            strong: false,
            auto_level: false,
        },
    }
}

/// A mic strip's gate: a strip given one live (no `Strips`), closed by a threshold over the tone, opened by one
/// under it, and passing everything when off, each live.
#[test]
fn a_strips_gate_follows_its_threshold_live() {
    let (client, notices, mut reader) = start("gate", &[]);
    client.send(&Request::Strips {
        strips: vec![strip(vec![])],
    });
    open_null(&client);
    wait_for(&notices, Duration::from_secs(10), opened);
    assert!((settled_peak(&mut reader) - TONE).abs() < 0.01, "no gate yet");
    client.send(&gate(0, true, 0.0)); // the tone is at −12 dBFS
    assert!(settled_peak(&mut reader) < 0.01, "closed");
    client.send(&gate(0, true, -100.0));
    assert!((settled_peak(&mut reader) - TONE).abs() < 0.01, "open");
    client.send(&gate(0, false, 0.0));
    assert!((settled_peak(&mut reader) - TONE).abs() < 0.01, "off passes it");
    client.send(&gate(0, true, 0.0));
    assert!(settled_peak(&mut reader) < 0.01, "closed again");

    // a restart brings the gate back from the client's state
    kill(client.engine_pid().unwrap());
    wait_for(&notices, Duration::from_secs(10), |n| *n == Notice::Restarted);
    wait_for(&notices, Duration::from_secs(10), opened);
    assert!(settled_peak(&mut reader) < 0.01, "closed after a restart");
}

/// Strong noise suppression rides on the gate's spec: given live (a graph swap) and taken off again, the strip
/// keeps passing sound (`RNNoise` leaves a clean tone alone, so this guards the swap, not the suppression: that
/// is pf-audio's test).
#[test]
fn a_strips_strong_noise_suppression_turns_on_and_off_live() {
    let (client, notices, mut reader) = start("noise", &[]);
    client.send(&Request::Strips {
        strips: vec![strip(vec![])],
    });
    open_null(&client);
    wait_for(&notices, Duration::from_secs(10), opened);
    let strong = |strong| Request::Gate {
        strip: 0,
        gate: pf_engine::GateSpec {
            on: false,
            threshold_db: -100.0,
            strong,
            auto_level: false,
        },
    };
    client.send(&strong(true));
    let _ = settled_peak(&mut reader);
    assert!(
        (settled_peak(&mut reader) - TONE).abs() < 0.01,
        "Strong: the tone gets through"
    );
    client.send(&strong(false));
    assert!((settled_peak(&mut reader) - TONE).abs() < 0.01, "off passes it");
}

/// Polls `holds` every 50 ms until it's true `times` reads in a row, or 5 s pass (a loaded machine is slow).
fn until(times: u32, mut holds: impl FnMut() -> bool) -> bool {
    let (end, mut run) = (Instant::now() + Duration::from_secs(5), 0);
    while Instant::now() < end {
        run = if holds() { run + 1 } else { 0 };
        if run >= times {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

/// The watchdog took nothing for a hang (#1396: a long load that had just ended).
fn never_restarted(notices: &Receiver<Notice>) {
    let restarted = notices.try_iter().any(|n| matches!(n, Notice::Restarting));
    assert!(!restarted, "the engine was killed and started again");
}

/// Protect: a strip trimmed 24 dB over full scale shows its gain reduction in the meters; turned off, none.
#[test]
fn protect_reports_its_gain_reduction_and_turns_off() {
    let (client, notices, _reader) = start("protect", &[]);
    let mut hot = strip(vec![]);
    hot.mix.trim_db = 24.0;
    client.send(&Request::Strips { strips: vec![hot] });
    open_null(&client);
    wait_for(&notices, Duration::from_secs(10), opened);
    assert!(until(1, || client.protect_reduction_db() < -6.0), "reduction");
    client.send(&Request::Protect { on: false });
    // 300 ms of nothing: each read is the most since the last
    assert!(
        until(6, || client.protect_reduction_db() == 0.0),
        "off: nothing turned down"
    );
    client.send(&Request::Protect { on: true });
    assert!(until(1, || client.protect_reduction_db() < -6.0), "on again");
}

// ---- ASIO's follow-ups (#1008) and the device policy (#1027) ----

/// A device another app moved off 48 kHz (ASIO's control panel) is closed and says so, plainly, until the app
/// opens it again: no reopening by itself, no restart of the engine.
#[test]
fn a_sample_rate_change_closes_the_device_until_it_is_picked_again() {
    let (client, notices, mut reader) = start("rate", &[]);
    client.send(&Request::Strips {
        strips: vec![strip(vec![])],
    });
    open(&client, "null-rate-once");
    wait_for(&notices, Duration::from_secs(10), opened);
    let pid = client.engine_pid();
    let seen = wait_for(
        &notices,
        Duration::from_secs(5),
        |n| matches!(n, Notice::Engine(EngineEvent::Ended { reason }) if reason.contains("off 48 kHz")),
    );
    assert!(!seen.contains(&Notice::Restarting), "{seen:?}");
    stays_closed(&notices);
    assert_eq!(client.engine_pid(), pid, "the same engine");
    open(&client, "null-rate-once"); // picked again
    wait_for(&notices, Duration::from_secs(5), opened);
    assert!((call_peak(&mut reader, Duration::from_millis(300)) - TONE).abs() < 0.01);
}

/// No `Opened` for 2.5 s (the old client reopened after 500 ms).
fn stays_closed(notices: &Receiver<Notice>) {
    let end = Instant::now() + Duration::from_millis(2500);
    while let Ok(n) = notices.recv_timeout(end.saturating_duration_since(Instant::now())) {
        assert!(!opened(&n), "reopened by itself");
    }
}

/// An unplugged device is closed and says so until the app opens it again.
#[test]
fn an_unplugged_device_is_closed_until_it_is_picked_again() {
    let (client, notices, _reader) = start("ended", &[]);
    client.send(&Request::Strips {
        strips: vec![strip(vec![])],
    });
    open(&client, "null-ends-once");
    wait_for(&notices, Duration::from_secs(10), opened);
    let pid = client.engine_pid();
    let seen = wait_for(
        &notices,
        Duration::from_secs(5),
        |n| matches!(n, Notice::Engine(EngineEvent::Ended { reason }) if reason.contains("unplugged")),
    );
    assert!(!seen.contains(&Notice::Restarting), "{seen:?}");
    stays_closed(&notices);
    // a restart doesn't reopen it either: the client forgot it
    kill(client.engine_pid().unwrap());
    wait_for(&notices, Duration::from_secs(10), |n| *n == Notice::Restarted);
    stays_closed(&notices);
    assert_ne!(client.engine_pid(), pid);
}

/// A driver that asks to be reset (ASIO) is reopened by the engine at once, with no `Ended`.
#[test]
fn a_driver_reset_reopens_by_itself() {
    let (client, notices, mut reader) = start("reset", &[]);
    client.send(&Request::Strips {
        strips: vec![strip(vec![])],
    });
    open(&client, "null-resets-once");
    wait_for(&notices, Duration::from_secs(10), opened);
    let seen = wait_for(&notices, Duration::from_secs(5), opened);
    assert!(
        !seen
            .iter()
            .any(|n| matches!(n, Notice::Engine(EngineEvent::Ended { .. })) || *n == Notice::Restarting),
        "{seen:?}"
    );
    assert!((call_peak(&mut reader, Duration::from_millis(300)) - TONE).abs() < 0.01);
}

/// #1375's review: a named input that isn't plugged in is refused, whatever the app believes; never another mic.
#[test]
fn a_named_input_that_isnt_there_is_refused() {
    let (client, notices, mut reader) = start("gone", &[]);
    client.send(&Request::Strips {
        strips: vec![strip(vec![])],
    });
    client.send(&Request::OpenInput {
        input: InputPick {
            label: "Microphone (Yeti)".into(),
            id: String::new(),
            others: vec!["Null (test)".into()],
            backend: BackendKind::Null,
            output: None,
            shared: true,
            browser_mics: Vec::new(),
            friends_output: String::new(),
            sample_rate: 48_000,
            buffer: 128,
            inputs: 2,
            outputs: 2,
        },
    });
    let refused = |n: &Notice| matches!(n, Notice::Engine(EngineEvent::Failed { what, reason, .. }) if what == "open" && reason.contains("isn't plugged in"));
    wait_for(&notices, Duration::from_secs(10), refused);
    assert_eq!(call_peak(&mut reader, Duration::from_millis(300)), 0.0);
}

/// A Low latency strip's input opened by the policy: the null list stands in for Windows audio's endpoints, and
/// the label names the input as the app lists it.
#[test]
fn an_input_opened_by_the_policy_says_what_it_picked_and_runs() {
    let (client, notices, mut reader) = start("pick", &[]);
    client.send(&Request::Strips {
        strips: vec![strip(vec![])],
    });
    client.send(&Request::OpenInput {
        input: InputPick {
            label: "Default - Null (test)".into(),
            id: String::new(),
            others: Vec::new(),
            backend: BackendKind::Null,
            output: None,
            shared: false,
            browser_mics: Vec::new(),
            friends_output: String::new(),
            sample_rate: 48_000,
            buffer: 128,
            inputs: 2,
            outputs: 2,
        },
    });
    let seen = wait_for(&notices, Duration::from_secs(10), opened);
    let picked = Notice::Engine(EngineEvent::Picked {
        device: "Null (test)".into(),
        path: "Null (test)".into(),
        refused: None,
        driver: None,
    });
    assert!(seen.contains(&picked), "{seen:?}");
    assert!((call_peak(&mut reader, Duration::from_millis(300)) - TONE).abs() < 0.01);
}

/// A close sent while an open blocks (Windows audio's exclusive check) cancels that open: it never runs.
#[test]
fn a_close_during_a_blocking_open_cancels_it() {
    let (client, notices, _reader) = start("cancel", &[]);
    open(&client, "null-slow-open");
    std::thread::sleep(Duration::from_millis(100));
    client.send(&Request::Close);
    stays_closed(&notices);
    client.send(&Request::Devices {
        backend: BackendKind::Null,
    });
    wait_for(&notices, Duration::from_secs(5), |n| {
        matches!(n, Notice::Engine(EngineEvent::Devices { .. }))
    });
}
/// A driver that can't be listed while it's open (ASIO loads every driver to list) still answers `Devices`:
/// the engine listed before it opened.
#[test]
fn devices_listed_while_a_busy_driver_is_open_come_from_the_list_made_before_it_opened() {
    let (client, notices, _reader) = start("busy", &[]);
    client.send(&Request::Strips {
        strips: vec![strip(vec![])],
    });
    open(&client, "null-lists-busy");
    wait_for(&notices, Duration::from_secs(10), opened);
    client.send(&Request::Devices {
        backend: BackendKind::Null,
    });
    let seen = wait_for(&notices, Duration::from_secs(5), |n| {
        matches!(
            n,
            Notice::Engine(EngineEvent::Devices { .. } | EngineEvent::Failed { .. })
        )
    });
    let Some(Notice::Engine(EngineEvent::Devices { devices, .. })) = seen.last() else {
        panic!("{seen:?}");
    };
    assert_eq!(devices.first().map(|d| d.id.as_str()), Some("null"));
}

// ---- the measured round trip (#934) ----

fn round_trip(notices: &Receiver<Notice>) -> Option<u32> {
    let seen = wait_for(notices, Duration::from_secs(5), |n| {
        matches!(
            n,
            Notice::Engine(EngineEvent::RoundTrip { .. } | EngineEvent::Failed { .. })
        )
    });
    match seen.last() {
        Some(Notice::Engine(EngineEvent::RoundTrip { frames })) => *frames,
        other => panic!("{other:?}"),
    }
}

/// On a loopback (the null device's inputs are its outputs a block later) the round trip is one block, at each
/// buffer size; an input nothing's looped to answers none; with no device it's refused.
#[test]
fn the_round_trip_is_measured_on_a_loopback_at_each_buffer_size() {
    let (client, notices, _reader) = start("round-trip", &[]);
    // a measure isn't state the client resends: it waits for the engine
    wait_for(&notices, Duration::from_secs(10), |n| {
        *n == Notice::Engine(EngineEvent::Ready)
    });
    let measure = Request::Measure { output: 0, input: 0 };
    client.send(&measure); // no device yet: refused
    wait_for(
        &notices,
        Duration::from_secs(5),
        |n| matches!(n, Notice::Engine(EngineEvent::Failed { what, .. }) if what == "measure"),
    );
    for buffer in [64, 128, 256] {
        client.send(&Request::Open {
            device: DeviceSpec {
                backend: BackendKind::Null,
                id: "null-loopback".into(),
                sample_rate: 48_000,
                buffer,
                inputs: 2,
                outputs: 2,
            },
        });
        wait_for(&notices, Duration::from_secs(10), opened);
        client.send(&measure);
        assert_eq!(round_trip(&notices), Some(buffer), "at {buffer} frames");
    }
    open_null(&client); // its input 1 is silent: nothing comes back
    wait_for(&notices, Duration::from_secs(10), opened);
    client.send(&Request::Measure { output: 0, input: 1 });
    assert_eq!(round_trip(&notices), None);
}

#[test]
fn the_jam_song_plays_on_the_output_pair_and_its_playhead_moves_loops_and_stops() {
    let (mut client, notices, _call) = start("jam", &[]);
    let wav = state_dir("jam").join("take.wav");
    let one_second = vec![0.5_f32; 48_000];
    std::fs::write(
        &wav,
        pf_files::wav_bytes(&[one_second], pf_files::Depth::Int24, 48_000, &mut || 0.0).unwrap(),
    )
    .unwrap();
    let mut played = client.played_reader().unwrap();
    let jam = client.jam();
    jam.send(&Request::JamSong {
        private: false,
        tracks: vec![JamTrack {
            gain: 1.0,
            pan: 0.0,
            mono: false,
            mute: false,
            stem: None,
            rack: 0,
            notes: Vec::new(),
            pieces: vec![JamPiece {
                path: wav,
                start: 0.0,
                at: 0.0,
                len: 48_000.0,
                gain: 1.0,
                fade_in: 0.0,
                fade_out: 0.0,
            }],
        }],
    });
    open_null(&client);
    wait_for(&notices, Duration::from_secs(10), |n| {
        matches!(n, Notice::Engine(EngineEvent::Opened { .. }))
    });
    assert_eq!(jam.position(), (0.0, false));
    jam.send(&Request::JamLoop {
        span: Some((0.0, 24_000.0)),
    });
    jam.send(&Request::JamPlay { from: 0.0, lead: 0.0 });
    // the song's 0.5 reaches the pair (what it played) once the loader has decoded it
    let (mut buf, mut peak, end) = (vec![0.0; 4_096], 0.0_f32, Instant::now() + Duration::from_secs(5));
    while peak < 0.4 && Instant::now() < end {
        let n = played.read(&mut buf);
        peak = buf[..n].iter().fold(peak, |m, s| m.max(s.abs()));
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!((peak - 0.5).abs() < 0.01, "played peak {peak}");
    let (pos, playing) = jam.position();
    assert!(playing && pos < 24_000.0, "{pos} stays in the cycle");
    jam.send(&Request::JamLoop { span: None });
    jam.send(&Request::JamSeek { to: 96_000.0 });
    std::thread::sleep(Duration::from_millis(200));
    jam.send(&Request::JamStop);
    std::thread::sleep(Duration::from_millis(100));
    let (stopped, playing) = jam.position();
    assert!(!playing && stopped > 96_000.0, "{stopped}");
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(jam.position().0, stopped, "stopped, it stays");
}

/// A take on the null loopback (the song's output back on input 1 a block later) of a song with a click at
/// 0.5 s: placed by its `.done` as the app places it (the playhead at its first frame, less its latency, the
/// round trip Measure found on the device), the click lands on 0.5 s within a few frames, at 48 kHz and
/// on a device held at 44.1 kHz (converted: the song keeps its speed and the take its place).
#[test]
#[allow(clippy::too_many_lines, reason = "one take per device, read top to bottom")]
fn a_take_of_the_loopback_lands_on_the_sample_at_48_and_converted_from_44_1() {
    const CLICK: usize = 24_000;
    let (client, notices, _call) = start("take", &[]);
    let dir = state_dir("take");
    let wav = dir.join("click.wav");
    let mut song = vec![0.0_f32; 96_000];
    song[CLICK] = 0.9;
    std::fs::write(
        &wav,
        pf_files::wav_bytes(&[song], pf_files::Depth::Int24, 48_000, &mut || 0.0).unwrap(),
    )
    .unwrap();
    let jam = client.jam();
    client.send(&Request::Strips {
        strips: vec![strip(vec![])],
    });
    jam.send(&Request::JamSong {
        private: false,
        tracks: vec![JamTrack {
            gain: 1.0,
            pan: 0.0,
            mono: false,
            mute: false,
            stem: None,
            rack: 0,
            notes: Vec::new(),
            pieces: vec![JamPiece {
                path: wav,
                start: 0.0,
                at: 0.0,
                len: 96_000.0,
                gain: 1.0,
                fade_in: 0.0,
                fade_out: 0.0,
            }],
        }],
    });
    for (id, rate) in [("null-loopback", 48_000.0), ("null-loopback-44k", 44_100.0)] {
        open(&client, id);
        let seen = wait_for(&notices, Duration::from_secs(10), opened);
        if rate < 48_000.0 {
            assert!(
                seen.iter()
                    .any(|n| matches!(n, Notice::Engine(EngineEvent::Picked { path, .. })
                    if path.ends_with("44.1 kHz (converted to 48)"))),
                "{seen:?}"
            );
        }
        std::thread::sleep(Duration::from_millis(300)); // the song decoded
        let take = dir.join(format!("{id}.flac"));
        let _ = std::fs::remove_file(&take);
        // #1120: Measure's round trip places the take from now on (kept for this device): no adjust needed
        client.send(&Request::Measure { output: 0, input: 0 });
        assert!(round_trip(&notices).is_some(), "{id}");
        assert!(dir.join("round-trips.json").exists(), "kept");
        jam.send(&Request::JamArm {
            takes: vec![JamArmTake {
                strip: 0,
                path: take.clone(),
                dry: false,
            }],
            adjust: 0.0,
        });
        jam.send(&Request::JamRecord {
            on: true,
            until: None,
            from: None,
        });
        jam.send(&Request::JamPlay {
            from: 4_800.0,
            lead: 2_400.0,
        });
        // #1206: until this play reaches the callback, the playhead reads where the last leg left it (past 40 000)
        let (end, mut played) = (Instant::now() + Duration::from_secs(5), false);
        while Instant::now() < end {
            let at = jam.position().0;
            played |= at < 40_000.0;
            if played && at >= 40_000.0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        jam.send(&Request::JamStop);
        let done = take.with_extension("flac.done");
        let end = Instant::now() + Duration::from_secs(5);
        while !done.exists() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        let d: JamTakeDone = serde_json::from_slice(&std::fs::read(&done).unwrap()).unwrap();
        assert_eq!(
            (d.at, d.head, d.dropped, d.error.as_deref()),
            (4_800, 2_400, 0, None),
            "{d:?}"
        );
        let audio = pf_files::decode(std::fs::read(&take).unwrap(), Some("flac")).unwrap();
        assert_eq!(
            (audio.channels, audio.samples.len() as u64),
            (1, d.frames),
            "a mono strip, every frame"
        );
        let k = audio
            .samples
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
            .map(|(i, _)| i as f64)
            .unwrap();
        let landed = d.at as f64 + (k - d.head as f64) - d.latency;
        assert!(
            (landed - CLICK as f64).abs() <= 3.0,
            "{id}: the click landed at {landed} ({d:?})"
        );
        // its speed: the next second of song time took a second of the device's clock
        let (from, t0) = (jam.position().0, Instant::now());
        jam.send(&Request::JamPlay { from: 0.0, lead: 0.0 });
        std::thread::sleep(Duration::from_millis(1_000));
        let moved = jam.position().0 - from.min(0.0);
        let secs = t0.elapsed().as_secs_f64();
        assert!(
            (moved / 48_000.0 - secs).abs() < 0.15,
            "{id}: {moved} samples in {secs} s"
        );
        jam.send(&Request::JamStop);
    }
}

/// `<file>.done` as it comes, unasked.
fn done_of(take: &std::path::Path) -> JamTakeDone {
    let done = take.with_extension("flac.done");
    let end = Instant::now() + Duration::from_secs(5);
    while !done.exists() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
    }
    serde_json::from_slice(&std::fs::read(&done).unwrap_or_else(|e| panic!("{}: {e}", done.display()))).unwrap()
}

/// #1120 and #1121 on the null loopback: a punched take ends by itself once its frames reach the punch-out plus its
/// latency (the strip's inserts' 96 frames and the loopback's block), on that block's edge, with no stop sent; its
/// dry copy is the strip's input, 96 frames of silence first, so it lines up with the take frame for frame (the test
/// plug-in reports latency without delaying: the take is the input itself) and lands the click on its sample.
#[test]
fn a_punched_take_ends_by_itself_and_its_dry_copy_lines_up() {
    const CLICK: usize = 24_000;
    const LATE: u32 = 96;
    let (client, notices, _call) = start("punch", &["--test-inserts"]);
    let dir = state_dir("punch");
    let wav = dir.join("click.wav");
    let mut song = vec![0.0_f32; 96_000];
    song[CLICK] = 0.9;
    std::fs::write(
        &wav,
        pf_files::wav_bytes(&[song], pf_files::Depth::Int24, 48_000, &mut || 0.0).unwrap(),
    )
    .unwrap();
    let jam = client.jam();
    client.send(&Request::Strips {
        strips: vec![strip(vec![Some(test_plugin("latency", &LATE.to_le_bytes()))])],
    });
    jam.send(&Request::JamSong {
        private: false,
        tracks: vec![JamTrack {
            gain: 1.0,
            pan: 0.0,
            mono: false,
            mute: false,
            stem: None,
            rack: 0,
            notes: Vec::new(),
            pieces: vec![JamPiece {
                path: wav,
                start: 0.0,
                at: 0.0,
                len: 96_000.0,
                gain: 1.0,
                fade_in: 0.0,
                fade_out: 0.0,
            }],
        }],
    });
    open(&client, "null-loopback");
    wait_for(&notices, Duration::from_secs(10), |n| latency_of(n, 0, LATE as usize));
    std::thread::sleep(Duration::from_millis(300)); // the song decoded
    let (wet, dry) = (dir.join("wet.flac"), dir.join("dry.flac"));
    let take = |path: &std::path::Path, dry| JamArmTake {
        strip: 0,
        path: path.to_owned(),
        dry,
    };
    jam.send(&Request::JamArm {
        takes: vec![take(&wet, false), take(&dry, true)],
        adjust: 128.0, // the loopback's block
    });
    let until = 30_000.0;
    jam.send(&Request::JamRecord {
        on: true,
        until: Some(until),
        from: None,
    });
    jam.send(&Request::JamPlay {
        from: 4_800.0,
        lead: 0.0,
    });
    let (wd, dd) = (done_of(&wet), done_of(&dry));
    assert!(jam.position().1, "the song plays on");
    jam.send(&Request::JamStop);
    assert_eq!(
        (wd.at, wd.head, wd.dropped, wd.error.as_deref()),
        (4_800, 0, 0, None),
        "{wd:?}"
    );
    assert_eq!(dd.latency, wd.latency, "placed alike");
    let need = until + wd.latency - 4_800.0;
    let past = wd.frames as f64 - need;
    assert!(
        (0.0..128.0).contains(&past),
        "ends on the first block edge past {need}: {wd:?}"
    );
    assert_eq!(dd.frames, wd.frames + u64::from(LATE));
    let (wa, da) = (
        pf_files::decode(std::fs::read(&wet).unwrap(), Some("flac")).unwrap(),
        pf_files::decode(std::fs::read(&dry).unwrap(), Some("flac")).unwrap(),
    );
    let late = LATE as usize;
    assert!(da.samples[..late].iter().all(|&x| x == 0.0), "its lag first");
    assert_eq!(
        &da.samples[late..],
        &wa.samples[..],
        "then the strip's input, frame for frame"
    );
    let peak = da
        .samples
        .iter()
        .enumerate()
        .max_by(|x, y| x.1.abs().total_cmp(&y.1.abs()))
        .map(|(i, _)| i as f64)
        .unwrap();
    let landed = dd.at as f64 + (peak - dd.head as f64) - dd.latency;
    assert!(
        (landed - CLICK as f64).abs() <= 3.0,
        "the dry click landed at {landed} ({dd:?})"
    );
}

/// #1281: the engine is dead, but the client hasn't seen it yet, when a take is armed: it's still told.
#[test]
fn a_take_armed_on_an_engine_that_just_died_is_told() {
    let (client, notices, _call) = start("deadtake", &[]);
    let dir = state_dir("deadtake");
    let jam = client.jam();
    open_null(&client);
    wait_for(&notices, Duration::from_secs(10), |n| {
        matches!(n, Notice::Engine(EngineEvent::Opened { .. }))
    });
    assert!(jam.running());
    let take = dir.join("t.flac");
    kill(client.engine_pid().unwrap());
    jam.send(&Request::JamArm {
        takes: vec![JamArmTake {
            strip: 0,
            path: take.clone(),
            dry: false,
        }],
        adjust: 0.0,
    });
    let d = done_of(&take);
    assert!(d.frames == 0 && d.error.is_some(), "{d:?}");
    wait_for(&notices, Duration::from_secs(10), |n| *n == Notice::Restarted);
    assert_eq!(jam.ended(), 1);
    assert!(jam.running());
}

/// #1245: an engine killed mid-take: the client closes the take for it, placed where it began, with every whole
/// frame that reached the disk; and a device close stops the song the app reads (it used to read on as playing).
#[test]
fn a_take_cut_by_an_engine_kill_still_lands_and_a_close_stops_the_song() {
    let (client, notices, _call) = start("killtake", &[]);
    let dir = state_dir("killtake");
    let jam = client.jam();
    client.send(&Request::Strips {
        strips: vec![strip(vec![])],
    });
    open_null(&client);
    wait_for(&notices, Duration::from_secs(10), |n| {
        matches!(n, Notice::Engine(EngineEvent::Opened { .. }))
    });
    let take = dir.join("t.flac");
    jam.send(&Request::JamArm {
        takes: vec![JamArmTake {
            strip: 0,
            path: take.clone(),
            dry: false,
        }],
        adjust: 0.0,
    });
    jam.send(&Request::JamRecord {
        on: true,
        until: None,
        from: None,
    });
    jam.send(&Request::JamPlay {
        from: 4_800.0,
        lead: 0.0,
    });
    std::thread::sleep(Duration::from_millis(500)); // ~24 000 frames: whole FLAC frames on the disk
    assert_eq!(jam.ended(), 0);
    kill(client.engine_pid().unwrap());
    let d = done_of(&take);
    assert_eq!(
        jam.ended(),
        1,
        "told by the time the take is closed, so the app doesn't arm the next piece"
    );
    let audio = pf_files::decode(std::fs::read(&take).unwrap(), Some("flac")).unwrap();
    assert_eq!((d.at, d.head, d.error.as_deref()), (4_800, 0, None), "{d:?}");
    assert!(
        d.frames >= 4_096 && d.frames.is_multiple_of(4_096),
        "whole frames: {d:?}"
    );
    assert!(
        audio.samples.len() as u64 >= d.frames,
        "{} decoded",
        audio.samples.len()
    );
    assert!(goes(&take.with_extension("flac.rec")), "closed once");

    wait_for(&notices, Duration::from_secs(10), |n| *n == Notice::Restarted);
    assert_eq!(jam.ended(), 1, "the app reads its transport stopped");
    jam.send(&Request::JamPlay { from: 0.0, lead: 0.0 });
    let until = |playing: bool| {
        let end = Instant::now() + Duration::from_secs(5);
        while jam.position().1 != playing && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        jam.position().1 == playing
    };
    assert!(until(true), "the reopened device plays the song");
    client.send(&Request::Close);
    assert!(until(false), "closed: the song the app reads stops");
}

#[test]
fn a_second_device_plays_into_an_aux_strip_and_the_output_moves_to_another_device() {
    let (client, notices, mut reader) = start("aux", &[]);
    let mut on_aux = strip(vec![]);
    on_aux.input = InputSpec::Aux(0);
    client.send(&Request::Strips { strips: vec![on_aux] });
    // set before the device opens: they start with it; a second null device's tone on input 1 plays in slot 0
    client.send(&Request::Aux {
        slot: 0,
        source: Some(AuxSource::Device {
            backend: BackendKind::Null,
            id: "null".into(),
            first_input: 0,
            mono: false,
        }),
    });
    // not on a Mac: listing apps there asks for Screen Recording (a hands-on check there, #959)
    let app = !cfg!(target_os = "macos");
    if app {
        client.send(&Request::Aux {
            slot: 1,
            source: Some(AuxSource::App {
                name: "no-such-app-979".into(),
            }),
        });
    }
    client.send(&Request::Monitor {
        on: true,
        first_output: 0,
    });
    open_null(&client);
    let seen = wait_for(&notices, Duration::from_secs(10), |n| match n {
        Notice::Engine(EngineEvent::Failed {
            what, at: Some((1, 0)), ..
        }) => app && what == "aux",
        Notice::Engine(EngineEvent::AuxRunning { slot: 0, .. }) => !app,
        _ => false,
    });
    assert!(
        seen.iter()
            .any(|n| matches!(n, Notice::Engine(EngineEvent::AuxRunning { slot: 0, .. }))),
        "{seen:?}"
    );
    let peak = call_peak(&mut reader, Duration::from_millis(500));
    assert!(
        (peak - TONE).abs() < 0.05, // a late block on a loaded machine: its edge, interpolated, overshoots
        "the side device's tone through the steered ring: {peak}"
    );

    client.send(&Request::Output {
        output: Some(OutputSpec {
            backend: BackendKind::Null,
            id: "null".into(),
            first_output: 0,
        }),
    });
    wait_for(&notices, Duration::from_secs(10), |n| {
        matches!(n, Notice::Engine(EngineEvent::OutputRunning { .. }))
    });
    assert!(
        call_peak(&mut reader, Duration::from_millis(200)) > 0.2,
        "the call goes on"
    );
    client.send(&Request::Output { output: None });
    client.send(&Request::Aux { slot: 0, source: None });
    std::thread::sleep(Duration::from_millis(200));
    let _ = call_peak(&mut reader, Duration::from_millis(100)); // what was in flight
    assert!(
        call_peak(&mut reader, Duration::from_millis(300)) < 0.001,
        "the slot emptied: silence"
    );
}

/// #1323: a mix of app or cable strips alone asks for no inputs: the output alone opens and clocks them, so the strip
/// plays and its take records, placed by its own path in.
#[test]
fn only_an_aux_strip_opens_the_output_alone_and_records() {
    let (client, notices, mut reader) = start("auxonly", &[]);
    let dir = state_dir("auxonly");
    let jam = client.jam();
    let mut on_aux = strip(vec![]);
    on_aux.input = InputSpec::Aux(0);
    client.send(&Request::Strips { strips: vec![on_aux] });
    client.send(&Request::Aux {
        slot: 0,
        source: Some(AuxSource::Device {
            backend: BackendKind::Null,
            id: "null".into(),
            first_input: 0,
            mono: false,
        }),
    });
    client.send(&Request::OpenInput {
        input: InputPick {
            label: String::new(),
            id: String::new(),
            others: Vec::new(),
            backend: BackendKind::Null,
            output: None,
            shared: true,
            browser_mics: Vec::new(),
            friends_output: String::new(),
            sample_rate: 48_000,
            buffer: 128,
            inputs: 0,
            outputs: 2,
        },
    });
    let seen = wait_for(&notices, Duration::from_secs(10), |n| {
        matches!(n, Notice::Engine(EngineEvent::AuxRunning { slot: 0, .. }))
    });
    assert!(
        seen.iter()
            .any(|n| matches!(n, Notice::Engine(EngineEvent::Picked { device, .. }) if device == "Null (test)")),
        "{seen:?}"
    );
    let peak = call_peak(&mut reader, Duration::from_millis(500));
    assert!((peak - TONE).abs() < 0.05, "the cable's tone: {peak}");
    let take = dir.join("app.flac");
    jam.send(&Request::JamArm {
        takes: vec![JamArmTake {
            strip: 0,
            path: take.clone(),
            dry: false,
        }],
        adjust: 0.0,
    });
    jam.send(&Request::JamRecord {
        on: true,
        until: None,
        from: None,
    });
    jam.send(&Request::JamPlay {
        from: 4_800.0,
        lead: 0.0,
    });
    std::thread::sleep(Duration::from_millis(500));
    jam.send(&Request::JamStop);
    let d = done_of(&take);
    assert_eq!(d.error, None, "{d:?}");
    assert!(d.frames >= 12_000, "it recorded: {d:?}");
    assert!(d.latency > 128.0, "its own path in (the ring's hold): {d:?}");
}

/// Mix mode: a track played into a stem reaches its `Jam` strip (its rack), is heard with the monitor off, never
/// reaches the call and never plays on the pair as well.
#[test]
fn a_stem_track_plays_through_its_jam_strip_only() {
    let (mut client, notices, mut reader) = start("stem", &[]); // first: it empties the folder
    let wav = state_dir("stem").join("take.wav");
    std::fs::write(
        &wav,
        pf_files::wav_bytes(&[vec![0.5_f32; 96_000]], pf_files::Depth::Int24, 48_000, &mut || 0.0).unwrap(),
    )
    .unwrap();
    let mut played = client.played_reader().unwrap();
    let jam = client.jam();
    let mut rack = strip(vec![]);
    rack.input = InputSpec::Jam(0);
    rack.mix.listen = true;
    client.send(&Request::Strips {
        strips: vec![strip(vec![]), rack],
    });
    jam.send(&Request::JamSong {
        private: false,
        tracks: vec![JamTrack {
            gain: 1.0,
            pan: 0.0,
            mono: false,
            mute: false,
            stem: Some(0),
            rack: 0,
            notes: Vec::new(),
            pieces: vec![JamPiece {
                path: wav,
                start: 0.0,
                at: 0.0,
                len: 96_000.0,
                gain: 1.0,
                fade_in: 0.0,
                fade_out: 0.0,
            }],
        }],
    });
    open_null(&client);
    wait_for(&notices, Duration::from_secs(10), |n| {
        matches!(n, Notice::Engine(EngineEvent::Opened { .. }))
    });
    jam.send(&Request::JamPlay { from: 0.0, lead: 0.0 });
    let (end, mut level, mut heard) = (Instant::now() + Duration::from_secs(5), 0.0_f32, 0.0_f32);
    while (level < 0.4 || heard < 0.4) && Instant::now() < end {
        level = level.max(client.strip_level(1).map_or(0.0, |l| l.peak));
        heard = heard.max(client.monitor_peak());
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!((level - 0.5).abs() < 0.01, "{level}");
    assert!((heard - 0.5).abs() < 0.01, "heard with the monitor off: {heard}");
    let peak = call_peak(&mut reader, Duration::from_millis(300));
    assert!((peak - TONE).abs() < 0.01, "only the voice on the call: {peak}");
    let mut buf = vec![0.0; 48_000];
    let n = played.read(&mut buf);
    assert!(buf[..n].iter().all(|&s| s == 0.0), "not on the pair as well");
}

/// A group's rack that moves or appears while its layout loads a slow plug-in: nothing gets louder than the track
/// is set, before, during or after; a reopened device still mixes it at that; and a group's rack has no dry take.
#[test]
#[allow(clippy::too_many_lines)] // one engine through each change in turn
fn a_track_group_keeps_its_level_while_a_layout_loads_and_through_a_reopen() {
    const SET: f32 = 0.05;
    let (client, notices, _reader) = start("group", &["--test-inserts"]);
    let wav = state_dir("group").join("take.wav");
    std::fs::write(
        &wav,
        pf_files::wav_bytes(
            &[vec![0.5_f32; 48_000 * 60]],
            pf_files::Depth::Int24,
            48_000,
            &mut || 0.0,
        )
        .unwrap(),
    )
    .unwrap();
    let jam = client.jam();
    let rack = |id, input, fader_db, slow: bool| {
        let slots = if slow {
            vec![Some(test_plugin("slower-load", &[]))]
        } else {
            vec![]
        };
        let mut s = strip(slots);
        (s.id, s.input) = (id, input);
        (s.mix.listen, s.mix.fader_db) = (true, fader_db);
        s
    };
    let song = |named: u32| Request::JamSong {
        private: false,
        tracks: vec![JamTrack {
            gain: 0.1,
            pan: 0.0,
            mono: false,
            mute: false,
            stem: Some(0),
            rack: named,
            notes: Vec::new(),
            pieces: vec![JamPiece {
                path: wav.clone(),
                start: 0.0,
                at: 0.0,
                len: 48_000.0 * 60.0,
                gain: 1.0,
                fade_in: 0.0,
                fade_out: 0.0,
            }],
        }],
    };
    let loudest = |time: Duration| {
        let (end, mut peak) = (Instant::now() + time, 0.0_f32);
        while Instant::now() < end {
            peak = peak.max(client.monitor_peak());
            std::thread::sleep(Duration::from_millis(2));
        }
        peak
    };
    let settles = |when: &str, want: f32| {
        let _ = loudest(Duration::from_millis(100));
        let peak = loudest(Duration::from_millis(200));
        assert!((peak - want).abs() < 0.005, "{peak}, not {want}, {when}");
    };
    client.send(&Request::Strips {
        strips: vec![rack(10, InputSpec::Bus(0), 0.0, false)],
    });
    jam.send(&song(10));
    open_null(&client);
    wait_for(&notices, Duration::from_secs(10), opened);
    jam.send(&Request::JamPlay { from: 0.0, lead: 0.0 });
    let _ = loudest(Duration::from_millis(400));
    settles("at the start", SET);
    // another rack takes its stem and it moves up, the new one's plug-in slow to load
    client.send(&Request::Strips {
        strips: vec![
            rack(11, InputSpec::Jam(0), 0.0, true),
            rack(10, InputSpec::Bus(1), 0.0, false),
        ],
    });
    let peak = loudest(Duration::from_millis(3_500));
    assert!(peak < SET + 0.005, "{peak} while the group's rack moved");
    settles("after the move", SET);
    // the stem becomes a track's rack with the track's volume on its fader, and back into a group's
    jam.send(&song(12));
    client.send(&Request::Strips {
        strips: vec![rack(12, InputSpec::Jam(0), -20.0, false)],
    });
    let _ = loudest(Duration::from_millis(300));
    settles("as a track rack", SET);
    client.send(&Request::Strips {
        strips: vec![rack(13, InputSpec::Bus(0), 0.0, true)],
    });
    let peak = loudest(Duration::from_millis(3_500));
    assert!(peak < SET + 0.005, "{peak} while the stem became a group's");
    jam.send(&song(13));
    let _ = loudest(Duration::from_millis(300));
    settles("as a group again", SET);
    // closed and opened again: the layout is built anew, and the song mixed by it
    client.send(&Request::Close);
    let playing = |on: bool| {
        let end = Instant::now() + Duration::from_secs(10);
        while jam.position().1 != on && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(jam.position().1, on, "playing");
    };
    playing(false);
    open_null(&client);
    wait_for(&notices, Duration::from_secs(10), opened);
    jam.send(&Request::JamPlay { from: 0.0, lead: 0.0 });
    playing(true);
    let _ = loudest(Duration::from_millis(300));
    settles("after the reopen", SET);
    jam.send(&Request::JamArm {
        takes: vec![JamArmTake {
            strip: 0,
            path: state_dir("group").join("dry.wav"),
            dry: true,
        }],
        adjust: 0.0,
    });
    wait_for(
        &notices,
        Duration::from_secs(10),
        |n| matches!(n, Notice::Engine(EngineEvent::Failed { what, .. }) if what == "arm"),
    );
}

/// #1396: In 1 + 2 on a one-input device is that input on both sides, also beside an aux strip or a song with stems
/// (both hand the strips a wider block, its other channels silent), and in a take's dry copy.
#[test]
fn a_one_input_devices_pair_is_on_both_sides_beside_an_aux_strip_or_stems() {
    for (name, aux) in [("oneaux", true), ("onestem", false)] {
        let (client, notices, mut reader) = start(name, &[]);
        let (dir, jam) = (state_dir(name), client.jam());
        let mut other = strip(vec![]);
        other.input = if aux { InputSpec::Aux(0) } else { InputSpec::Jam(0) };
        other.mix.send = false;
        let mut mic = strip(vec![]);
        mic.input = InputSpec::Stereo(0);
        client.send(&Request::Strips {
            strips: vec![mic, other],
        });
        if aux {
            client.send(&Request::Aux {
                slot: 0,
                source: Some(AuxSource::Device {
                    backend: BackendKind::Null,
                    id: "null".into(),
                    first_input: 0,
                    mono: false,
                }),
            });
        } else {
            jam.send(&Request::JamSong {
                private: false,
                tracks: vec![JamTrack {
                    gain: 1.0,
                    pan: 0.0,
                    mono: false,
                    mute: false,
                    stem: Some(0),
                    rack: 0,
                    notes: Vec::new(),
                    pieces: vec![],
                }],
            });
        }
        client.send(&Request::Open {
            device: DeviceSpec {
                backend: BackendKind::Null,
                id: "null".into(),
                sample_rate: 48_000,
                buffer: 128,
                inputs: 1,
                outputs: 2,
            },
        });
        wait_for(&notices, Duration::from_secs(10), |n| match n {
            Notice::Engine(EngineEvent::AuxRunning { slot: 0, .. }) => aux,
            n => !aux && opened(n),
        });
        std::thread::sleep(Duration::from_millis(300)); // the song decoded
        let takes = [dir.join("wet.flac"), dir.join("dry.flac")];
        let arm = |dry: bool| JamArmTake {
            strip: 0,
            path: takes[usize::from(dry)].clone(),
            dry,
        };
        jam.send(&Request::JamArm {
            takes: vec![arm(false), arm(true)],
            adjust: 0.0,
        });
        jam.send(&Request::JamRecord {
            on: true,
            until: None,
            from: None,
        });
        jam.send(&Request::JamPlay { from: 0.0, lead: 0.0 });
        let mut buf = vec![0.0; 96_000];
        reader.read(&mut buf);
        std::thread::sleep(Duration::from_millis(400));
        jam.send(&Request::JamStop);
        let n = reader.read(&mut buf);
        let same =
            |audio: &[f32]| audio.as_chunks::<2>().0.iter().all(|f| f[0] == f[1]) && audio.iter().any(|&x| x > 0.1);
        assert!(same(&buf[..n]), "{name}: the call");
        for t in &takes {
            assert_eq!(done_of(t).error, None);
            let a = pf_files::decode(std::fs::read(t).unwrap(), Some("flac")).unwrap();
            assert!(same(&a.samples), "{name}: {}", t.display());
        }
    }
}

/// Rebounce (#1134): a strip's rack renders a file offline into a new one, apart from the live strip (no device
/// needed); a plug-in that won't load says so beside the file.
#[test]
fn a_rebounce_renders_a_file_through_the_strips_rack_into_a_new_one() {
    let (client, _notices, _reader) = start("rebounce", &["--test-inserts"]);
    let dir = state_dir("rebounce");
    let src = dir.join("dry.wav");
    let ramp: Vec<f32> = (0..9_600).map(|i| i as f32 / 9_600.0).collect();
    std::fs::write(
        &src,
        pf_files::wav_bytes(std::slice::from_ref(&ramp), pf_files::Depth::Int24, 48_000, &mut || 0.0).unwrap(),
    )
    .unwrap();
    client.send(&Request::Strips {
        strips: vec![
            strip(vec![Some(test_plugin("latency", &[])), None]),
            strip(vec![Some(test_plugin("no-such", &[]))]),
        ],
    });
    let render = |strip: usize, out: &std::path::Path| {
        client.send(&Request::JamRender(pf_engine::JamRender {
            strip,
            source: src.clone(),
            from: 480,
            length: 4_800,
            tail: 100,
            out: out.to_owned(),
        }));
    };
    let (good, bad) = (dir.join("rb.wav"), dir.join("rb2.wav"));
    render(0, &good);
    render(1, &bad);
    let (err, good_err) = (dir.join("rb2.wav.err"), dir.join("rb.wav.err"));
    let until = Instant::now() + Duration::from_secs(30);
    while !(good_err.exists() || good.exists() && err.exists()) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    // #1267: say why strip 0's render didn't come, rather than only that the file is missing
    let why = std::fs::read_to_string(&good_err)
        .unwrap_or_else(|_| format!("no file and no .err after 30 s (strip 1's .err came: {})", err.exists()));
    let bytes = std::fs::read(&good).unwrap_or_else(|e| panic!("rb.wav: {e}; the engine said: {why}"));
    let got = pf_files::decode_48k(bytes, Some("wav")).unwrap();
    assert_eq!((got.len(), got[0].len()), (2, 4_900));
    for k in [0, 2_000, 4_799] {
        assert!((got[0][k] - ramp[480 + k]).abs() < 1e-4 && (got[1][k] - ramp[480 + k]).abs() < 1e-4);
    }
    assert!(std::fs::read_to_string(&err).unwrap().contains("no-such"));
    assert!(!bad.exists());
}

#[test]
fn a_rebounce_cut_off_by_a_dead_engine_says_so() {
    let (client, notices, _reader) = start("rebounce-dies", &["--test-inserts"]);
    let dir = state_dir("rebounce-dies");
    let src = dir.join("dry.wav");
    std::fs::write(
        &src,
        pf_files::wav_bytes(&[vec![0.5; 4_800]], pf_files::Depth::Int24, 48_000, &mut || 0.0).unwrap(),
    )
    .unwrap();
    // its processor never returns: the render is under way when the engine goes
    client.send(&Request::Strips {
        strips: vec![strip(vec![]), strip(vec![Some(test_plugin("hang-audio", &[]))])],
    });
    // sent to the running engine, not queued for the next
    wait_for(&notices, Duration::from_secs(10), |n| {
        *n == Notice::Engine(EngineEvent::Ready)
    });
    let render = |strip: usize, out: &std::path::Path| {
        client.send(&Request::JamRender(pf_engine::JamRender {
            strip,
            source: src.clone(),
            from: 0,
            length: 4_800,
            tail: 0,
            out: out.to_owned(),
        }));
    };
    // one that ended, and that the app took away: the engine's death later says nothing of it
    let done = dir.join("done.wav");
    render(0, &done);
    assert!(appears(&done));
    std::fs::remove_file(&done).unwrap();
    let out = dir.join("rb.wav");
    render(1, &out);
    // under way: the engine took it up (one it never took up would go to the next engine)
    assert!(
        appears(&dir.join("rb.wav.started")),
        "the engine never took the render up"
    );
    kill(client.engine_pid().unwrap());
    wait_for(&notices, Duration::from_secs(10), |n| *n == Notice::Restarting);
    let why = std::fs::read_to_string(dir.join("rb.wav.err")).unwrap();
    assert!(why.contains("engine stopped"), "{why}");
    assert!(!out.exists());
    assert!(!dir.join("done.wav.err").exists() && !dir.join("rb.wav.started").exists());
}

/// A render's end is told only on disk: whether `file` shows within 10 s.
fn appears(file: &std::path::Path) -> bool {
    let until = Instant::now() + Duration::from_secs(10);
    while !file.exists() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    file.exists()
}

/// Whether `file` goes within 5 s: a take's `.rec` and a render's marks do just after the end is told.
fn goes(file: &std::path::Path) -> bool {
    let until = Instant::now() + Duration::from_secs(5);
    while file.exists() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    !file.exists()
}

#[test]
fn rebounces_queued_behind_one_that_kills_the_engine_finish_on_the_next() {
    let (client, notices, _reader) = start("rebounce-requeue", &["--test-inserts"]);
    let dir = state_dir("rebounce-requeue");
    let src = dir.join("dry.wav");
    std::fs::write(
        &src,
        pf_files::wav_bytes(&[vec![0.5; 4_800]], pf_files::Depth::Int24, 48_000, &mut || 0.0).unwrap(),
    )
    .unwrap();
    // strip 0's plug-in aborts the engine as the rebounce loads it; strip 1 has no rack to load
    client.send(&Request::Strips {
        strips: vec![strip(vec![Some(test_plugin("abort-load", &[]))]), strip(vec![])],
    });
    wait_for(&notices, Duration::from_secs(10), |n| {
        *n == Notice::Engine(EngineEvent::Ready)
    });
    let render = |strip: usize, name: &str| {
        client.send(&Request::JamRender(pf_engine::JamRender {
            strip,
            source: src.clone(),
            from: 0,
            length: 4_800,
            tail: 0,
            out: dir.join(name),
        }));
    };
    render(0, "crash.wav");
    render(1, "b.wav");
    render(1, "c.wav");
    wait_for(&notices, Duration::from_secs(10), |n| *n == Notice::Restarted);
    assert!(
        appears(&dir.join("b.wav")) && appears(&dir.join("c.wav")),
        "the queued ones never came"
    );
    let why = std::fs::read_to_string(dir.join("crash.wav.err")).unwrap();
    assert!(why.contains("engine stopped"), "{why}");
    assert!(
        goes(&dir.join("c.wav.started")),
        "its mark goes just after its file comes"
    );
    for left in ["crash.wav", "b.wav.err", "c.wav.err", "b.wav.run", "crash.wav.started"] {
        assert!(!dir.join(left).exists(), "{left}");
    }
}

/// Waits up to 3 s for a 200 ms window of what the output pair played to peak at `want`; that window's peak.
fn played_settles(reader: &mut CallReader, want: f32) -> f32 {
    let end = Instant::now() + Duration::from_secs(3);
    loop {
        let peak = call_peak(reader, Duration::from_millis(200));
        if (peak - want).abs() < 0.01 || Instant::now() > end {
            return peak;
        }
    }
}

/// The soundboard's path (#998) on the engine's voices: three board sounds mix on the output pair ("Play friends
/// through"), the oldest stops by its handle and its end is told, Deafen holds the rest silent and lets them play on.
#[test]
fn board_sounds_mix_on_the_output_pair_stop_by_handle_and_deafen_holds_them() {
    let (mut client, notices, _call) = start("voices", &[]);
    let mut played = client.played_reader().unwrap();
    let voices = client.voices();
    let ended = voices.ended();
    open_null(&client);
    wait_for(&notices, Duration::from_secs(10), opened);
    let long = vec![0.125_f32; 10 * 48_000];
    let sounds: Vec<_> = (0..3).map(|_| voices.play(Kind::Board, &[&long]).unwrap()).collect();
    assert!(
        (played_settles(&mut played, 0.375) - 0.375).abs() < 0.01,
        "three at once"
    );
    voices.stop(sounds[0]);
    assert_eq!(ended.recv_timeout(Duration::from_secs(1)), Ok(sounds[0]));
    assert!(
        (played_settles(&mut played, 0.25) - 0.25).abs() < 0.01,
        "the oldest stopped"
    );
    voices.deafen(true);
    assert_eq!(played_settles(&mut played, 0.0), 0.0, "Deafen holds them");
    assert!(voices.state(sounds[1]).is_some_and(|p| p.paused));
    voices.deafen(false);
    assert!((played_settles(&mut played, 0.25) - 0.25).abs() < 0.01, "on again");
    voices.stop_kind(Kind::Board);
    assert_eq!(played_settles(&mut played, 0.0), 0.0, "Leave stops them");
}

#[test]
fn a_rebounce_waiting_for_an_engine_that_cannot_spawn_fails_at_once() {
    let dir = state_dir("rebounce-nospawn");
    let _ = std::fs::remove_dir_all(&dir);
    let config = Config {
        exe: dir.join("no-such-engine"),
        state_dir: dir.clone(),
        args: Vec::new(),
    };
    let (client, notices) = Client::start(config).unwrap();
    let engine = Engine(Some(client), dir.clone());
    let client = engine.0.as_ref().unwrap();
    let spawn_failed = |n: &Notice| matches!(n, Notice::SpawnFailed(_));
    wait_for(&notices, Duration::from_secs(10), spawn_failed);
    // it waits for the app to open a device; the Open tries the spawn again, and giving up fails what waits
    client.send(&Request::JamRender(pf_engine::JamRender {
        strip: 0,
        source: dir.join("dry.wav"),
        from: 0,
        length: 4_800,
        tail: 0,
        out: dir.join("r.wav"),
    }));
    open_null(client);
    wait_for(&notices, Duration::from_secs(10), spawn_failed);
    assert!(appears(&dir.join("r.wav.err")), "the render was left waiting");
    let why = std::fs::read_to_string(dir.join("r.wav.err")).unwrap();
    assert!(why.contains("won't restart"), "{why}");
}

// ---- a take and the device under it (#1363's review) ----

fn arm(jam: &pf_engine::JamHandle, take: &std::path::Path) {
    jam.send(&Request::JamArm {
        takes: vec![JamArmTake {
            strip: 0,
            path: take.to_path_buf(),
            dry: false,
        }],
        adjust: 0.0,
    });
    jam.send(&Request::JamRecord {
        on: true,
        until: None,
        from: None,
    });
}

/// The app records only while the engine says a device runs: with none a take waits for ever, unrecorded.
#[test]
fn the_engine_says_whether_a_device_runs_through_an_open_an_unplug_and_a_crash() {
    use pf_engine::DeviceState::{Closed, Opening, Running};
    let (client, notices, _call) = start("device", &[]);
    let dir = state_dir("device");
    let jam = client.jam();
    client.send(&Request::Strips {
        strips: vec![strip(vec![])],
    });
    assert!(until(1, || jam.device() == Some(Closed)), "up, no device");
    let lost = dir.join("lost.flac");
    arm(&jam, &lost);
    jam.send(&Request::JamPlay { from: 0.0, lead: 0.0 });
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        !jam.position().1 && !lost.with_extension("flac.done").exists(),
        "nothing plays, nothing is told: why Record must ask first"
    );
    jam.send(&Request::JamStop);

    open(&client, "null-slow-open");
    assert_eq!(jam.device(), Some(Opening), "at once");
    assert!(until(1, || jam.device() == Some(Running)));

    // unplugged mid-take: by the time the take is closed, the app reads that no device is coming back
    open(&client, "null-ends-once");
    let take = dir.join("t.flac");
    arm(&jam, &take);
    jam.send(&Request::JamPlay { from: 0.0, lead: 0.0 });
    let d = done_of(&take);
    assert_eq!(jam.device(), Some(Closed));
    assert!(d.frames > 0 && d.error.is_none(), "what was played is kept: {d:?}");

    // a crash with a device open: never still "running" on the dead engine's word
    open_null(&client);
    assert!(until(1, || jam.device() == Some(Running)));
    kill(client.engine_pid().unwrap());
    assert!(until(1, || jam.device() != Some(Running)));
    wait_for(&notices, Duration::from_secs(10), |n| *n == Notice::Restarted);
    assert!(until(1, || jam.device() == Some(Running)), "opened again");
    client.send(&Request::Close);
    assert!(until(1, || jam.device() == Some(Closed)));
}

/// A driver reset mid-song sent the song, and the take's next piece, back to the top: the new device's callback had
/// written its own 0 over the playhead before it was read.
#[test]
fn after_a_driver_reset_the_song_and_the_takes_next_piece_go_on_where_they_were() {
    const FROM: f64 = 480_000.0;
    let (client, notices, _call) = start("resetplay", &[]);
    let dir = state_dir("resetplay");
    let jam = client.jam();
    client.send(&Request::Strips {
        strips: vec![strip(vec![])],
    });
    open(&client, "null-resets-once");
    wait_for(&notices, Duration::from_secs(10), opened);
    let (first, next) = (dir.join("a.flac"), dir.join("b.flac"));
    arm(&jam, &first);
    jam.send(&Request::JamPlay { from: FROM, lead: 0.0 });
    let a = done_of(&first);
    assert_ne!(jam.device(), Some(pf_engine::DeviceState::Closed), "it's coming back");
    arm(&jam, &next); // as the app does
    assert!(until(1, || jam.position().1));
    std::thread::sleep(Duration::from_millis(300));
    jam.send(&Request::JamStop);
    let b = done_of(&next);
    assert_eq!(a.at as f64, FROM);
    assert!(b.at >= a.at + a.frames / 2, "went on: {a:?} then {b:?}");
    assert!(b.frames > 0 && jam.position().0 > FROM);
}

/// #1368's review: one track with a rack kept the whole song from friends in Jam mode. Into the call carries both
/// tracks once each, the racked one as its strip plays it (here 6 dB down); private (Mix mode) neither.
#[test]
fn into_the_call_carries_a_song_with_one_racked_track_and_mix_mode_none_of_it() {
    let (mut client, notices, mut voice) = start("racksend", &[]);
    let dir = state_dir("racksend");
    let mut instrument = client.instrument_reader().unwrap();
    let jam = client.jam();
    let track = |name: &str, level: f32, stem| {
        let path = dir.join(name);
        let wav = pf_files::wav_bytes(&[vec![level; 480_000]], pf_files::Depth::Int24, 48_000, &mut || 0.0);
        std::fs::write(&path, wav.unwrap()).unwrap();
        JamTrack {
            gain: 1.0,
            pan: 0.0,
            mono: false,
            mute: false,
            stem,
            rack: 0,
            notes: Vec::new(),
            pieces: vec![JamPiece {
                path,
                start: 0.0,
                at: 0.0,
                len: 480_000.0,
                gain: 1.0,
                fade_in: 0.0,
                fade_out: 0.0,
            }],
        }
    };
    let tracks = vec![track("dry.wav", 0.125, None), track("racked.wav", 0.5, Some(0))];
    let mut rack = strip(vec![]);
    rack.input = InputSpec::Jam(0);
    rack.mix.listen = true;
    rack.mix.fader_db = -6.0206;
    client.send(&Request::Strips {
        strips: vec![strip(vec![]), rack],
    });
    client.send(&Request::TrackSend { on: true });
    let song = |private| Request::JamSong {
        tracks: tracks.clone(),
        private,
    };
    jam.send(&song(false));
    open_null(&client);
    wait_for(&notices, Duration::from_secs(10), opened);
    jam.send(&Request::JamPlay { from: 0.0, lead: 0.0 });
    let mut level = |want: f32| {
        until(3, || {
            let _ = call_peak(&mut instrument, Duration::from_millis(20)); // what's queued from before
            (call_peak(&mut instrument, Duration::from_millis(100)) - want).abs() < 0.01
        })
    };
    assert!(level(0.375), "0.125 dry, and 0.5 through its rack at half");
    assert!(
        (call_peak(&mut voice, Duration::from_millis(200)) - TONE).abs() < 0.01,
        "the voice track has only the voice"
    );
    jam.send(&song(true));
    assert!(level(0.0), "Mix mode is yours alone");
    assert!(client.monitor_peak() > 0.2, "and still heard");
    jam.send(&song(false));
    assert!(level(0.375), "back in Jam mode");
    // the song's own level is on both tracks, and a new engine is told it
    client.send(&Request::SongOut { gain: 0.5 });
    assert!(level(0.1875), "half");
    jam.song_peak();
    std::thread::sleep(Duration::from_millis(100));
    let peak = jam.song_peak();
    assert!((peak - 0.1875).abs() < 0.01, "its meter: {peak}");
    kill(client.engine_pid().unwrap());
    wait_for(&notices, Duration::from_secs(20), opened);
    jam.send(&Request::JamPlay { from: 0.0, lead: 0.0 });
    assert!(level(0.1875), "still half after an engine restart");
}

/// Parity: strips added, removed and moved leave no gap in what friends hear of the ones that stay.
#[test]
fn strips_come_and_go_without_a_gap_on_the_call() {
    let (client, notices, mut reader) = start("nogap", &["--test-inserts"]);
    let quiet = || {
        let mut s = strip(vec![Some(test_plugin("slow-load", &[]))]);
        s.id = 1; // the app numbers its strips
        s.mix.send = false;
        s
    };
    client.send(&Request::Strips {
        strips: vec![strip(vec![])],
    });
    open_null(&client);
    wait_for(&notices, Duration::from_secs(10), opened);
    let mut buf = vec![0.0; 48_000];
    std::thread::sleep(Duration::from_millis(300));
    let _ = reader.read(&mut buf);
    // the tone never sits near zero this long: a run of silence is a gap
    let (mut run, mut longest, mut frames) = (0, 0, 0);
    let mut listen = |ms: u64| {
        let end = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < end {
            let n = reader.read(&mut buf);
            for l in buf[..n].iter().step_by(2) {
                run = if l.abs() < 1e-4 { run + 1 } else { 0 };
                longest = longest.max(run);
                frames += 1;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    for strips in [
        vec![strip(vec![]), quiet()],
        vec![quiet(), strip(vec![])],
        vec![strip(vec![])],
    ] {
        client.send(&Request::Strips { strips });
        listen(1_000);
    }
    assert!(longest < 32, "{longest} silent frames in a row");
    assert!(frames > 2 * 48_000, "{frames} frames came through");
}

/// Parity: a Send off pressed while a new strip's plug-in loads is kept, and the new layout never plays the older mix.
#[test]
fn a_send_turned_off_while_a_strip_loads_never_reaches_friends() {
    let (client, notices, mut reader) = start("midload", &["--test-inserts"]);
    client.send(&Request::Strips {
        strips: vec![strip(vec![])],
    });
    open_null(&client);
    wait_for(&notices, Duration::from_secs(10), opened);
    let mut off = strip(vec![]).mix;
    off.send = false;
    client.send(&Request::Mix { strip: 0, mix: off });
    std::thread::sleep(Duration::from_millis(200));
    let _ = call_peak(&mut reader, Duration::from_millis(100));
    // the new strip is on in its layout, and off again before that layout can run
    client.send(&Request::Strips {
        strips: vec![
            StripSpec {
                id: 0,
                mix: off,
                ..strip(vec![])
            },
            strip(vec![Some(test_plugin("slow-load", &[]))]),
        ],
    });
    std::thread::sleep(Duration::from_millis(100));
    for mix in [off, strip(vec![]).mix, off] {
        client.send(&Request::Mix { strip: 1, mix });
    }
    assert_eq!(call_peak(&mut reader, Duration::from_millis(1_200)), 0.0);
    // on a slow machine that may all have been the load: hear the new layout too
    let in_place = || client.strip_level(1).is_some_and(|l| l.input_peak > 0.0);
    assert!(until(1, in_place), "the new layout runs");
    assert_eq!(call_peak(&mut reader, Duration::from_millis(300)), 0.0);
}

/// #1375's review: a Mute pressed while another strip's plug-in loads takes the strip off the call at once, also when
/// the new layout moved it.
#[test]
fn a_mute_while_a_strip_loads_is_heard_at_once() {
    let (client, notices, mut reader) = start("mutenow", &["--test-inserts"]);
    client.send(&Request::Strips {
        strips: vec![strip(vec![])],
    });
    open_null(&client);
    wait_for(&notices, Duration::from_secs(10), opened);
    // past its start-up, as a user's engine is: the watchdog now gives 2 s, less than this load, unless told of it
    std::thread::sleep(Duration::from_millis(100));
    let mut other = strip(vec![Some(test_plugin("slower-load", &[]))]);
    other.id = 1;
    other.input = InputSpec::Mono(1);
    let mut moved = strip(vec![]);
    moved.input = InputSpec::Mono(0);
    client.send(&Request::Strips {
        strips: vec![other, moved],
    });
    std::thread::sleep(Duration::from_millis(100));
    let _ = call_peak(&mut reader, Duration::from_millis(20));
    assert!(
        call_peak(&mut reader, Duration::from_millis(50)) > 0.2,
        "the running layout plays on"
    );
    // it plays through another input in that layout (the new one leads): still the same strip
    let mut mute = strip(vec![]).mix;
    mute.mute = true;
    client.send(&Request::Mix { strip: 1, mix: mute });
    let after = hushed(&mut reader, Duration::from_millis(1_500));
    // its place in the new layout has no level yet: silent while the plug-in still loads
    let mut in_place = || client.strip_level(1).is_some_and(|l| l.input_peak > 0.0);
    assert!(!in_place(), "the load ended first: {after:?}");
    assert!(after.is_some(), "still heard 1.5 s after Mute");
    assert!(until(1, &mut in_place), "the new layout runs");
    assert_eq!(call_peak(&mut reader, Duration::from_millis(300)), 0.0, "and after it");
    never_restarted(&notices);
}

/// #1386's review: a strip taken out while another's plug-in loads is off the call at once, not when that has loaded.
#[test]
fn a_strip_removed_while_another_loads_is_off_at_once() {
    let (client, notices, mut reader) = start("gonenow", &["--test-inserts"]);
    client.send(&Request::Strips {
        strips: vec![strip(vec![])],
    });
    open_null(&client);
    wait_for(&notices, Duration::from_secs(10), opened);
    let mut other = strip(vec![Some(test_plugin("slower-load", &[]))]);
    other.id = 1;
    other.mix.mute = true;
    client.send(&Request::Strips { strips: vec![other] });
    let after = hushed(&mut reader, Duration::from_millis(1_500));
    // the meters stand still while the plug-in loads, and move again with the new layout
    client.strip_level(0);
    std::thread::sleep(Duration::from_millis(100));
    let mut in_place = || client.strip_level(0).is_some_and(|l| l.input_peak > 0.0);
    assert!(!in_place(), "the load ended first: {after:?}");
    assert!(after.is_some(), "still heard 1.5 s after it was removed");
    assert!(until(1, &mut in_place), "the new layout runs");
    never_restarted(&notices);
}

/// "In sync (+N ms)": the app hears how late the song goes into the call, on opening and again once measured.
#[test]
fn the_app_is_told_how_late_the_song_goes_into_the_call() {
    let (client, notices, _call) = start("insync", &[]);
    let told = |n: &Notice| matches!(n, Notice::Engine(EngineEvent::TrackDelay { .. }));
    client.send(&Request::Strips {
        strips: vec![strip(vec![])],
    });
    open(&client, "null-loopback");
    wait_for(&notices, Duration::from_secs(10), told);
    client.send(&Request::Measure { output: 0, input: 0 });
    let seen = wait_for(&notices, Duration::from_secs(10), told);
    assert!(
        matches!(seen.last(), Some(Notice::Engine(EngineEvent::TrackDelay { frames })) if *frames > 0),
        "{seen:?}"
    );
}

/// Parity: a busy app leaves no gap for friends. The engine is its own process on the device's clock, and the calls
/// read its bus on their own thread, so stalls of the app's main thread touch neither.
#[test]
fn a_stalled_app_leaves_no_gap_on_the_call() {
    let (client, notices, mut reader) = start("stalls", &[]);
    client.send(&Request::Strips {
        strips: vec![strip(vec![])],
    });
    open_null(&client);
    wait_for(&notices, Duration::from_secs(10), opened);
    std::thread::sleep(Duration::from_millis(300));
    let calls = std::thread::spawn(move || {
        let mut buf = vec![0.0; 48_000];
        let _ = reader.read(&mut buf);
        let (mut run, mut longest, mut frames) = (0, 0, 0);
        let end = Instant::now() + Duration::from_millis(1_500);
        while Instant::now() < end {
            let n = reader.read(&mut buf);
            for l in buf[..n].iter().step_by(2) {
                run = if l.abs() < 1e-4 { run + 1 } else { 0 };
                longest = longest.max(run);
                frames += 1;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        (longest, frames)
    });
    for _ in 0..5 {
        std::thread::sleep(Duration::from_millis(200)); // stuck: answers nothing, sends nothing
        client.send(&Request::Strips {
            strips: vec![strip(vec![])],
        });
    }
    let (longest, frames) = calls.join().unwrap();
    assert!(longest < 32, "{longest} silent frames in a row");
    assert!(frames > 60_000, "{frames} frames of 72,000");
}

/// #1346: an Export runs a track's inserts over its audio in a process of its own.
#[test]
fn an_export_runs_a_rack_with_its_tail_and_a_crash_or_cancel_ends_only_that() {
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    let (client, _notices, _reader) = start("rack", &["--test-inserts"]);
    let dir = state_dir("rack");
    let one = |class: &str| strip(vec![Some(test_plugin(class, &[]))]);
    let mut off = one("abort");
    off.slots[0].as_mut().unwrap().bypass = true;
    client.send(&Request::Strips {
        strips: vec![
            one("echo"),
            one("abort"),
            one("hang-audio"),
            one("no-such"),
            off,
            one("late"),
            one("fails"),
            one("hiss"),
            one("model"),
            one("restless"),
            one("growing"),
            one("fickle"),
        ],
    });
    let pid = client.engine_pid();
    let jam = client.jam();
    assert!(jam.rack(4).is_none(), "nothing on");
    assert!(jam.rack(12).is_none(), "no such strip");
    let never = AtomicBool::new(false);
    // 1.5 loud: raw floats, so nothing clips on the way
    let audio = [vec![1.5f32; 10_000], vec![-0.5f32; 10_000]];
    let run = |k: usize, tail: u64, cancel: &AtomicBool| jam.rack(k).unwrap().render(audio.clone(), tail, &dir, cancel);

    let [l, r] = run(0, 480_000, &never).unwrap().unwrap();
    assert_eq!(l.len(), 14_800, "the echo's 100 ms, not the silence after it");
    assert_eq!((l[0], r[0]), (1.5, -0.5));
    assert_eq!((l[9_999], r[9_999]), (2.25, -0.75));
    assert_eq!((l[14_799], r[14_799]), (0.75, -0.25));
    let [l, _] = run(7, 480_000, &never).unwrap().unwrap();
    assert_eq!(l.len(), 34_000, "the echo's half second, not 10 s of the amp's hiss");
    let [l, _] = run(0, 0, &never).unwrap().unwrap();
    assert_eq!(l.len(), 10_000, "no tail (a Cycle)");

    // its latency came only while it ran: set up again and run again, in time from the start
    let step = [(0..10_000).map(|i| i as f32).collect::<Vec<f32>>(), vec![0.0; 10_000]];
    let [l, _] = (jam.rack(5).unwrap().render(step, 0, &dir, &never)).unwrap().unwrap();
    assert_eq!((l.len(), l[0], l[100]), (10_000, 64.0, 164.0));

    // the same with a model that came in late without a word of its latency: never the silence before it
    let [l, _] = run(8, 0, &never).unwrap().unwrap();
    assert_eq!((l.len(), l[0], l[9_999]), (10_000, 1.5, 1.5));
    // one that asks after every run though its latency is what it was: the file is kept (#1393's review)
    let [l, _] = run(9, 0, &never).unwrap().unwrap();
    assert_eq!((l.len(), l[0], l[9_999]), (10_000, 1.5, 1.5));
    assert_eq!(
        run(10, 0, &never).unwrap_err(),
        "growing kept starting over, so part of it may be missing: try again"
    );
    // later only once its last run ended: that file is out of time too (#1396)
    assert_eq!(
        run(11, 0, &never).unwrap_err(),
        "fickle kept starting over, so part of it may be missing: try again"
    );

    assert_eq!(
        run(6, 0, &never).unwrap_err(),
        "fails stopped working partway, so part of it is silent"
    );
    assert_eq!(run(1, 0, &never).unwrap_err(), "a plug-in crashed");
    assert!(run(3, 0, &never).unwrap_err().starts_with("no-such won't load"));

    // a plug-in that hangs: Cancel ends it
    let cancel = std::sync::Arc::new(AtomicBool::new(false));
    let press = std::thread::spawn({
        let cancel = std::sync::Arc::clone(&cancel);
        move || {
            std::thread::sleep(Duration::from_millis(1_500));
            cancel.store(true, Relaxed);
        }
    });
    let from = Instant::now();
    assert!(run(2, 0, &cancel).unwrap().is_none());
    assert!(from.elapsed() < Duration::from_secs(10));
    press.join().unwrap();

    assert!(
        client.engine_pid().is_some() && (pid.is_none() || client.engine_pid() == pid),
        "the engine never noticed"
    );
    let left: Vec<_> = (std::fs::read_dir(&dir).unwrap().flatten())
        .filter(|f| f.file_name().to_string_lossy().starts_with("rack"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}
