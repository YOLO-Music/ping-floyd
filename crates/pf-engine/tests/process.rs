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
