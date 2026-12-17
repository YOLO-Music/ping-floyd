//! The engine as a real process on the null device: no hardware, no sound (#947's "done when").
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::float_cmp)]

use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use pf_engine::{
    BackendKind, CallReader, Client, Config, DeviceSpec, EngineEvent, InputSpec, InsertSpec, MixSpec, Notice, Request,
    SlotSpec, StripSpec,
};

/// The null device's tone on input 1 is 0.25 (−12 dBFS); through a strip at 0 dB it reaches the call bus as is.
const TONE: f32 = 0.25;

fn start(test: &str, args: &[&str]) -> (Client, Receiver<Notice>, CallReader) {
    let config = Config {
        exe: env!("CARGO_BIN_EXE_pf-engine").into(),
        state_dir: std::env::temp_dir().join(format!("pf-engine-test-{}-{test}", std::process::id())),
        args: args.iter().map(|a| (*a).to_owned()).collect(),
    };
    let (mut client, notices) = Client::start(config).unwrap();
    let reader = client.call_reader().unwrap();
    (client, notices, reader)
}

fn strip(slots: Vec<Option<SlotSpec>>) -> StripSpec {
    StripSpec {
        input: InputSpec::Mono(0),
        mix: MixSpec::default(),
        slots,
    }
}

fn open_null(client: &Client) {
    client.send(&Request::Open {
        device: DeviceSpec {
            backend: BackendKind::Null,
            id: "null".into(),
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
    assert_eq!(
        seen.last(),
        Some(&Notice::Bypassed {
            strip: 0,
            slot: 3,
            name: "Crasher".into()
        })
    );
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

    let (mut client, notices, mut reader) = start("coreaudio", &[]);
    let mut friends = client.friends_writer().unwrap();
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
