//! VST3 instruments on jam tracks (#1387), in the engine as a real process on the null device: no hardware, no sound.
//! The stand-in instrument ("synth") says key / 128 on the left at each note-on and on the right at each note-off, then
//! half that 4,800 frames later as its tail.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::float_cmp)]

use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use pf_engine::{
    BackendKind, Client, Config, DeviceSpec, EngineEvent, InputSpec, InsertSpec, JamNote, JamTrack, MixSpec, Notice,
    Request, SlotSpec, StripSpec,
};

/// A test's engine; its state folder goes with it.
struct Engine(Option<Client>, std::path::PathBuf);

impl std::ops::Deref for Engine {
    type Target = Client;
    fn deref(&self) -> &Client {
        self.0.as_ref().unwrap()
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        drop(self.0.take()); // waits for the engine to quit: its files close
        let _ = std::fs::remove_dir_all(&self.1);
    }
}

fn start(test: &str) -> (Engine, Receiver<Notice>) {
    let dir = std::env::temp_dir().join(format!("pf-engine-test-{}-{test}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (client, notices) = Client::start(Config {
        exe: env!("CARGO_BIN_EXE_pf-engine").into(),
        state_dir: dir.clone(),
        args: vec!["--test-inserts".into()],
    })
    .unwrap();
    (Engine(Some(client), dir), notices)
}

fn instrument(bundle: &str, class: &str) -> SlotSpec {
    SlotSpec {
        uid: format!("test:{class}"),
        name: class.into(),
        insert: InsertSpec::Vst3 {
            bundle: bundle.into(),
            class: class.into(),
            component: Vec::new(),
            controller: Vec::new(),
            instrument: true,
        },
        bypass: false,
    }
}

fn strip(input: InputSpec, slot: SlotSpec) -> StripSpec {
    StripSpec {
        id: 0,
        input,
        mix: MixSpec {
            listen: true,
            ..MixSpec::default()
        },
        slots: vec![Some(slot)],
        instrument: false,
        gate: None,
    }
}

