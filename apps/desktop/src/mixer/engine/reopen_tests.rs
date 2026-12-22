//! A silent instrument is put right in its own window, for good (#1387): the mixer's core, its saved file and a real
//! engine on the null device, with a stand-in that makes no sound until a kit is picked.
use std::sync::mpsc::Receiver;
use std::time::Instant;

use pf_core::{JamRack, Mixer, SlotAt};
use pf_engine::{JamNote, JamTrack};

use super::*;
use crate::mixer::FileStorage;

/// The app with its song open: one track, playing the stand-in.
struct App {
    mixer: Mixer,
    client: Client,
    notices: Receiver<Notice>,
    storage: FileStorage,
}

impl App {
    fn open(dir: &Path) -> Self {
        let (client, notices) = Client::start(Config {
            exe: crate::views::harness::engine_exe(),
            state_dir: dir.join("engine"),
            args: vec!["--test-inserts".into()],
        })
        .unwrap();
        let storage = FileStorage::open(dir.join("mixer.json"));
        let mut app = Self {
            mixer: Mixer::load(&storage),
            client,
            notices,
            storage,
        };
        let found = stand_in_plugins();
        let kit = found.values().find(|f| f.class == "kit").unwrap().plugin.uid.clone();
        app.apply(MixerCommand::Plugins(found.into_values().map(|f| f.plugin).collect()));
        app.apply(MixerCommand::JamRacks {
            song: "s1".into(),
            tracks: vec![JamRack {
                track: "1".into(),
                name: "Drums".into(),
                gain_db: 0.0,
                pan: 0.0,
                keep: false,
                route: pf_core::JamRoute::Own,
                instrument: Some(kit),
                unplaced: false,
            }],
        });
        let notes = (0..200).map(|i| JamNote {
            start: f64::from(i) * 4_800.0,
            len: 2_400.0,
            key: 64,
            velocity: 100,
        });
        app.client.jam().send(&Request::JamSong {
            tracks: vec![JamTrack {
                gain: 1.0,
                pan: 0.0,
                mono: false,
                mute: false,
                pieces: Vec::new(),
                stem: Some(0),
                rack: 0,
                notes: notes.collect(),
            }],
            private: false,
        });
        app.client.send(&Request::Open {
            device: pf_engine::DeviceSpec {
                backend: BackendKind::Null,
                id: "null".into(),
                sample_rate: 48_000,
                buffer: 128,
                inputs: 2,
                outputs: 2,
            },
        });
        app.until(|n| matches!(n, Notice::Engine(EngineEvent::Opened { .. })));
        app
    }

    fn apply(&mut self, c: MixerCommand) {
        for change in self.mixer.apply(c, &self.storage) {
            if let Some(r) = to_request(&change, &stand_in_plugins(), BackendKind::Null) {
                self.client.send(&r);
            }
        }
    }

    /// The engine's notices go to the mixer, up to the one wanted.
    fn until(&mut self, want: impl Fn(&Notice) -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            let left = end.saturating_duration_since(Instant::now());
            let n = self.notices.recv_timeout(left).expect("the engine said nothing");
            let done = want(&n);
            if let Some(c) = to_command(n) {
                self.apply(c);
            }
            if done {
                return;
            }
        }
    }

    /// The loudest its track gets from the song's start: up to `secs`, or as soon as it's heard.
    fn heard(&self, secs: u64) -> f32 {
        self.client.jam().send(&Request::JamPlay { from: 0.0, lead: 0.0 });
        let (mut peak, end) = (0f32, Instant::now() + Duration::from_secs(secs));
        while peak < 0.4 && Instant::now() < end {
            peak = peak.max(self.client.strip_level(1).map_or(0.0, |l| l.peak));
            std::thread::sleep(Duration::from_millis(2));
        }
        self.client.jam().send(&Request::JamStop);
        peak
    }
}

#[test]
fn a_kit_picked_in_a_silent_instruments_window_plays_and_is_back_when_the_song_is_opened_again() {
    let dir = std::env::temp_dir().join(format!("pf-kit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut app = App::open(&dir);
    assert_eq!(app.heard(1), 0.0, "no kit yet");
    let strip = app.mixer.vm().jam[0].id;
    app.apply(MixerCommand::OpenEditor(SlotAt { strip, slot: 0 }));
    let picked = 64_u32.to_le_bytes();
    app.until(|n| matches!(n, Notice::Engine(EngineEvent::State { component, .. }) if *component == picked));
    assert!(app.heard(5) > 0.4, "the kit plays");
    drop(app);
    // the file is written a moment after the change
    let (saved, end) = (state_text(&picked, &[]), Instant::now() + Duration::from_secs(10));
    while !std::fs::read_to_string(dir.join("mixer.json")).is_ok_and(|t| t.contains(&saved)) {
        assert!(Instant::now() < end, "the kit wasn't saved");
        std::thread::sleep(Duration::from_millis(20));
    }

    let app = App::open(&dir);
    assert!(app.heard(5) > 0.4, "and is there when the song is opened again");
    drop(app);
    let _ = std::fs::remove_dir_all(&dir);
}