fn open(client: &Client) {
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

fn wait_for(notices: &Receiver<Notice>, want: impl Fn(&Notice) -> bool) -> Vec<Notice> {
    let (mut seen, end) = (Vec::new(), Instant::now() + Duration::from_secs(20));
    loop {
        let n = notices
            .recv_timeout(end.saturating_duration_since(Instant::now()))
            .unwrap_or_else(|_| panic!("timed out; saw {seen:?}"));
        assert_ne!(n, Notice::GaveUp, "saw {seen:?}");
        let done = want(&n);
        seen.push(n);
        if done {
            return seen;
        }
    }
}

fn opened(n: &Notice) -> bool {
    matches!(n, Notice::Engine(EngineEvent::Opened { .. }))
}

fn note(start: f64, len: f64, key: u8) -> JamNote {
    JamNote {
        start,
        len,
        key,
        velocity: 100,
    }
}

/// The loudest strip 0 gets within 5 s, up to `want`.
fn peak(client: &Client, want: f32) -> f32 {
    let (mut peak, end) = (0f32, Instant::now() + Duration::from_secs(5));
    while peak < want && Instant::now() < end {
        peak = peak.max(client.strip_level(0).map_or(0.0, |l| l.peak));
        std::thread::sleep(Duration::from_millis(2));
    }
    peak
}

#[test]
fn an_instrument_plays_its_track_and_live_keys_and_keeps_its_state_through_a_restart() {
    let (client, notices) = start("synth");
    client.send(&Request::Strips {
        strips: vec![strip(InputSpec::Jam(3), instrument("pf-engine:test", "synth"))],
    });
    let jam = client.jam();
    let track = JamTrack {
        gain: 1.0,
        pan: 0.0,
        mono: false,
        mute: false,
        pieces: Vec::new(),
        stem: Some(3),
        rack: 0,
        notes: (0..40).map(|i| note(f64::from(i) * 4_800.0, 2_400.0, 64)).collect(),
    };
    jam.send(&Request::JamSong {
        tracks: vec![track],
        private: false,
    });
    open(&client);
    wait_for(&notices, opened);
    jam.send(&Request::JamPlay { from: 0.0, lead: 0.0 });
    assert_eq!(peak(&client, 0.5), 0.5, "the song's notes");
    jam.send(&Request::JamStop);
    jam.send(&Request::JamKey {
        stem: 3,
        key: 96,
        velocity: 1,
    });
    assert_eq!(peak(&client, 0.75), 0.75, "a live key");
    jam.send(&Request::JamKeysUp);

    // a knob turned in its editor: its state (its latency here) reaches the app and comes back after a crash
    client.send(&Request::OpenEditor { strip: 0, slot: 0 });
    let state = |n: &Notice| matches!(n, Notice::Engine(EngineEvent::State { strip: 0, slot: 0, uid, component, .. }) if uid == "test:synth" && *component == 64_u32.to_le_bytes());
    wait_for(&notices, state);
    let pid = client.engine_pid().unwrap().to_string();
    let killed = if cfg!(windows) {
        std::process::Command::new("taskkill")
            .args(["/F", "/PID", &pid])
            .output()
    } else {
        std::process::Command::new("kill").args(["-9", &pid]).output()
    };
    assert!(killed.unwrap().status.success());
    wait_for(&notices, |n| *n == Notice::Restarted);
    wait_for(&notices, |n| {
        *n == Notice::Engine(EngineEvent::Latency { strip: 0, frames: 64 })
    });
    let _ = client.strip_level(0); // the live key let go of, from before the crash
    jam.send(&Request::JamPlay { from: 0.0, lead: 0.0 });
    assert_eq!(peak(&client, 0.5), 0.5, "the song is there again too");
}

#[test]
fn an_instrument_that_cant_play_says_why_and_the_engine_runs_on() {
    let (client, notices) = start("badsynth");
    open(&client);
    wait_for(&notices, opened);
    let missing = std::env::temp_dir().join("pf-no-such-instrument.vst3");
    let hex = "0".repeat(32);
    let jam = InputSpec::Jam(0);
    for (input, slot, why) in [
        (jam, instrument("pf-engine:test", "echo"), "no note input"),
        (jam, instrument("pf-engine:test", "no-such"), "no test plug-in"),
        (jam, instrument(missing.to_str().unwrap(), &hex), "couldn't load"),
        (
            InputSpec::Mono(0),
            instrument("pf-engine:test", "synth"),
            "only on a jam track",
        ),
    ] {
        let uid = slot.uid.clone();
        client.send(&Request::Strips {
            strips: vec![strip(input, slot)],
        });
        let seen = wait_for(&notices, |n| matches!(n, Notice::Engine(EngineEvent::Failed { .. })));
        let Some(Notice::Engine(EngineEvent::Failed {
            what,
            at,
            reason,
            uid: got,
        })) = seen.last()
        else {
            unreachable!()
        };
        assert_eq!((what.as_str(), *at, got.as_ref()), ("insert", Some((0, 0)), Some(&uid)));
        assert!(reason.contains(why), "{reason}");
    }
    assert!(client.engine_pid().is_some());
}

#[test]
fn an_instrument_that_crashes_twice_is_bypassed_by_name() {
    let (client, notices) = start("crashsynth");
    client.send(&Request::Strips {
        strips: vec![strip(InputSpec::Jam(0), instrument("pf-engine:test", "abort"))],
    });
    open(&client);
    let seen = wait_for(&notices, |n| matches!(n, Notice::Bypassed { .. }));
    assert!(matches!(seen.last(), Some(Notice::Bypassed { strip: 0, slot: 0, name, .. }) if name == "abort"));
    wait_for(&notices, |n| *n == Notice::Restarted);
    wait_for(&notices, opened);
}

#[test]
fn an_instrument_track_bounces_on_the_sample_with_its_tail_or_says_why_not() {
    let (client, _notices) = start("synthbounce");
    let dir = client.1.clone();
    client.send(&Request::Strips {
        strips: ["synth", "abort", "echo"]
            .map(|class| strip(InputSpec::Jam(0), instrument("pf-engine:test", class)))
            .into(),
    });
    let (jam, never) = (client.jam(), AtomicBool::new(false));
    let bounce = |strip: usize, tail: u64| {
        // the last is cut at the track's end, 10,000
        let notes = vec![
            note(0.0, 100.0, 64),
            note(5_000.0, 1.0, 32),
            note(9_000.0, 9e9, 96),
            note(10_000.0, 1.0, 1),
        ];
        jam.rack(strip).unwrap().render_notes(notes, 10_000, tail, &dir, &never)
    };
    let ([l, r], late) = bounce(0, 480_000).unwrap().unwrap();
    assert!(!late);
    let said =
        |side: &[f32]| -> Vec<(usize, f32)> { side.iter().copied().enumerate().filter(|(_, x)| *x != 0.0).collect() };
    assert_eq!(said(&l), [(0, 0.5), (5_000, 0.25), (9_000, 0.75)]);
    assert_eq!(
        said(&r),
        [
            (100, 0.5),
            (4_900, 0.25),
            (5_001, 0.25),
            (9_801, 0.125),
            (10_000, 0.75),
            (14_800, 0.375)
        ]
    );
    assert_eq!(l.len(), 14_801, "to the tail's last sound");
    assert_eq!(bounce(0, 0).unwrap().unwrap().0[0].len(), 10_000, "no tail (a Cycle)");
    assert_eq!(bounce(1, 0).unwrap_err(), "a plug-in crashed");
    assert_eq!(
        bounce(2, 0).unwrap_err(),
        "echo won't load: the plug-in has no note input"
    );
    // audio through an instrument would come out as silence: said, not done
    let audio = [vec![0.5; 100], vec![0.5; 100]];
    let refused = jam.rack(0).unwrap().render(audio, 0, &dir, &never).unwrap_err();
    assert_eq!(refused, "an instrument plays notes, not audio");
}

#[test]
fn an_instrument_in_a_track_group_sounds_through_the_groups_rack() {
    let (client, notices) = start("groupsynth");
    let member = strip(InputSpec::JamInto(3, 5), instrument("pf-engine:test", "synth"));
    let mut group = strip(InputSpec::Bus(5), instrument("pf-engine:test", "synth"));
    group.slots.clear();
    client.send(&Request::Strips {
        strips: vec![member, group],
    });
    let jam = client.jam();
    let track = JamTrack {
        gain: 1.0,
        pan: 0.0,
        mono: false,
        mute: false,
        pieces: Vec::new(),
        stem: Some(3),
        rack: 0,
        notes: (0..40).map(|i| note(f64::from(i) * 4_800.0, 2_400.0, 64)).collect(),
    };
    jam.send(&Request::JamSong {
        tracks: vec![track],
        private: false,
    });
    open(&client);
    wait_for(&notices, opened);
    jam.send(&Request::JamPlay { from: 0.0, lead: 0.0 });
    let (mut peak, end) = (0f32, Instant::now() + Duration::from_secs(5));
    while peak < 0.5 && Instant::now() < end {
        peak = peak.max(client.strip_level(1).map_or(0.0, |l| l.peak));
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(peak, 0.5, "the member's notes, on the group's strip");
}

#[test]
fn a_bounce_waits_for_the_sounds_an_instrument_loads_and_says_when_they_never_came() {
    let (client, _notices) = start("synthloads");
    let dir = client.1.clone();
    // its state: how many ms its sounds take, on a thread of its own; the stand-ins get 10 s in all
    let loads = |ms: u32| {
        let mut slot = instrument("pf-engine:test", "loads");
        if let InsertSpec::Vst3 { component, .. } = &mut slot.insert {
            *component = ms.to_le_bytes().to_vec();
        }
        strip(InputSpec::Jam(0), slot)
    };
    client.send(&Request::Strips {
        strips: vec![loads(3_500), loads(60_000)],
    });
    let (jam, never) = (client.jam(), AtomicBool::new(false));
    let bounce = |strip: usize| {
        let rack = jam.rack(strip).unwrap();
        rack.render_notes(vec![note(0.0, 100.0, 64)], 10_000, 0, &dir, &never)
            .unwrap()
            .unwrap()
    };
    let ([l, _], late) = bounce(0);
    assert_eq!((l[0], late), (0.5, false), "its first note");
    let ([l, _], late) = bounce(1);
    assert_eq!((l[0], late), (0.0, true));
}
