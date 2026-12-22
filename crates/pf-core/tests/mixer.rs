//! The mixer's state and view model (#957): commands in, engine changes and `MixerVm` out, saved as today's app saves.
#![allow(
    clippy::unwrap_used,
    clippy::float_cmp,
    clippy::too_many_lines,
    clippy::assert_is_empty
)]

use pf_core::testing::MemStorage;
use pf_core::{
    AuxSource, EngineChange, EngineInput, Mixer, MixerCommand as C, PlaysFor, Plugin, SlotAt, Storage, StripId, Track,
    spawn_mixer,
};
use serde_json::json;

fn at(strip: u32, slot: usize) -> SlotAt {
    SlotAt {
        strip: StripId(strip),
        slot,
    }
}

fn strips(changes: &[EngineChange]) -> &[pf_core::EngineStrip] {
    changes
        .iter()
        .find_map(|c| match c {
            EngineChange::Strips(s) => Some(s.as_slice()),
            _ => None,
        })
        .unwrap()
}

#[test]
fn a_first_launch_has_one_voice_strip_with_its_gate_off_and_protect_on() {
    let st = MemStorage::default();
    let m = Mixer::load(&st);
    let start = m.start();
    let s = &strips(&start)[0];
    assert!(!s.instrument);
    assert_eq!(s.gate, Some((false, -50.0)));
    assert_eq!(s.input, EngineInput::Stereo(0));
    assert!(start.contains(&EngineChange::Monitor {
        on: false,
        first_output: 0
    }));
    assert!(start.contains(&EngineChange::Protect { on: true }));
    assert_eq!(
        Mixer::load(&st).apply(C::Resync, &st),
        start,
        "a started engine gets it all again"
    );
    let vm = m.vm();
    let v = &vm.strips[0];
    assert_eq!(
        (v.name.as_str(), v.track, v.fader_text.as_str()),
        ("Voice", Track::Voice, "0.0 dB")
    );
    assert_eq!(v.gate.as_ref().unwrap().text, "Off");
    assert_eq!(v.slots.len(), 15);
    assert_eq!(v.slots_shown, 1, "one empty slot to drop a plug-in on");
    assert!(!v.removable, "never the last strip");
    assert!(vm.master.protect);
}

#[test]
fn todays_saved_inputs_load_and_save_back_with_the_fields_next_does_not_use() {
    let st = MemStorage::default();
    st.set(
        "inputs",
        r#"[{"id":"mic1","label":"MacBook Mic","gain":0.5,"muted":false,"send":true,"ns":"strong","agc":false,"gate":true,"threshold":-40},
            {"id":"scarlett","type":"guitar","key":"g1","gain":1,"muted":true,"send":false,"name":"Bass","color":"teal","channel":1},
            {"id":"scarlett","type":"guitar","key":"k2","music":true,"channel":0}]"#,
    );
    st.set("protect", "off");
    let mut m = Mixer::load(&st);
    let vm = m.vm();
    let (mic, bass) = (&vm.strips[0], &vm.strips[1]);
    assert_eq!(mic.fader_text, "−6.0 dB");
    assert_eq!(mic.source, "MacBook Mic");
    let gate = mic.gate.as_ref().unwrap();
    assert_eq!((gate.on, gate.text.as_str()), (true, "−40 dB"));
    assert_eq!((bass.name.as_str(), bass.color.as_str()), ("Bass", "#2dbdb6"));
    assert_eq!(
        (bass.track, bass.track_text.as_str()),
        (Track::Instrument, "Instrument track")
    );
    assert!(bass.gate.is_none(), "never on a Low latency strip");
    assert_eq!((bass.mute, bass.send), (true, false));
    assert!(!vm.master.protect);
    assert_eq!(strips(&m.start())[1].input, EngineInput::Mono(1));
    assert_eq!(
        strips(&m.start())[2].input,
        EngineInput::Stereo(0),
        "a music strip holds In 1 and In 2"
    );

    m.apply(
        C::Name {
            strip: StripId(0),
            name: "  Ann's mic, a name far too long to keep  ".into(),
        },
        &st,
    );
    let saved: serde_json::Value = serde_json::from_str(&st.get("inputs").unwrap()).unwrap();
    assert_eq!(saved[0]["ns"], "strong", "a field the mixer doesn't use yet survives");
    assert_eq!(saved[0]["agc"], false);
    assert_eq!(saved[0]["name"], "Ann's mic, a name far to");
    assert_eq!(saved[1]["type"], "guitar", "today's app still reads Low latency");
    assert!(saved[0].get("listen").is_none());
}

#[test]
fn faders_reach_six_db_or_eighteen_with_a_low_latency_strip_and_the_bottom_is_silence() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    let s = StripId(0);
    second_mic(&mut m, &st); // a lone plain input has no fader
    let out = m.apply(C::Fader { strip: s, db: 12.0 }, &st);
    let EngineChange::Mix { strip: 0, mix } = out[0] else {
        panic!("{out:?}")
    };
    assert!((mix.fader_db - 6.0).abs() < 1e-4);
    assert_eq!(m.vm().strips[0].fader_text, "+6.0 dB");
    m.apply(
        C::AddInput {
            id: "if".into(),
            label: "Scarlett 2i2".into(),
            low_latency: true,
        },
        &st,
    );
    m.apply(C::Fader { strip: s, db: 12.0 }, &st);
    let vm = m.vm();
    assert_eq!(
        (vm.strips[0].fader_text.as_str(), vm.strips[0].fader_max_db),
        ("+12.0 dB", 18.0)
    );
    assert!(vm.master.fader_note.contains("+18 dB"));
    let out = m.apply(C::Fader { strip: s, db: -70.0 }, &st);
    let EngineChange::Mix { mix, .. } = out[0] else {
        panic!()
    };
    assert_eq!(mix.fader_db, -100.0, "−∞ is silence in the engine");
    assert_eq!(m.vm().strips[0].fader_text, "−∞");
    let out = m.apply(C::Fader { strip: s, db: f32::NAN }, &st);
    let EngineChange::Mix { mix, .. } = out[0] else {
        panic!()
    };
    assert_eq!(mix.fader_db, 0.0, "a NaN never reaches the engine");
}

#[test]
fn listen_and_solo_drive_the_monitor_and_are_never_saved() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    let s = StripId(0);
    second_mic(&mut m, &st); // a lone plain input has no Mute of its own
    let saved = st.get("inputs");
    let out = m.apply(C::Listen { strip: s, on: true }, &st);
    assert!(out.contains(&EngineChange::Monitor {
        on: true,
        first_output: 0
    }));
    assert_eq!(st.get("inputs"), saved, "Listen alone saves nothing");
    let out = m.apply(C::Listen { strip: s, on: false }, &st);
    assert!(out.contains(&EngineChange::Monitor {
        on: false,
        first_output: 0
    }));
    m.apply(C::Solo { strip: s, on: true }, &st);
    assert!(Mixer::load(&st).vm().strips.iter().all(|s| !s.listen && !s.solo));
    // Deafen silences Solo and Hear; they come back after it
    let monitor = |on| EngineChange::Monitor { on, first_output: 0 };
    assert_eq!(m.apply(C::Deafened(true), &st), [monitor(false)]);
    assert!(m.apply(C::Listen { strip: s, on: true }, &st).contains(&monitor(false)));
    assert_eq!(m.apply(C::Deafened(false), &st), [monitor(true)]);
    m.apply(C::Listen { strip: s, on: false }, &st);
    let out = m.apply(C::Mute { strip: s, on: true }, &st);
    assert!(matches!(out[0], EngineChange::Mix { mix, .. } if mix.mute && mix.send && mix.solo));
    m.apply(C::Pan { strip: s, pan: -0.3 }, &st);
    m.apply(C::Trim { strip: s, db: 30.0 }, &st);
    let v = &m.vm().strips[0];
    assert_eq!((v.pan_text.as_str(), v.trim_text.as_str()), ("L 30", "+24.0 dB"));
    // closing the window turns them off: nothing would show them
    m.apply(
        C::Listen {
            strip: StripId(0),
            on: true,
        },
        &st,
    );
    let out = m.apply(C::Closed, &st);
    assert_eq!(
        out.last(),
        Some(&EngineChange::Monitor {
            on: false,
            first_output: 0
        })
    );
    assert!(!m.vm().strips[0].listen);
}

#[test]
fn low_latency_moves_a_strip_to_the_instrument_track_unmuted_without_a_gate() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    let s = StripId(0);
    m.apply(C::Mute { strip: s, on: true }, &st);
    let out = m.apply(C::LowLatency { strip: s, on: true }, &st);
    let e = &strips(&out)[0];
    assert!(e.instrument && e.gate.is_none() && !e.mix.mute);
    assert!(m.apply(C::Gate { strip: s, on: true }, &st).is_empty(), "no gate there");
    assert_eq!(m.vm().strips[0].name, "Instrument");
    assert_eq!(m.vm().master.instrument_strips, 1);
}

#[test]
fn noise_suppression_is_off_standard_or_strong_saved_as_todays_ns_and_goes_live() {
    use pf_core::NoiseMode;
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    let s = StripId(0);
    assert_eq!(
        m.vm().strips[0].gate.as_ref().unwrap().noise,
        NoiseMode::Standard,
        "voice default"
    );
    assert_eq!(
        m.apply(
            C::Noise {
                strip: s,
                mode: NoiseMode::Strong
            },
            &st
        ),
        [EngineChange::Gate {
            strip: 0,
            on: false,
            threshold_db: -50.0,
            strong: true,
            auto_level: true
        }]
    );
    assert!(strips(&m.start())[0].strong);
    let back = Mixer::load(&st);
    assert_eq!(
        back.vm().strips[0].gate.as_ref().unwrap().noise,
        NoiseMode::Strong,
        "saved"
    );
    assert!(
        st.get("inputs").unwrap_or_default().contains(r#""ns":"strong""#),
        "today's field name"
    );
    m.apply(
        C::Noise {
            strip: s,
            mode: NoiseMode::Off,
        },
        &st,
    );
    assert!(!strips(&m.start())[0].strong);
    // a Low latency strip has none
    m.apply(C::LowLatency { strip: s, on: true }, &st);
    assert!(
        m.apply(
            C::Noise {
                strip: s,
                mode: NoiseMode::Strong
            },
            &st
        )
        .is_empty()
    );
}

#[test]
fn the_gate_and_its_threshold_go_live_and_are_saved() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    let s = StripId(0);
    assert_eq!(
        m.apply(C::Gate { strip: s, on: true }, &st),
        [EngineChange::Gate {
            strip: 0,
            on: true,
            threshold_db: -50.0,
            strong: false,
            auto_level: true
        }]
    );
    assert_eq!(
        m.apply(C::Threshold { strip: s, db: -120.0 }, &st),
        [EngineChange::Gate {
            strip: 0,
            on: true,
            threshold_db: -100.0,
            strong: false,
            auto_level: true
        }]
    );
    let back = Mixer::load(&st);
    assert_eq!(strips(&back.start())[0].gate, Some((true, -100.0)));
    assert_eq!(back.vm().strips[0].gate.as_ref().unwrap().text, "−100 dB");
}

#[test]
fn auto_level_is_on_by_default_and_saved_as_todays_agc_only_when_off() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    let s = StripId(0);
    assert!(strips(&m.start())[0].auto_level);
    assert!(m.vm().strips[0].gate.as_ref().unwrap().auto_level);
    assert_eq!(
        m.apply(C::AutoLevel { strip: s, on: false }, &st),
        [EngineChange::Gate {
            strip: 0,
            on: false,
            threshold_db: -50.0,
            strong: false,
            auto_level: false
        }]
    );
    assert!(st.get("inputs").unwrap_or_default().contains(r#""agc":false"#));
    assert!(!strips(&Mixer::load(&st).start())[0].auto_level, "saved");
    m.apply(C::AutoLevel { strip: s, on: true }, &st);
    assert!(
        !st.get("inputs").unwrap_or_default().contains("agc"),
        "on is today's default: not saved"
    );
    // a Low latency strip has none
    m.apply(C::LowLatency { strip: s, on: true }, &st);
    assert!(m.apply(C::AutoLevel { strip: s, on: false }, &st).is_empty());
    assert!(!strips(&m.start())[0].auto_level);
}

#[test]
fn protect_is_saved_as_todays_on_or_off() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    assert_eq!(m.apply(C::Protect(false), &st), [EngineChange::Protect { on: false }]);
    assert_eq!(st.get("protect").as_deref(), Some("off"));
    assert!(!Mixer::load(&st).vm().master.protect);
}

/// Plays for (today's #733 picker): the track bus goes to friends only Into the call, never saved (back to Just me),
/// and a play for everyone holds it at Everyone (no track send) and puts the pick back after.
#[test]
fn plays_for_sends_the_track_only_into_the_call_and_a_play_for_everyone_holds_it_off() {
    let track = |on| EngineChange::TrackSend { on };
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    let s = StripId(0);
    assert_eq!(m.vm().plays_for, PlaysFor::Me, "the default");
    assert!(!m.vm().can_play_call && !m.vm().can_play_all);
    // a guitar's Send no longer carries the track
    assert!(
        !m.apply(C::LowLatency { strip: s, on: true }, &st)
            .contains(&track(true))
    );
    assert!(m.vm().can_play_call);
    assert_eq!(m.apply(C::PlaysFor(PlaysFor::Call), &st), [track(true)]);
    assert!(m.vm().instrument_sends);
    assert!(
        st.get("trackSend").is_none() && st.get("playsFor").is_none(),
        "not saved"
    );
    // a play for everyone: Everyone meanwhile, no track send, the pick back after
    assert_eq!(m.apply(C::Together(true), &st), [track(false)]);
    assert_eq!(m.vm().plays_for, PlaysFor::Everyone);
    assert!(
        m.apply(C::Together(true), &st).is_empty(),
        "a second start keeps the first's"
    );
    assert_eq!(m.apply(C::Together(false), &st), [track(true)]);
    assert_eq!(m.vm().plays_for, PlaysFor::Call);
    // another pick is refused meanwhile (the jam bar ends the play first)
    m.apply(C::Together(true), &st);
    assert!(m.apply(C::PlaysFor(PlaysFor::Me), &st).is_empty());
    assert_eq!(m.vm().plays_for, PlaysFor::Everyone);
    m.apply(C::Together(false), &st);
    m.apply(C::PlaysFor(PlaysFor::Me), &st);
    assert_eq!(m.vm().plays_for, PlaysFor::Me);
    // the last friend goes and a cue plays in the channel: the call's hold on the device comes and goes, the pick stays
    m.apply(C::PlaysFor(PlaysFor::Call), &st);
    for pick in [PlaysFor::Everyone, PlaysFor::Call] {
        m.apply(C::PlaysFor(pick), &st);
        for on in [false, true, false] {
            m.apply(C::InCall(on), &st);
            assert_eq!(m.vm().plays_for, pick);
        }
    }
    // leaving (or changing) the voice channel goes back to Just me
    m.apply(C::InChannel(Some(true)), &st);
    m.apply(C::InCall(true), &st);
    assert!(m.apply(C::LeftChannel, &st).contains(&track(false)));
    assert_eq!(m.vm().plays_for, PlaysFor::Me);
    assert!(m.vm().can_play_all);
    // a new launch is Just me, and an engine restart hears it
    let again = Mixer::load(&st);
    assert_eq!(again.vm().plays_for, PlaysFor::Me);
    m.apply(C::PlaysFor(PlaysFor::Call), &st);
    assert!(m.apply(C::Resync, &st).contains(&track(true)));
}

/// The jam song's own volume and Mute: one gain to the engine, live, kept for the next launch and told to a new engine.
#[test]
fn the_songs_own_volume_and_mute_reach_the_engine_and_are_kept() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    let gain = |out: &[EngineChange]| match out {
        [EngineChange::SongOut { gain }] => *gain,
        other => panic!("only the song's level: {other:?}"),
    };
    assert_eq!((m.vm().song_db, m.vm().song_muted), (0.0, false), "the default");
    assert!((gain(&m.apply(C::SongVolume(-6.0), &st)) - 0.501).abs() < 0.001);
    assert_eq!(gain(&m.apply(C::SongMute(true), &st)), 0.0);
    assert_eq!(gain(&m.apply(C::SongVolume(99.0), &st)), 0.0, "still muted");
    assert_eq!((m.vm().song_db, m.vm().song_muted), (6.0, true), "at most +6");
    let mut again = Mixer::load(&st);
    assert_eq!((again.vm().song_db, again.vm().song_muted), (6.0, true), "kept");
    let told = |out: Vec<EngineChange>, g: f32| {
        out.iter()
            .any(|c| matches!(c, EngineChange::SongOut { gain } if (gain - g).abs() < 0.001))
    };
    assert!(told(again.apply(C::Resync, &st), 0.0), "a new engine hears it");
    assert!((gain(&again.apply(C::SongMute(false), &st)) - 1.995).abs() < 0.001);
    assert_eq!(gain(&again.apply(C::SongVolume(-60.0), &st)), 0.0, "the bottom is −∞");
    again.apply(C::SongVolume(f32::NAN), &st);
    assert_eq!(again.vm().song_db, 0.0);
}

fn fx(uid: &str, name: &str, vendor: &str) -> Plugin {
    Plugin {
        aliases: vec![],
        uid: uid.into(),
        name: name.into(),
        vendor: vendor.into(),
        instrument: false,
    }
}

#[test]
fn slots_take_any_plug_in_bypass_reorder_move_copy_and_are_saved() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(
        C::Plugins(vec![fx("VST3-fuzz", "Fuzz", "Acme"), fx("VST3-t3k", "Amp", "TONE3000")]),
        &st,
    );
    let out = m.apply(
        C::Place {
            at: at(0, 0),
            uid: Some("VST3-fuzz".into()),
        },
        &st,
    );
    let EngineChange::Place {
        strip: 0,
        slot: 0,
        insert: Some(i),
    } = &out[0]
    else {
        panic!("{out:?}")
    };
    assert_eq!(i.name, "Fuzz");
    m.apply(
        C::Place {
            at: at(0, 1),
            uid: Some("VST3-t3k".into()),
        },
        &st,
    );
    assert_eq!(
        m.apply(C::Bypass { at: at(0, 0), on: true }, &st),
        [EngineChange::Bypass {
            strip: 0,
            slot: 0,
            on: true
        }]
    );
    let vm = m.vm();
    let v = &vm.strips[0];
    assert_eq!(v.slots_shown, 3);
    assert_eq!(v.slots[0].label, "Input 1 slot 1: Fuzz, bypassed");
    assert_eq!(v.slots[1].credit.as_deref(), Some("Powered by TONE3000"));
    assert_eq!(v.slots[2].label, "Input 1 slot 3: empty");

    // a drag within the strip: the ones between shift over
    let out = m.apply(
        C::MoveInsert {
            from: at(0, 0),
            to: at(0, 2),
            copy: false,
        },
        &st,
    );
    let EngineChange::Reorder { strip: 0, order } = &out[0] else {
        panic!("{out:?}")
    };
    assert_eq!(order[..4], [1, 2, 0, 3], "the running plug-ins move; nothing reloads");
    let names: Vec<_> = m.vm().strips[0].slots[..3].iter().map(|s| s.name.clone()).collect();
    assert_eq!(names, [Some("Amp".into()), None, Some("Fuzz".into())]);
    assert!(m.vm().strips[0].slots[2].bypass, "bypass moves with it");

    // Alt-drag onto another strip: a copy, state and all
    m.apply(
        C::AddInput {
            id: String::new(),
            label: "USB mic".into(),
            low_latency: false,
        },
        &st,
    );
    let out = m.apply(
        C::MoveInsert {
            from: at(0, 0),
            to: at(1, 4),
            copy: true,
        },
        &st,
    );
    assert!(matches!(&out[0], EngineChange::Place { strip: 1, slot: 4, insert: Some(i) } if i.uid == "VST3-t3k"));
    assert_eq!(
        m.vm().strips[0].slots[0].name.as_deref(),
        Some("Amp"),
        "the original stays"
    );

    // a plain drag onto another strip swaps the two slots, plug-ins and all
    let out = m.apply(
        C::MoveInsert {
            from: at(0, 2),
            to: at(1, 0),
            copy: false,
        },
        &st,
    );
    assert_eq!(
        out,
        [EngineChange::Move {
            from: (0, 2),
            to: (1, 0)
        }]
    );
    assert!(m.vm().strips[1].slots[0].bypass, "the bypassed Fuzz went over");
    // a knob turned in its editor is kept with its slot, never onto a plug-in placed there since
    for (slot, state) in [(0, "AAEC"), (4, "lost")] {
        let uid = "VST3-fuzz".into();
        m.apply(
            C::SlotState {
                id: 1,
                slot,
                uid,
                state: state.into(),
            },
            &st,
        );
    }
    let out = m.apply(
        C::MoveInsert {
            from: at(1, 0),
            to: at(0, 9),
            copy: true,
        },
        &st,
    );
    assert!(matches!(&out[0], EngineChange::Place { insert: Some(i), .. } if i.state.as_deref() == Some("AAEC")));
    assert_eq!(m.vm().strips[1].slots[4].uid.as_deref(), Some("VST3-t3k"));

    // saved under each strip's rack key, and read back
    let back = Mixer::load(&st).vm();
    assert_eq!(
        back.strips[1].slots[0].name.as_deref(),
        Some("Plug-in loading…"),
        "never the id, before a scan too"
    );
    let mut scanned = Mixer::load(&st);
    scanned.apply(C::Plugins(Vec::new()), &st);
    assert_eq!(
        scanned.vm().strips[1].slots[0].name.as_deref(),
        Some("Plug-in not found")
    );
    assert!(back.strips[1].slots[0].bypass);
    assert_eq!(back.strips[1].slots[4].uid.as_deref(), Some("VST3-t3k"));

    // removing the last insert drops the rack
    m.apply(
        C::Place {
            at: at(1, 4),
            uid: None,
        },
        &st,
    );
    assert_eq!(st.keys().iter().filter(|k| k.starts_with("rack:")).count(), 2);
    assert!(
        m.apply(C::OpenEditor(at(1, 4)), &st).is_empty(),
        "an empty slot has no editor"
    );
    assert_eq!(
        m.apply(C::OpenEditor(at(0, 0)), &st),
        [EngineChange::OpenEditor { strip: 0, slot: 0 }]
    );
    m.apply(
        C::InsertFailed {
            strip: 0,
            slot: 0,
            uid: None,
            reason: "no bundle".into(),
        },
        &st,
    );
    assert_eq!(m.vm().strips[0].slots[0].problem.as_deref(), Some("no bundle"));
}

#[test]
fn a_saved_racks_cut_built_ins_show_unavailable_until_removed() {
    let st = MemStorage::default();
    st.set("inputs", r#"[{"id":"x","type":"guitar","key":"k1","gain":1}]"#);
    st.set(
        "rack:k1",
        r#"{"slots":[{"uid":"builtin:eq"},{"uid":"VST3-amp"},{"uid":"builtin:reverb","bypass":true},null,null,null,null,null,null,null,null,null,null,null,null],"dry":true}"#,
    );
    let mut m = Mixer::load(&st);
    let vm = m.vm();
    let v = &vm.strips[0];
    assert!(
        v.note.as_deref().unwrap().contains("free plug-in"),
        "a hint to free effects"
    );
    let eq = &v.slots[0];
    assert!(eq.unavailable && eq.bypass, "shown, bypassed");
    assert_eq!(
        (eq.name.as_deref(), eq.uid.as_deref()),
        (Some("EQ"), Some("builtin:eq"))
    );
    assert_eq!(v.slots[2].name.as_deref(), Some("Reverb"));
    assert!(!v.slots[1].unavailable);
    m.apply(C::Bypass { at: at(0, 1), on: true }, &st);
    let saved: serde_json::Value = serde_json::from_str(&st.get("rack:k1").unwrap()).unwrap();
    assert_eq!(saved["dry"], true, "the rest of the rack is kept");
    assert_eq!(saved["slots"][0]["uid"], "builtin:eq", "never silently dropped");
    m.apply(
        C::Place {
            at: at(0, 0),
            uid: None,
        },
        &st,
    );
    m.apply(
        C::Place {
            at: at(0, 2),
            uid: None,
        },
        &st,
    );
    assert!(m.vm().strips[0].note.is_none(), "removed: the hint goes");
    let saved: serde_json::Value = serde_json::from_str(&st.get("rack:k1").unwrap()).unwrap();
    assert!(saved["slots"][0].is_null());
}

#[test]
fn strips_move_and_go_but_the_last_stays() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    for label in ["B", "C"] {
        m.apply(
            C::AddInput {
                id: label.into(),
                label: label.into(),
                low_latency: false,
            },
            &st,
        );
    }
    m.apply(
        C::Move {
            strip: StripId(2),
            to: 0,
        },
        &st,
    );
    let ids: Vec<u32> = m.vm().strips.iter().map(|s| s.id.0).collect();
    assert_eq!(ids, [2, 0, 1]);
    assert_eq!(m.vm().strips[0].number, 1);
    m.apply(C::Remove(StripId(0)), &st);
    m.apply(C::Remove(StripId(1)), &st);
    assert!(m.apply(C::Remove(StripId(2)), &st).is_empty());
    assert_eq!(m.vm().strips.len(), 1);
    assert_eq!(Mixer::load(&st).vm().strips[0].source, "C");
}

#[tokio::test]
async fn the_task_starts_the_engine_then_follows_commands() {
    let st = MemStorage::default();
    let (mut core, task) = spawn_mixer(st.clone());
    let task = tokio::spawn(task);
    core.commands
        .send(C::Send {
            strip: StripId(0),
            on: false,
        })
        .unwrap();
    core.vm.changed().await.unwrap();
    assert!(!core.vm.borrow().strips[0].send);
    assert_eq!(core.vm.borrow().revision, 1);
    assert!(matches!(core.engine.recv().await, Some(EngineChange::Strips(_))));
    assert!(matches!(
        core.engine.recv().await,
        Some(EngineChange::Monitor {
            on: false,
            first_output: 0
        })
    ));
    assert!(matches!(
        core.engine.recv().await,
        Some(EngineChange::Protect { on: true })
    ));
    assert!(matches!(core.engine.recv().await, Some(EngineChange::Mix { mix, .. }) if !mix.send));
    drop(core.commands);
    task.await.unwrap();
}

/// A strip's rack is its own across launches: a new strip never loads, overwrites or removes another's.
#[test]
fn a_new_strip_never_takes_another_strips_saved_rack() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    let add = |m: &mut Mixer| {
        let input = C::AddInput {
            id: String::new(),
            label: "USB mic".into(),
            low_latency: false,
        };
        m.apply(input, &st);
    };
    add(&mut m);
    m.apply(
        C::Place {
            at: at(1, 0),
            uid: Some("VST3-amp".into()),
        },
        &st,
    );
    m.apply(C::Remove(StripId(0)), &st);
    // the next launch numbers strips from 0 again
    let mut m = Mixer::load(&st);
    add(&mut m);
    let vm = m.vm();
    assert_eq!(vm.strips[0].slots[0].uid.as_deref(), Some("VST3-amp"));
    assert!(
        vm.strips[1].slots.iter().all(|s| s.uid.is_none()),
        "the new strip's rack is empty"
    );
    let new = vm.strips[1].id;
    m.apply(C::Remove(new), &st);
    assert_eq!(
        Mixer::load(&st).vm().strips[0].slots[0].uid.as_deref(),
        Some("VST3-amp"),
        "still saved"
    );
}

/// Saved slots load once a scan names their plug-ins: the layout goes again, only when the list changed.
#[test]
fn a_scan_sends_the_layout_again_so_saved_plug_ins_load() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(
        C::Place {
            at: at(0, 0),
            uid: Some("VST3-amp".into()),
        },
        &st,
    );
    let list = vec![fx("VST3-amp", "Amp", "Acme")];
    assert!(matches!(
        m.apply(C::Plugins(list.clone()), &st)[..],
        [EngineChange::Strips(_)]
    ));
    assert!(
        m.apply(C::Plugins(list), &st).is_empty(),
        "the same list: nothing to send"
    );
    m.apply(C::Plugins(vec![fx("VST3-other", "Other", "Acme")]), &st);
    assert_eq!(m.vm().strips[0].slots[0].problem.as_deref(), Some("Not installed"));
}

#[test]
fn the_device_opens_while_the_window_or_a_call_holds_it_and_follows_the_low_latency_strip() {
    use pf_core::EngineOpen;
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    let open = |label: &str, others: &[&str], shared| {
        EngineChange::Open(EngineOpen {
            label: label.into(),
            id: String::new(),
            others: others.iter().map(|o| (*o).into()).collect(),
            shared,
            inputs: 2,
            outputs: 2,
            buffer: 128,
        })
    };
    let add = |label: &str, low_latency| C::AddInput {
        id: label.into(),
        label: label.into(),
        low_latency,
    };
    assert_eq!(m.apply(add("Yeti", false), &st).len(), 1, "nothing holds it: no open");
    assert_eq!(
        m.apply(C::Shown, &st),
        vec![
            open("", &["Yeti"], true),
            EngineChange::Monitor {
                on: false,
                first_output: 0
            }
        ],
        "the first strip's, shared"
    );
    assert_eq!(m.vm().strips[0].device.as_ref().unwrap().text, "Opening…");
    let out = m.apply(add("Analogue 1 + 2 (Focusrite USB Audio)", true), &st);
    assert_eq!(
        out.iter().find(|c| matches!(c, EngineChange::Open(_))),
        Some(&open("Analogue 1 + 2 (Focusrite USB Audio)", &["Yeti"], false)),
        "a Low latency strip's input wins, never shared"
    );
    let picked = C::Picked {
        device: "Focusrite USB ASIO".into(),
        path: "ASIO".into(),
        refused: None,
        driver: None,
    };
    m.apply(picked, &st);
    let vm = m.vm();
    assert!(vm.strips[0].device.is_none(), "on its own strip only");
    let d = vm.strips[2].device.clone().unwrap();
    assert_eq!(
        (d.text.as_str(), d.can_measure),
        ("Running on Focusrite USB ASIO · ASIO", true)
    );
    assert_eq!(
        m.apply(
            C::Fader {
                strip: StripId(2),
                db: -3.0
            },
            &st
        )
        .len(),
        1,
        "a mix change reopens nothing"
    );
    assert_eq!(
        m.apply(C::Measure, &st),
        vec![EngineChange::Measure { output: 0, input: 0 }]
    );
    m.apply(C::Measured(Ok(Some(240))), &st);
    assert_eq!(
        m.vm().strips[2].device.clone().unwrap().round_trip.as_deref(),
        Some("Round trip 5.0 ms (240 frames)")
    );
    m.apply(C::InCall(true), &st);
    let out = m.apply(C::Closed, &st);
    assert!(!out.contains(&EngineChange::Close), "a call still holds it");
    m.apply(C::DeviceProblem("Focusrite USB was unplugged".into()), &st);
    let d = m.vm().strips[2].device.clone().unwrap();
    assert_eq!(
        (d.problem.as_deref(), d.can_measure),
        (Some("Focusrite USB was unplugged"), false)
    );
    assert!(m.apply(C::Measure, &st).is_empty(), "nothing open to measure");
    let out = m.apply(C::Remove(StripId(2)), &st);
    assert_eq!(
        out.iter().find(|c| matches!(c, EngineChange::Open(_))),
        Some(&open("", &["Yeti"], true)),
        "an input change opens it again"
    );
    // an open song holds it too (#1023)
    m.apply(C::Jam(true), &st);
    assert!(m.apply(C::InCall(false), &st).is_empty(), "the jam room still holds it");
    assert_eq!(
        m.apply(C::Jam(false), &st),
        vec![EngineChange::Close],
        "nothing holds it"
    );
    assert!(m.vm().strips.iter().all(|s| s.device.is_none()));
    assert_eq!(
        m.apply(C::Jam(true), &st),
        vec![
            open("", &["Yeti"], true),
            EngineChange::Monitor {
                on: false,
                first_output: 0
            }
        ],
        "a song opens it"
    );
}

#[test]
fn the_device_picker_moves_every_device_strip_and_each_picks_its_input() {
    use pf_core::{AudioDevice, EngineOpen};
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(C::Shown, &st);
    assert!(m.vm().devices.is_empty(), "nothing listed yet");
    assert_eq!(m.vm().devices_text.as_deref(), Some("Looking for audio devices…"));
    assert!(m.vm().strips[0].channels.is_empty());
    let dev = |id: &str, name: &str, inputs| AudioDevice {
        id: id.into(),
        name: name.into(),
        inputs,
        outputs: 2,
        loopback: None,
        default_output: false,
        default_input: false,
    };
    m.apply(
        C::Devices(vec![
            dev("headset", "USB Headset", 1),
            dev("speakers", "MacBook Pro Speakers", 0),
            dev("2i2", "Scarlett 2i2 USB", 2),
            dev("18i20", "Scarlett 18i20 USB", 18),
        ]),
        &st,
    );
    let vm = m.vm();
    let names: Vec<_> = vm.devices.iter().map(|d| d.name.as_str()).collect();
    assert_eq!(
        names,
        ["USB Headset", "Scarlett 2i2 USB", "Scarlett 18i20 USB"],
        "inputs only"
    );
    assert!(vm.devices.iter().all(|d| !d.picked), "the system's: none named yet");
    assert_eq!(
        (vm.devices[1].detail.as_str(), vm.devices_text.clone()),
        ("2 in · 2 out", None)
    );

    let out = m.apply(C::Device("2i2".into()), &st);
    assert!(matches!(out[0], EngineChange::Strips(_)));
    assert_eq!(
        out.iter().find(|c| matches!(c, EngineChange::Open(_))),
        Some(&EngineChange::Open(EngineOpen {
            label: "Scarlett 2i2 USB".into(),
            id: "2i2".into(),
            others: vec![],
            shared: true,
            inputs: 2,
            outputs: 2,
            buffer: 128,
        }))
    );
    assert!(m.vm().devices[1].picked);
    assert!(
        st.get("inputs")
            .unwrap()
            .contains(r#""id":"2i2","label":"Scarlett 2i2 USB""#)
    );
    let texts: Vec<_> = m.vm().strips[0].channels.iter().map(|c| c.text.clone()).collect();
    assert_eq!(texts, ["In 1 + 2", "In 1", "In 2"]);
    assert!(m.vm().strips[0].channels[0].picked, "both, as today's default");

    let out = m.apply(
        C::Channel {
            strip: StripId(0),
            channel: Some(1),
        },
        &st,
    );
    assert_eq!(strips(&out)[0].input, EngineInput::Mono(1), "In 2");
    assert!(m.vm().strips[0].channels[2].picked);
    // a new strip comes onto the device in use, so adding one never moves the device
    let out = m.apply(
        C::AddInput {
            id: String::new(),
            label: String::new(),
            low_latency: true,
        },
        &st,
    );
    assert!(
        out.iter()
            .any(|c| matches!(c, EngineChange::Open(o) if o.label == "Scarlett 2i2 USB" && !o.shared)),
        "{out:?}"
    );
    // a big interface: up to In 8 opened and offered
    let out = m.apply(C::Device("18i20".into()), &st);
    assert!(out.iter().any(|c| matches!(c, EngineChange::Open(o) if o.inputs == 8)));
    assert_eq!(m.vm().strips[0].channels.len(), 9);
    // a one-input device: In 1, lit
    let out = m.apply(C::Device("headset".into()), &st);
    assert!(out.iter().any(|c| matches!(c, EngineChange::Open(o) if o.inputs == 1)));
    let ch = &m.vm().strips[0].channels;
    assert_eq!((ch.len(), ch[0].text.as_str(), ch[0].picked), (1, "In 1", true));
    assert_eq!(strips(&m.start())[0].input, EngineInput::Mono(0));
    // the engine opened another API's device for it (an ASIO driver): the chip stays on the one picked
    m.apply(
        C::Picked {
            device: "Focusrite USB ASIO".into(),
            path: "ASIO".into(),
            refused: None,
            driver: None,
        },
        &st,
    );
    assert!(m.vm().devices[0].picked);
    assert!(!m.vm().strips[0].channels.is_empty());
    assert!(m.apply(C::Device("nope".into()), &st).is_empty(), "only a listed one");
    m.apply(C::Devices(vec![]), &st);
    assert_eq!(
        m.vm().devices_text.as_deref(),
        Some("No audio device the mixer can run on: plug one in, then Rescan")
    );
}

#[test]
fn a_daw_strips_pair_stays_on_the_device() {
    use pf_core::AudioDevice;
    let st = MemStorage::default();
    st.set("inputs", r#"[{"id":"x","label":"Big","music":true,"channel":2}]"#);
    let mut m = Mixer::load(&st);
    let dev = |id: &str, inputs| AudioDevice {
        id: id.into(),
        name: id.into(),
        inputs,
        outputs: 2,
        loopback: None,
        default_output: false,
        default_input: false,
    };
    m.apply(C::Devices(vec![dev("Big", 4), dev("Three", 3)]), &st);
    m.apply(C::Device("Big".into()), &st);
    let texts: Vec<_> = m.vm().strips[0]
        .channels
        .iter()
        .map(|c| (c.text.clone(), c.picked))
        .collect();
    assert_eq!(
        texts,
        [
            ("In 1 + 2".into(), false),
            ("In 2 + 3".into(), false),
            ("In 3 + 4".into(), true)
        ]
    );
    m.apply(C::Device("Three".into()), &st);
    assert_eq!(
        strips(&m.start())[0].input,
        EngineInput::Stereo(0),
        "In 3 + 4 isn't there: In 1 + 2"
    );
}

#[test]
fn a_slot_today_saved_takes_the_scanned_plug_ins_uid_by_its_alias() {
    let st = MemStorage::default();
    st.set("inputs", r#"[{"id":"","type":"guitar","key":"k1"}]"#);
    // as today's rack converts (pre…, amp, post…): the amp and a JUCE-named effect
    st.set(
        "rack:k1",
        r#"{"slots":[{"uid":"VST3-Fuzz-1a2b-3c4d","state":"AQ==."},{"uid":"amp","bypass":true},null,null,null,null,null,null,null,null,null,null,null,null,null]}"#,
    );
    let mut m = Mixer::load(&st);
    let fuzz = Plugin {
        aliases: vec!["VST3-Fuzz-1a2b-3c4d".into()],
        ..fx("VST3-0123", "Fuzz", "Acme")
    };
    let amp = Plugin {
        aliases: vec!["amp".into()],
        ..fx("VST3-4567", "TONE3000", "TONE3000")
    };
    let out = m.apply(C::Plugins(vec![fuzz, amp]), &st);
    let s = &strips(&out)[0];
    let uids: Vec<_> = s
        .slots
        .iter()
        .flatten()
        .map(|x| (x.uid.as_str(), x.name.as_str()))
        .collect();
    assert_eq!(uids, [("VST3-0123", "Fuzz"), ("VST3-4567", "TONE3000")]);
    assert_eq!(
        s.slots[0].as_ref().unwrap().state.as_deref(),
        Some("AQ==."),
        "its state stays"
    );
    assert!(s.slots[1].as_ref().unwrap().bypass);
    let saved = st.get("rack:k1").unwrap();
    assert!(saved.contains(r#""uid":"VST3-0123""#) && saved.contains(r#""uid":"VST3-4567""#));
    let vm = m.vm();
    assert_eq!(vm.strips[0].slots[1].credit.as_deref(), Some("Powered by TONE3000"));
    assert!(vm.strips[0].slots.iter().all(|s| s.problem.is_none()));
}

fn scene(m: &mut Mixer, st: &MemStorage, cmd: pf_core::SceneCommand) -> Vec<EngineChange> {
    m.apply(C::Scene(cmd), st)
}

#[test]
fn a_scene_saves_the_mix_and_loads_it_back_with_its_low_latency_racks() {
    use pf_core::SceneCommand as S;
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(
        C::AddInput {
            id: String::new(),
            label: "Interface".into(),
            low_latency: true,
        },
        &st,
    );
    m.apply(
        C::Place {
            at: at(1, 0),
            uid: Some("VST3-amp".into()),
        },
        &st,
    );
    m.apply(C::Protect(false), &st);
    assert!(
        m.vm().ask_before_load,
        "an unsaved mix with a Low latency strip asks first"
    );
    scene(
        &mut m,
        &st,
        S::Save {
            name: "  ".into(),
            at: 1,
        },
    );
    let vm = m.vm();
    assert_eq!(vm.scenes.len(), 1);
    assert_eq!(vm.scenes[0].name, "Scene 1");
    assert_eq!(vm.scene_status.as_deref(), Some("Saved Scene 1"));
    let id = vm.scenes[0].id.clone();
    assert!(st.get(&format!("presetRacks:{id}")).unwrap().contains("VST3-amp"));

    // the mix changes, then the scene comes back: two strips, the rack under a new key, Protect off
    m.apply(C::Remove(StripId(1)), &st);
    m.apply(C::Protect(true), &st);
    let out = scene(&mut m, &st, S::Load(id.clone()));
    assert!(out.contains(&EngineChange::Protect { on: false }));
    assert!(
        out.iter().any(|c| matches!(
            c,
            EngineChange::Place {
                strip: 1,
                slot: 0,
                insert: Some(_)
            }
        )),
        "placed again, so its saved state loads (not the running one)"
    );
    let vm = m.vm();
    assert_eq!(vm.strips.len(), 2);
    assert!(vm.strips[1].low_latency);
    assert_eq!(vm.strips[1].slots[0].uid.as_deref(), Some("VST3-amp"));
    assert_eq!(vm.scene_status.as_deref(), Some("Loaded Scene 1"));
    assert_eq!(Mixer::load(&st).vm().strips.len(), 2, "saved as the mix");

    // rename, then delete: gone for good, its racks too
    scene(
        &mut m,
        &st,
        S::Rename {
            id: id.clone(),
            name: "Band".into(),
        },
    );
    assert_eq!(m.vm().scenes[0].name, "Band");
    scene(&mut m, &st, S::Delete(id.clone()));
    assert!(m.vm().scenes.is_empty());
    assert!(st.get("presetsGone").unwrap().contains(&id));
    assert!(st.get(&format!("presetRacks:{id}")).is_none());
}

#[test]
fn a_scene_from_another_computer_keeps_its_strips_but_says_the_plug_in_settings_stayed_there() {
    use pf_core::SceneCommand as S;
    let st = MemStorage::default();
    st.set(
        "scenes",
        r#"[{"id":"0b8f6f8e-1c1a-4b7e-9d6e-2f1e0c9a7b11","name":"Gig","at":1,"protect":true,
            "inputs":[{"id":"","label":"","key":"a1"},{"id":"","label":"","key":"b2","type":"guitar"}]}]"#,
    );
    let mut m = Mixer::load(&st);
    assert_eq!(m.vm().scenes.len(), 1);
    scene(&mut m, &st, S::Load("0b8f6f8e-1c1a-4b7e-9d6e-2f1e0c9a7b11".into()));
    let vm = m.vm();
    assert_eq!(vm.strips.len(), 2);
    assert!(
        vm.scene_status
            .unwrap()
            .ends_with("Plug-in settings for its strips are on the computer that saved it")
    );
}

#[test]
fn a_strip_preset_fits_its_own_kind_and_keeps_the_strips_place() {
    use pf_core::SceneCommand as S;
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(
        C::Gate {
            strip: StripId(0),
            on: true,
        },
        &st,
    );
    m.apply(
        C::Fader {
            strip: StripId(0),
            db: -6.0,
        },
        &st,
    );
    m.apply(
        C::Name {
            strip: StripId(0),
            name: "Lead".into(),
        },
        &st,
    );
    scene(
        &mut m,
        &st,
        S::SavePreset {
            strip: StripId(0),
            name: "Vox".into(),
            looks: false,
            at: 1,
        },
    );
    m.apply(
        C::AddInput {
            id: String::new(),
            label: "USB mic".into(),
            low_latency: false,
        },
        &st,
    );
    m.apply(
        C::AddInput {
            id: String::new(),
            label: "Interface".into(),
            low_latency: true,
        },
        &st,
    );
    let vm = m.vm();
    assert_eq!(vm.strips[1].presets.len(), 1, "a mic preset fits a mic strip");
    assert!(vm.strips[2].presets.is_empty(), "not a Low latency one");
    assert_eq!(vm.strips[2].other_presets, 1);
    let id = vm.strips[1].presets[0].id.clone();
    scene(&mut m, &st, S::LoadPreset { strip: StripId(1), id });
    let vm = m.vm();
    let v = &vm.strips[1];
    assert_eq!(v.id, StripId(1), "the same strip, in its place");
    assert_eq!(v.gate.as_ref().unwrap().text, "−50 dB", "the processing came");
    assert_eq!(v.fader_text, "0.0 dB", "without looks, the fader stays");
    assert_ne!(v.name, "Lead");
    assert_eq!(vm.strips.len(), 3);
}

#[test]
fn friends_and_hear_play_on_the_output_pair_picked_and_back_on_out_1_2_when_its_gone() {
    use pf_core::AudioDevice;
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(C::Shown, &st);
    let dev = |id: &str, outputs| AudioDevice {
        id: id.into(),
        name: id.into(),
        inputs: 2,
        outputs,
        loopback: None,
        default_output: false,
        default_input: false,
    };
    m.apply(C::Devices(vec![dev("18i20", 10), dev("2i2", 2)]), &st);
    m.apply(C::Device("2i2".into()), &st);
    m.apply(
        C::Picked {
            device: "2i2".into(),
            path: "2i2".into(),
            refused: None,
            driver: None,
        },
        &st,
    );
    let out = m.apply(C::Device("18i20".into()), &st);
    assert!(
        out.iter().any(|c| matches!(c, EngineChange::Open(o) if o.outputs == 8)),
        "the device's outputs, up to 8"
    );
    let texts: Vec<_> = m.vm().outputs.iter().map(|o| o.text.clone()).collect();
    assert_eq!(texts, ["Out 1 + 2", "Out 3 + 4", "Out 5 + 6", "Out 7 + 8"]);
    assert_eq!(
        m.apply(C::Output(2), &st),
        [EngineChange::Monitor {
            on: false,
            first_output: 2
        }]
    );
    assert!(m.vm().outputs[1].picked);
    assert!(m.apply(C::Output(3), &st).is_empty(), "pairs start on odd outputs");
    assert!(m.apply(C::Output(8), &st).is_empty(), "past the device's");
    // saved, and on a device without it: Out 1 + 2
    assert!(Mixer::load(&st).start().contains(&EngineChange::Monitor {
        on: false,
        first_output: 0
    }));
    m.apply(
        C::Picked {
            device: "18i20".into(),
            path: "18i20".into(),
            refused: None,
            driver: None,
        },
        &st,
    );
    let out = m.apply(C::Device("2i2".into()), &st);
    assert!(
        out.iter().any(|c| matches!(c, EngineChange::Open(o) if o.outputs == 2)),
        "the new device's counts, not the running one's"
    );
    assert!(out.contains(&EngineChange::Monitor {
        on: false,
        first_output: 0
    }));
    assert!(m.vm().outputs[0].picked);
}

#[test]
fn a_scene_keeps_a_mic_strips_plug_ins_and_asks_before_loading_over_them() {
    use pf_core::SceneCommand as S;
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(
        C::Place {
            at: at(0, 0),
            uid: Some("VST3-deesser".into()),
        },
        &st,
    );
    scene(
        &mut m,
        &st,
        S::Save {
            name: "Talk".into(),
            at: 1,
        },
    );
    assert!(m.vm().ask_before_load, "a strip with plug-ins always asks");
    let id = m.vm().scenes[0].id.clone();
    scene(&mut m, &st, S::Load(id));
    assert_eq!(m.vm().strips[0].slots[0].uid.as_deref(), Some("VST3-deesser"));
    assert_eq!(
        Mixer::load(&st).vm().strips[0].slots[0].uid.as_deref(),
        Some("VST3-deesser"),
        "saved under its new key"
    );
}

#[test]
fn a_daw_strip_is_a_stereo_pair_without_a_gate_on_the_device_in_use() {
    use pf_core::AudioDevice;
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(C::Shown, &st);
    let dev = AudioDevice {
        id: "2i2".into(),
        name: "Scarlett 2i2".into(),
        inputs: 4,
        outputs: 2,
        loopback: None,
        default_output: false,
        default_input: false,
    };
    m.apply(C::Devices(vec![dev]), &st);
    m.apply(C::Device("2i2".into()), &st);
    let out = m.apply(C::AddDaw, &st);
    let e = &strips(&out)[1];
    assert_eq!(e.input, EngineInput::Stereo(0));
    assert!(e.gate.is_none() && !e.instrument);
    let vm = m.vm();
    let v = &vm.strips[1];
    assert_eq!((v.name.as_str(), v.source.as_str()), ("DAW", "Scarlett 2i2"));
    let texts: Vec<_> = v.channels.iter().map(|c| c.text.as_str()).collect();
    assert_eq!(
        texts,
        ["In 1 + 2", "In 2 + 3", "In 3 + 4"],
        "pairs: its Loopback may be 3 + 4"
    );
    m.apply(
        C::Channel {
            strip: v.id,
            channel: Some(2),
        },
        &st,
    );
    assert_eq!(
        strips(&Mixer::load(&st).start())[1].input,
        EngineInput::Stereo(2),
        "saved"
    );
}

fn device(id: &str, inputs: u16, outputs: u16, loopback: Option<u16>) -> pf_core::AudioDevice {
    pf_core::AudioDevice {
        id: id.into(),
        name: id.into(),
        inputs,
        outputs,
        loopback,
        default_output: false,
        default_input: false,
    }
}

#[test]
fn add_app_plays_an_app_in_an_aux_slot_and_its_slot_holds_while_others_come_and_go() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    let out = m.apply(C::AddApp("Spotify".into()), &st);
    assert_eq!(strips(&out)[1].input, EngineInput::Aux(0));
    assert!(out.contains(&EngineChange::Aux {
        slot: 0,
        source: Some(AuxSource::App("Spotify".into()))
    }));
    assert_eq!(m.vm().strips[1].name, "Spotify");
    assert!(m.vm().strips[1].gate.is_none(), "an app has no gate");
    let out = m.apply(C::AddApp("Music".into()), &st);
    assert_eq!(strips(&out)[2].input, EngineInput::Aux(1));
    // Spotify goes: Music keeps slot 1 (its capture runs on), slot 0 empties
    let spotify = m.vm().strips[1].id;
    let out = m.apply(C::Remove(spotify), &st);
    assert_eq!(strips(&out)[1].input, EngineInput::Aux(1));
    assert!(out.contains(&EngineChange::Aux { slot: 0, source: None }));
    assert!(!out.iter().any(|c| matches!(c, EngineChange::Aux { slot: 1, .. })));
    // a problem shows on its strip; a restarted engine hears the slots again
    m.apply(
        C::AppProblem {
            slot: 1,
            problem: Some("Music isn't running".into()),
        },
        &st,
    );
    assert_eq!(m.vm().strips[1].note.as_deref(), Some("Music isn't running"));
    let out = m.apply(C::Resync, &st);
    assert_eq!(
        strips(&out)[1].input,
        EngineInput::Aux(0),
        "a new engine: slots from the first"
    );
    assert!(out.contains(&EngineChange::Aux {
        slot: 0,
        source: Some(AuxSource::App("Music".into()))
    }));
    // four apps at most
    for a in ["A", "B", "C"] {
        m.apply(C::AddApp(a.into()), &st);
    }
    assert!(!m.vm().can_add_app);
    assert!(m.apply(C::AddApp("E".into()), &st).is_empty());
    // saved as today's app saves an app strip
    let again = Mixer::load(&st);
    assert_eq!(again.vm().strips[1].source, "Music");
}

/// #1323: with only app strips left, the device is the system's output alone (no inputs), so they still play and
/// record; a device strip back takes it again.
#[test]
fn only_app_strips_open_the_output_alone() {
    use pf_core::EngineOpen;
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(C::Shown, &st);
    m.apply(C::AddApp("Spotify".into()), &st);
    let voice = m.vm().strips[0].id;
    let out = m.apply(C::Remove(voice), &st);
    assert_eq!(
        out.iter().find(|c| matches!(c, EngineChange::Open(_))),
        Some(&EngineChange::Open(EngineOpen {
            label: String::new(),
            id: String::new(),
            others: Vec::new(),
            shared: true,
            inputs: 0,
            outputs: 2,
            buffer: 128,
        })),
        "{out:?}"
    );
    assert!(!out.contains(&EngineChange::Close), "{out:?}");
    let out = m.apply(
        C::AddInput {
            id: "Yeti".into(),
            label: "Yeti".into(),
            low_latency: false,
        },
        &st,
    );
    let Some(EngineChange::Open(o)) = out.iter().find(|c| matches!(c, EngineChange::Open(_))) else {
        panic!("{out:?}")
    };
    assert_eq!((o.label.as_str(), o.inputs), ("Yeti", 2), "the mic's device again");
}

#[test]
fn an_input_only_device_opens_without_outputs_and_friends_play_on_another() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(C::Shown, &st);
    let list = vec![
        device("mic", 1, 0, None),
        device("speakers", 0, 2, None),
        device("2i2", 2, 2, None),
    ];
    m.apply(C::Devices(list), &st);
    let out = m.apply(C::Device("mic".into()), &st);
    assert!(out.iter().any(|c| matches!(c, EngineChange::Open(o) if o.outputs == 0)));
    assert!(
        out.contains(&EngineChange::Output(Some(("speakers".into(), 0)))),
        "{out:?}"
    );
    let vm = m.vm();
    assert!(vm.outputs.is_empty(), "no pairs of its own");
    assert_eq!(vm.devices.len(), 2, "the strips' picker lists input devices only");
    let picked: Vec<_> = vm.output_devices.iter().map(|d| (d.name.as_str(), d.picked)).collect();
    assert_eq!(picked, [("speakers", true), ("2i2", false)]);
    // pick 2i2's outputs, then run the strips on 2i2: friends follow the pick, never "elsewhere" on itself
    let out = m.apply(C::OutputDevice(Some("2i2".into())), &st);
    assert_eq!(out, [EngineChange::Output(Some(("2i2".into(), 0)))]);
    assert_eq!(st.get("monitorDevice").as_deref(), Some("2i2"));
    let out = m.apply(C::Device("2i2".into()), &st);
    assert!(out.contains(&EngineChange::Output(None)));
    m.apply(C::OutputProblem(Some("gone".into())), &st);
    assert_eq!(m.vm().output_problem.as_deref(), Some("gone"));
}

#[test]
fn a_daw_strip_lands_on_the_devices_loopback_pair() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(C::Shown, &st);
    m.apply(C::Devices(vec![device("x", 6, 2, Some(4))]), &st);
    m.apply(C::Device("x".into()), &st);
    let out = m.apply(C::AddDaw, &st);
    assert_eq!(strips(&out)[1].input, EngineInput::Stereo(4));
}

#[test]
fn a_daw_strip_without_a_loopback_plays_a_virtual_cable_in_an_aux_slot() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(C::Shown, &st);
    m.apply(C::Devices(vec![device("x", 2, 2, None)]), &st);
    m.apply(C::Device("x".into()), &st);
    assert!(m.vm().cable_links, "no cable, no Loopback: the help links them");
    let cable = pf_core::AudioDevice {
        name: "BlackHole 2ch".into(),
        ..device("bh", 2, 2, None)
    };
    m.apply(C::Devices(vec![device("x", 2, 2, None), cable]), &st);
    assert!(!m.vm().cable_links);
    let out = m.apply(C::AddDaw, &st);
    assert_eq!(strips(&out)[1].input, EngineInput::Aux(0));
    assert!(out.contains(&EngineChange::Aux {
        slot: 0,
        source: Some(AuxSource::Device {
            id: "bh".into(),
            first: 0,
            mono: false,
        })
    }));
    let vm = m.vm();
    assert!(vm.strips[1].cable && vm.strips[1].daw);
    assert_eq!(vm.strips[1].source, "BlackHole 2ch");
    assert!(
        vm.strips[1].channels.is_empty(),
        "no channel chips: it isn't on the device"
    );
    // the device stays the mic's, and a restart keeps the cable
    let picked = vm.devices.iter().find(|d| d.picked).map(|d| d.id.clone());
    assert_eq!(picked.as_deref(), Some("x"));
    assert_eq!(strips(&Mixer::load(&st).start())[1].input, EngineInput::Aux(0));
}

#[test]
fn a_cable_strip_past_the_four_aux_slots_says_why_it_is_silent() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(C::Shown, &st);
    let cable = pf_core::AudioDevice {
        name: "CABLE Output (VB-Audio Virtual Cable)".into(),
        ..device("vb", 2, 0, None)
    };
    m.apply(C::Devices(vec![device("x", 2, 2, None), cable]), &st);
    m.apply(C::Device("x".into()), &st);
    for app in ["A", "B", "C", "D"] {
        m.apply(C::AddApp(app.into()), &st);
    }
    m.apply(C::AddDaw, &st);
    let vm = m.vm();
    let last = vm.strips.last().unwrap();
    assert!(last.cable);
    assert_eq!(
        last.note.as_deref(),
        Some("Four apps, cables or other devices already play: remove one to hear this one")
    );
}

#[test]
fn an_insert_failure_marks_its_slot_only_while_that_plug_in_sits_there() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(
        C::Place {
            at: at(0, 0),
            uid: Some("a".into()),
        },
        &st,
    );
    let failed = |uid: &str| C::InsertFailed {
        strip: 0,
        slot: 0,
        uid: Some(uid.into()),
        reason: "no bundle".into(),
    };
    m.apply(failed("b"), &st);
    assert_eq!(m.vm().strips[0].slots[0].problem, None, "another plug-in failed there");
    m.apply(failed("a"), &st);
    assert_eq!(m.vm().strips[0].slots[0].problem.as_deref(), Some("no bundle"));
}

#[test]
fn a_plug_in_that_crashed_the_engine_twice_is_kept_off_until_turned_back_on() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(
        C::Place {
            at: at(0, 0),
            uid: Some("a".into()),
        },
        &st,
    );
    let crashed = |uid: &str| C::Crashed {
        strip: 0,
        slot: 0,
        name: "Fuzz".into(),
        uid: uid.into(),
    };
    m.apply(crashed("b"), &st);
    assert!(
        !m.vm().strips[0].slots[0].bypass,
        "another plug-in crashed there: a late notice"
    );
    assert!(m.apply(crashed("a"), &st).is_empty(), "the engine bypassed it already");
    let slot = &m.vm().strips[0].slots[0];
    assert!(slot.bypass);
    assert_eq!(
        slot.problem.as_deref(),
        Some("Fuzz crashed the engine twice, so it's kept off")
    );
    assert!(
        Mixer::load(&st).vm().strips[0].slots[0].bypass,
        "kept off after a restart"
    );
    m.apply(
        C::Bypass {
            at: at(0, 0),
            on: false,
        },
        &st,
    );
    assert_eq!(m.vm().strips[0].slots[0].problem, None, "turned back on: tried again");
}

#[test]
fn friends_follow_the_system_default_output_and_an_explicit_pick_wins() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(C::Shown, &st);
    let list = |default: &str| {
        ["mic", "speakers", "airpods"]
            .map(|id| pf_core::AudioDevice {
                default_output: id == default,
                default_input: false,
                ..device(id, u16::from(id == "mic"), u16::from(id != "mic") * 2, None)
            })
            .to_vec()
    };
    m.apply(C::Devices(list("airpods")), &st);
    let out = m.apply(C::Device("mic".into()), &st);
    assert!(
        out.contains(&EngineChange::Output(Some(("airpods".into(), 0)))),
        "{out:?}"
    );
    // the user switches the Mac's output: the engine lists again, friends follow
    let out = m.apply(C::Devices(list("speakers")), &st);
    assert!(
        out.contains(&EngineChange::Output(Some(("speakers".into(), 0)))),
        "{out:?}"
    );
    // an explicit pick wins over a later change
    m.apply(C::OutputDevice(Some("airpods".into())), &st);
    let out = m.apply(C::Devices(list("speakers")), &st);
    assert!(
        !out.contains(&EngineChange::Output(Some(("speakers".into(), 0)))),
        "{out:?}"
    );
    assert_eq!(
        m.vm().output_devices.iter().find(|d| d.picked).map(|d| d.name.as_str()),
        Some("airpods")
    );
}

#[test]
fn jam_racks_follow_the_mixers_strips_keep_their_slots_and_are_saved_per_song_track() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(C::Plugins(vec![fx("VST3-fuzz", "Fuzz", "Acme")]), &st);
    let rack = |track: &str| pf_core::JamRack {
        track: track.into(),
        name: format!("Track {track}"),
        gain_db: -6.0,
        pan: 0.5,
        keep: true,
        route: pf_core::JamRoute::Own,
        instrument: None,
        unplaced: false,
    };
    let out = m.apply(
        C::JamRacks {
            song: "s1".into(),
            tracks: vec![rack("a"), rack("b")],
        },
        &st,
    );
    let layout = strips(&out);
    assert_eq!(layout.len(), 3, "the voice, then a rack per track");
    assert_eq!(layout[1].input, EngineInput::Jam(0));
    assert_eq!(layout[2].input, EngineInput::Jam(1));
    assert!(!layout[1].mix.send && layout[1].mix.listen);
    assert!((layout[1].mix.fader_db + 6.0).abs() < 0.01 && layout[1].mix.pan == 0.5);
    let vm = m.vm();
    assert_eq!(vm.jam.len(), 2);
    assert_eq!(vm.jam[1].track, "b");
    let b = vm.jam[1].id;
    let out = m.apply(
        C::Place {
            at: SlotAt { strip: b, slot: 0 },
            uid: Some("VST3-fuzz".into()),
        },
        &st,
    );
    assert!(
        matches!(out[0], EngineChange::Place { strip: 2, slot: 0, .. }),
        "{out:?}"
    );
    assert!(st.get("rack:jam-s1-b").is_some_and(|t| t.contains("VST3-fuzz")));
    // a's gone: b is stem 0 now, its plug-in kept
    let out = m.apply(
        C::JamRacks {
            song: "s1".into(),
            tracks: vec![rack("b")],
        },
        &st,
    );
    let layout = strips(&out);
    assert_eq!(layout[1].input, EngineInput::Jam(0));
    assert_eq!(layout[1].slots[0].as_ref().unwrap().uid, "VST3-fuzz");
    // Mix off: the racks go; back on, the saved one loads
    assert_eq!(
        strips(&m.apply(
            C::JamRacks {
                song: "s1".into(),
                tracks: vec![]
            },
            &st
        ))
        .len(),
        1
    );
    let out = m.apply(
        C::JamRacks {
            song: "s1".into(),
            tracks: vec![rack("b")],
        },
        &st,
    );
    assert_eq!(strips(&out)[1].slots[0].as_ref().unwrap().uid, "VST3-fuzz");
}

#[test]
fn jam_dry_flips_are_kept_in_the_racks_file_across_a_song_close() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    let open = |m: &mut Mixer, on: bool| {
        let tracks = if on {
            vec![pf_core::JamRack {
                track: "a".into(),
                name: "A".into(),
                gain_db: 0.0,
                pan: 0.0,
                keep: true,
                route: pf_core::JamRoute::Own,
                instrument: None,
                unplaced: false,
            }]
        } else {
            vec![]
        };
        m.apply(
            C::JamRacks {
                song: "s1".into(),
                tracks,
            },
            &st,
        );
    };
    open(&mut m, true);
    let out = m.apply(
        C::JamDry {
            track: "a".into(),
            clips: vec![json!(7)],
        },
        &st,
    );
    assert!(out.is_empty(), "a flip is no engine change: {out:?}");
    assert_eq!(m.vm().jam[0].dry, vec![json!(7)]);
    assert_eq!(m.vm().jam[0].key, "jam-s1-a");
    open(&mut m, false);
    open(&mut m, true);
    assert_eq!(m.vm().jam[0].dry, vec![json!(7)], "kept with no plug-ins in the rack");
    m.apply(
        C::JamDry {
            track: "a".into(),
            clips: vec![],
        },
        &st,
    );
    assert_eq!(st.get("rack:jam-s1-a"), None, "all Wet and no plug-ins: no file");
}

#[test]
fn jam_racks_past_sixteen_strips_neither_run_nor_take_slots_and_a_volume_is_a_mix_change() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(C::Plugins(vec![fx("VST3-fuzz", "Fuzz", "Acme")]), &st);
    let tracks: Vec<_> = (0..17)
        .map(|i| pf_core::JamRack {
            track: i.to_string(),
            name: String::new(),
            gain_db: 0.0,
            pan: 0.0,
            keep: true,
            route: pf_core::JamRoute::Own,
            instrument: None,
            unplaced: false,
        })
        .collect();
    let out = m.apply(
        C::JamRacks {
            song: "s".into(),
            tracks: tracks.clone(),
        },
        &st,
    );
    assert_eq!(strips(&out).len(), 16, "the voice and 15 racks");
    assert_eq!(m.vm().jam.len(), 15);
    let mut quieter = tracks;
    quieter[0].gain_db = -12.0;
    let out = m.apply(
        C::JamRacks {
            song: "s".into(),
            tracks: quieter,
        },
        &st,
    );
    assert!(out.iter().all(|c| matches!(c, EngineChange::Mix { .. })), "{out:?}");
    assert!(matches!(&out[0], EngineChange::Mix { strip: 1, mix } if (mix.fader_db + 12.0).abs() < 0.01));
}

#[test]
fn the_buffer_is_one_of_three_sizes_kept_and_reopens_the_device_with_it() {
    use pf_core::EngineOpen;
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(C::Shown, &st);
    assert!(m.apply(C::Buffer(100), &st).is_empty(), "not a size on the chips");
    let out = m.apply(C::Buffer(64), &st);
    assert!(
        out.iter()
            .any(|c| matches!(c, EngineChange::Open(EngineOpen { buffer: 64, .. }))),
        "the open runs again with 64"
    );
    assert_eq!(st.get("buffer").as_deref(), Some("64"));
    assert_eq!(m.vm().strips[0].device.as_ref().map(|d| d.buffer), Some(64));
    assert!(m.apply(C::Buffer(64), &st).is_empty(), "the same size does nothing");
    m.apply(C::Reported(Some(480)), &st);
    assert_eq!(
        m.vm().strips[0]
            .device
            .as_ref()
            .and_then(|d| d.latency.clone())
            .as_deref(),
        Some("You hear yourself 10 ms late: playable")
    );
}

#[test]
fn nothing_holding_it_closes_the_mic_at_once_but_idles_an_interface_and_a_calls_mic_a_while() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(C::Shown, &st);
    assert_eq!(
        m.apply(C::Closed, &st).last(),
        Some(&EngineChange::Close),
        "a mic: the OS light goes at once"
    );
    assert_eq!(m.idle(), None);
    // a call lets go for a moment (a redial's roster): the mic stays a few seconds, and comes back with no reopen
    m.apply(C::InCall(true), &st);
    assert!(m.apply(C::InCall(false), &st).is_empty());
    assert_eq!(m.idle(), Some(std::time::Duration::from_secs(5)));
    assert!(
        m.apply(C::InCall(true), &st).is_empty(),
        "back before it slept: nothing reopens"
    );
    assert_eq!(m.idle(), None);
    m.apply(C::InCall(false), &st);
    assert_eq!(
        m.apply(C::Sleep, &st),
        [EngineChange::Close],
        "the grace ran out: the engine sleeps"
    );
    assert!(m.apply(C::Sleep, &st).is_empty(), "a late Sleep does nothing");
    // only a Low latency strip: today's 30 s grace, so the interface isn't closed and opened again
    m.apply(
        C::AddInput {
            id: "2i2".into(),
            label: "2i2".into(),
            low_latency: true,
        },
        &st,
    );
    m.apply(C::Remove(StripId(0)), &st);
    m.apply(C::Jam(true), &st);
    assert!(m.apply(C::Jam(false), &st).is_empty());
    assert_eq!(m.idle(), Some(std::time::Duration::from_secs(30)));
    assert!(
        m.apply(C::Shown, &st).is_empty(),
        "the mixer opens on the running device"
    );
}

#[tokio::test(start_paused = true)]
async fn the_task_puts_the_engine_to_sleep_once_the_grace_runs_out() {
    let st = MemStorage::default();
    let (mut core, task) = spawn_mixer(st.clone());
    let task = tokio::spawn(task);
    core.commands.send(C::InCall(true)).unwrap();
    core.commands.send(C::InCall(false)).unwrap();
    let mut seen = Vec::new();
    while let Some(c) = core.engine.recv().await {
        if c == EngineChange::Close {
            break;
        }
        seen.push(c);
    }
    assert!(seen.iter().any(|c| matches!(c, EngineChange::Open(_))), "{seen:?}");
    drop(core.commands);
    task.await.unwrap();
}

#[test]
fn a_lone_plain_mic_goes_direct_until_something_is_on_it() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    let s = StripId(0);
    assert!(
        !m.vm().strips[0].direct,
        "auto level and noise suppression are on by default"
    );
    m.apply(C::AutoLevel { strip: s, on: false }, &st);
    let out = m.apply(
        C::Noise {
            strip: s,
            mode: pf_core::NoiseMode::Off,
        },
        &st,
    );
    assert!(out.contains(&EngineChange::Direct(true)), "{out:?}");
    assert!(m.vm().strips[0].direct);
    let out = m.apply(C::Pan { strip: s, pan: 0.5 }, &st);
    assert!(out.contains(&EngineChange::Direct(false)), "a pan mixes it");
    m.apply(C::Pan { strip: s, pan: 0.0 }, &st);
    let out = m.apply(
        C::AddInput {
            id: "b".into(),
            label: "b".into(),
            low_latency: false,
        },
        &st,
    );
    assert!(out.contains(&EngineChange::Direct(false)), "two inputs are a mix");
}

#[test]
fn a_strip_says_its_plug_ins_and_their_delay_and_how_late_you_hear_yourself() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(C::Plugins(vec![fx("VST3-a", "A", "X"), fx("VST3-b", "B", "X")]), &st);
    m.apply(C::Shown, &st);
    assert_eq!(m.vm().strips[0].status, None);
    m.apply(
        C::Place {
            at: at(0, 0),
            uid: Some("VST3-a".into()),
        },
        &st,
    );
    m.apply(
        C::Place {
            at: at(0, 1),
            uid: Some("VST3-b".into()),
        },
        &st,
    );
    m.apply(C::StripLatency { strip: 0, frames: 144 }, &st);
    assert_eq!(m.vm().strips[0].status.as_deref(), Some("2 plug-ins · 3.0 ms"));
    m.apply(C::Reported(Some(240)), &st);
    assert_eq!(
        m.vm().strips[0]
            .device
            .as_ref()
            .and_then(|d| d.latency.clone())
            .as_deref(),
        Some("You hear yourself 8 ms late: feels instant"),
        "the driver's 5 ms plus the rack's 3"
    );
}

#[test]
fn dropouts_move_the_buffer_up_a_size_and_say_so() {
    use pf_core::EngineOpen;
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(C::Shown, &st);
    let out = m.apply(C::Dropouts, &st);
    assert!(
        out.iter()
            .any(|c| matches!(c, EngineChange::Open(EngineOpen { buffer: 256, .. })))
    );
    assert_eq!(st.get("buffer").as_deref(), Some("256"), "kept for the next launch");
    let d = m.vm().strips[0].device.clone().unwrap();
    assert_eq!(
        d.buffer_note.as_deref(),
        Some("Dropouts at 128: the buffer went up to 256 (2.7 ms later)")
    );
    assert!(m.apply(C::Dropouts, &st).is_empty(), "256 is the largest");
    m.apply(C::Buffer(128), &st);
    assert_eq!(
        m.vm().strips[0].device.clone().unwrap().buffer_note,
        None,
        "a pick clears it"
    );
}

#[test]
fn an_engine_that_cant_start_says_so_and_retry_opens_the_device_again() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(C::Shown, &st);
    m.apply(C::EngineDown(Some("The audio engine can't start".into())), &st);
    assert_eq!(m.vm().engine_problem.as_deref(), Some("The audio engine can't start"));
    let out = m.apply(C::Retry, &st);
    assert!(out.iter().any(|c| matches!(c, EngineChange::Open(_))), "{out:?}");
    assert_eq!(m.vm().engine_problem, None);
    // a mic with no outputs and nothing else to play on
    m.apply(C::Devices(vec![device("mic", 1, 0, None)]), &st);
    m.apply(C::Device("mic".into()), &st);
    assert_eq!(
        m.vm().output_problem.as_deref(),
        Some("No output to hear on: plug in headphones or speakers, then Rescan")
    );
}

#[test]
fn use_shared_mode_is_kept_per_input_and_opens_the_device_shared_until_exclusive_is_tried_again() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(
        C::AddInput {
            id: "mic".into(),
            label: "Focusrite".into(),
            low_latency: true,
        },
        &st,
    );
    m.apply(C::Shown, &st);
    let picked = |path: &str| C::Picked {
        device: "Focusrite".into(),
        path: path.into(),
        refused: None,
        driver: None,
    };
    let shared_of = |out: &[EngineChange]| {
        out.iter().find_map(|c| match c {
            EngineChange::Open(o) => Some(o.shared),
            _ => None,
        })
    };
    m.apply(picked("WASAPI exclusive"), &st);
    let lead = m.vm().strips.iter().position(|s| s.device.is_some()).unwrap();
    assert_eq!(m.vm().strips[lead].device.as_ref().unwrap().shared_choice, Some(false));
    assert_eq!(shared_of(&m.apply(C::Shared(true), &st)), Some(true), "reopened shared");
    m.apply(picked("WASAPI shared"), &st);
    assert_eq!(m.vm().strips[lead].device.as_ref().unwrap().shared_choice, Some(true));
    assert_eq!(shared_of(&Mixer::load(&st).apply(C::Shown, &st)), Some(true), "kept");
    assert_eq!(
        shared_of(&m.apply(C::Shared(false), &st)),
        Some(false),
        "exclusive tried again"
    );
}

#[test]
fn a_shared_switch_during_a_jam_take_waits_for_its_end() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(
        C::AddInput {
            id: "mic".into(),
            label: "Focusrite".into(),
            low_latency: true,
        },
        &st,
    );
    m.apply(C::Shown, &st);
    m.apply(
        C::Picked {
            device: "Focusrite".into(),
            path: "WASAPI exclusive".into(),
            refused: None,
            driver: None,
        },
        &st,
    );
    let opens = |out: &[EngineChange]| out.iter().filter(|c| matches!(c, EngineChange::Open(_))).count();
    m.apply(C::Taking(true), &st);
    assert_eq!(opens(&m.apply(C::Shared(true), &st)), 0, "held during the take");
    assert_eq!(opens(&m.apply(C::Taking(false), &st)), 1, "reopened when it ends");
    assert_eq!(opens(&m.apply(C::Taking(false), &st)), 0, "only once");
}

#[test]
fn record_a_dry_copy_is_off_by_default_and_saved_as_todays_record_dry() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    let s = StripId(0);
    assert_eq!(m.vm().strips[0].record_dry, Some(false));
    assert!(
        m.apply(C::RecordDry { strip: s, on: true }, &st).is_empty(),
        "no engine change"
    );
    assert_eq!(Mixer::load(&st).vm().strips[0].record_dry, Some(true));
    assert!(st.get("inputs").unwrap().contains("\"recordDry\":true"));
    m.apply(C::RecordDry { strip: s, on: false }, &st);
    assert!(!st.get("inputs").unwrap().contains("recordDry"), "off is not saved");
    m.apply(C::AddApp("Music".into()), &st);
    assert_eq!(m.vm().strips[1].record_dry, None, "an app strip has none");
}

#[test]
fn taking_an_instrument_strips_last_amp_out_turns_its_hear_off() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    let s = StripId(0);
    m.apply(
        C::Plugins(vec![fx("VST3-fuzz", "Fuzz", "Acme"), fx("VST3-t3k", "Amp", "TONE3000")]),
        &st,
    );
    let place = |m: &mut Mixer, slot, uid: Option<&str>| {
        m.apply(
            C::Place {
                at: at(0, slot),
                uid: uid.map(Into::into),
            },
            &st,
        )
    };
    // a mic (vocal) strip keeps Hear
    place(&mut m, 0, Some("VST3-t3k"));
    m.apply(C::Listen { strip: s, on: true }, &st);
    place(&mut m, 0, None);
    assert!(m.vm().strips[0].listen);
    m.apply(C::LowLatency { strip: s, on: true }, &st);
    place(&mut m, 0, Some("VST3-t3k"));
    place(&mut m, 1, Some("amp"));
    place(&mut m, 2, Some("VST3-fuzz"));
    place(&mut m, 2, None);
    place(&mut m, 0, None);
    assert!(m.vm().strips[0].listen, "an amp is still there");
    let out = place(&mut m, 1, None);
    assert!(!m.vm().strips[0].listen, "amp None: Hear off");
    assert!(out.contains(&EngineChange::Monitor {
        on: false,
        first_output: 0
    }));
}

/// The starter of a play for everyone is put on Everyone like a joiner (the app sends `Together(true)` for both), and
/// goes back to its earlier pick when the play ends.
#[test]
fn a_starter_of_a_play_for_everyone_follows_it_too() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    assert_eq!(m.vm().plays_for, PlaysFor::Me);
    m.apply(C::Together(true), &st);
    assert_eq!(m.vm().plays_for, PlaysFor::Everyone);
    m.apply(C::Together(false), &st);
    assert_eq!(m.vm().plays_for, PlaysFor::Me);
}

#[test]
fn a_jam_rack_not_kept_loads_only_when_it_has_saved_inserts() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(C::Plugins(vec![fx("VST3-fuzz", "Fuzz", "Acme")]), &st);
    let rack = |track: &str, keep| pf_core::JamRack {
        track: track.into(),
        name: String::new(),
        gain_db: 0.0,
        pan: 0.0,
        keep,
        route: pf_core::JamRoute::Own,
        instrument: None,
        unplaced: false,
    };
    let jam = |tracks| C::JamRacks {
        song: "s1".into(),
        tracks,
    };
    m.apply(jam(vec![rack("a", true), rack("b", false)]), &st);
    assert_eq!(m.vm().jam.len(), 1);
    let at = pf_core::SlotAt {
        strip: m.vm().jam[0].id,
        slot: 0,
    };
    m.apply(
        C::Place {
            at,
            uid: Some("VST3-fuzz".into()),
        },
        &st,
    );
    m.apply(jam(Vec::new()), &st);
    m.apply(jam(vec![rack("a", false), rack("b", false)]), &st);
    let vm = m.vm();
    assert_eq!(vm.jam.iter().map(|r| r.track.as_str()).collect::<Vec<_>>(), ["a"]);
    let many = (0..20).map(|i| rack(&i.to_string(), true)).collect();
    m.apply(jam(many), &st);
    let vm = m.vm();
    assert_eq!(vm.jam.len() + vm.jam_over.len(), 20);
    assert!(!vm.jam_over.is_empty());
}

/// A second mic strip, so the first has a fader and Mute of its own.
fn second_mic(m: &mut Mixer, st: &MemStorage) {
    m.apply(
        C::AddInput {
            id: String::new(),
            label: String::new(),
            low_latency: false,
        },
        st,
    );
}

fn listed(m: &mut Mixer, st: &MemStorage, name: &str) {
    m.apply(
        C::Devices(vec![pf_core::AudioDevice {
            id: "d".into(),
            name: name.into(),
            inputs: 2,
            outputs: 2,
            loopback: None,
            default_output: true,
            default_input: false,
        }]),
        st,
    );
    m.apply(C::Device("d".into()), st);
}

#[test]
fn a_lone_plain_input_stays_at_0_db_and_unmuted() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    let s = StripId(0);
    assert!(m.vm().strips[0].lone);
    assert!(m.apply(C::Fader { strip: s, db: -12.0 }, &st).is_empty());
    assert!(m.apply(C::Mute { strip: s, on: true }, &st).is_empty());
    second_mic(&mut m, &st);
    assert!(!m.vm().strips[0].lone);
    m.apply(C::Fader { strip: s, db: -12.0 }, &st);
    m.apply(C::Mute { strip: s, on: true }, &st);
    let other = m.vm().strips[1].id;
    let out = m.apply(C::Remove(other), &st);
    // a muted mic never goes on air by itself: its Mute holds until the call's is on
    assert!(strips(&out)[0].mix.mute);
    assert!(m.vm().mute_the_call && m.vm().strips[0].mute);
    assert_eq!(m.vm().strips[0].fader_text, "0.0 dB");
    let out = m.apply(C::CallMuted, &st);
    assert!(!strips(&out)[0].mix.mute);
    assert!(!m.vm().mute_the_call && !m.vm().strips[0].mute);
}

#[test]
fn add_input_guesses_by_the_device_and_a_vocal_is_voice_until_it_has_an_amp() {
    use pf_core::AddGuess;
    for (name, guess) in [
        ("Microphone (Webcam)", AddGuess::Voice),
        ("Performer Mic", AddGuess::Voice),
        ("Focusrite USB ASIO", AddGuess::Instrument),
        ("Analogue 1 + 2", AddGuess::Instrument),
        ("CABLE Output (VB-Audio Virtual Cable)", AddGuess::Daw),
    ] {
        let st = MemStorage::default();
        let mut m = Mixer::load(&st);
        listed(&mut m, &st, name);
        assert_eq!(m.vm().add_guess, guess, "{name}");
    }
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    listed(&mut m, &st, "Focusrite USB ASIO");
    m.apply(C::Plugins(vec![fx("VST3-t3k", "TONE3000", "TONE3000")]), &st);
    let out = m.apply(C::AddVocal, &st);
    let v = &strips(&out)[1];
    assert!(!v.instrument && v.gate.is_none(), "Low latency, sent with your voice");
    let vm = m.vm();
    assert_eq!(
        (vm.strips[1].name.as_str(), vm.strips[1].low_latency, vm.strips[1].track),
        ("Vocal", true, Track::Voice)
    );
    let amp = SlotAt {
        strip: vm.strips[1].id,
        slot: 0,
    };
    let out = m.apply(
        C::Place {
            at: amp,
            uid: Some("VST3-t3k".into()),
        },
        &st,
    );
    assert!(strips(&out)[1].instrument, "an amp moves it to the instrument track");
    // the amp dragged off it, back, and copied onto it: its track follows every time
    let mic = SlotAt {
        strip: vm.strips[0].id,
        slot: 0,
    };
    let drag = |m: &mut Mixer, from, to, copy| m.apply(C::MoveInsert { from, to, copy }, &st);
    let out = drag(&mut m, amp, mic, false);
    assert!(!strips(&out)[1].instrument);
    let out = drag(&mut m, mic, amp, true);
    assert!(strips(&out)[1].instrument);
    let out = m.apply(C::Place { at: amp, uid: None }, &st);
    assert!(!strips(&out)[1].instrument);
}

#[test]
fn reset_strip_keeps_its_source_name_and_colour_and_a_take_refuses_reset_and_scenes() {
    use pf_core::SceneCommand as S;
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(
        C::AddInput {
            id: "if".into(),
            label: "Scarlett 2i2".into(),
            low_latency: true,
        },
        &st,
    );
    let s = m.vm().strips[1].id;
    m.apply(
        C::Name {
            strip: s,
            name: "Bass".into(),
        },
        &st,
    );
    m.apply(C::Fader { strip: s, db: -9.0 }, &st);
    m.apply(C::Trim { strip: s, db: 6.0 }, &st);
    m.apply(
        C::Place {
            at: SlotAt { strip: s, slot: 0 },
            uid: Some("VST3-x".into()),
        },
        &st,
    );
    m.apply(
        C::Scene(S::Save {
            name: "A".into(),
            at: 1,
        }),
        &st,
    );
    let scene = m.vm().scenes[0].id.clone();
    m.apply(C::Taking(true), &st);
    assert!(m.apply(C::ResetStrip(s), &st).is_empty());
    assert!(m.apply(C::Scene(S::Load(scene)), &st).is_empty());
    assert_eq!(m.vm().scene_status.as_deref(), Some("Stop the take first"));
    assert!(m.apply(C::ResetStrip(StripId(0)), &st).is_empty(), "a mic strip too");
    assert!(m.vm().taking);
    m.apply(C::Taking(false), &st);
    m.apply(C::ResetStrip(s), &st);
    let v = &m.vm().strips[1];
    assert_eq!(v.id, s);
    assert_eq!(
        (
            v.name.as_str(),
            v.source.as_str(),
            v.fader_text.as_str(),
            v.trim_text.as_str()
        ),
        ("Bass", "Scarlett 2i2", "0.0 dB", "0.0 dB")
    );
    assert!(v.slots.iter().all(|x| x.uid.is_none()), "a new, empty rack");
}

#[test]
fn hear_on_a_daw_strip_warns_of_feedback_into_its_cable_or_of_hearing_twice() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    let device = |id: &str, name: &str, default_output| pf_core::AudioDevice {
        id: id.into(),
        name: name.into(),
        inputs: 2,
        outputs: 2,
        loopback: None,
        default_output,
        default_input: false,
    };
    let cable = device("c", "CABLE Output (VB-Audio Virtual Cable)", false);
    for (output, warning) in [
        (
            "CABLE Input (VB-Audio Virtual Cable)",
            Some("Feeds back: turn Hear off"),
        ),
        ("Speakers", None),
    ] {
        m.apply(C::Devices(vec![cable.clone(), device("o", output, true)]), &st);
        if m.vm().strips.len() == 1 {
            m.apply(C::AddDaw, &st);
        }
        let s = m.vm().strips[1].id;
        m.apply(C::Listen { strip: s, on: true }, &st);
        assert_eq!(m.vm().strips[1].hear_warning.as_deref(), warning, "{output}");
    }
    // Solo plays it to you too
    let s = m.vm().strips[1].id;
    m.apply(
        C::Devices(vec![
            cable.clone(),
            device("o", "CABLE Input (VB-Audio Virtual Cable)", true),
        ]),
        &st,
    );
    m.apply(C::Listen { strip: s, on: false }, &st);
    m.apply(C::Solo { strip: s, on: true }, &st);
    assert_eq!(
        m.vm().strips[1].hear_warning.as_deref(),
        Some("Feeds back: turn Solo off")
    );
    // the other cables and Voicemeeter
    for (input, output) in [
        ("CABLE-A Output (VB-Audio Cable A)", "CABLE-A Input (VB-Audio Cable A)"),
        (
            "CABLE Output (VB-Audio Virtual Cable)",
            "CABLE In 16 Ch (VB-Audio Virtual Cable)",
        ),
        (
            "Voicemeeter Out B2 (VB-Audio Voicemeeter VAIO)",
            "Voicemeeter AUX Input (VB-Audio Voicemeeter VAIO)",
        ),
        (
            "Voicemeeter Out B3 (VB-Audio Voicemeeter VAIO)",
            "Voicemeeter VAIO3 Input (VB-Audio Voicemeeter VAIO)",
        ),
        (
            "Voicemeeter Out B1 (VB-Audio Voicemeeter VAIO)",
            "Voicemeeter Input (VB-Audio Voicemeeter VAIO)",
        ),
    ] {
        let st = MemStorage::default();
        let mut m = Mixer::load(&st);
        m.apply(
            C::Devices(vec![device("c", input, false), device("o", output, true)]),
            &st,
        );
        m.apply(C::AddDaw, &st);
        let s = m.vm().strips[1].id;
        assert!(!m.vm().strips[1].listen, "Hear starts off");
        assert!(
            m.vm().strips[1]
                .hear_why
                .as_deref()
                .is_some_and(|w| w.contains("feed back"))
        );
        m.apply(C::Listen { strip: s, on: true }, &st);
        assert_eq!(m.vm().strips[1].hear_why, None);
        let warning = m.vm().strips[1].hear_warning.clone();
        assert_eq!(warning.as_deref(), Some("Feeds back: turn Hear off"), "{input}");
    }
    // strips on a device with its own outputs are heard there, not on the system's default
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    let devices = vec![
        device("d", "Focusrite USB Audio", false),
        device("c", "BlackHole 2ch", true),
    ];
    m.apply(C::Devices(devices), &st);
    m.apply(C::Device("d".into()), &st);
    m.apply(C::AddDaw, &st);
    let s = m.vm().strips[1].id;
    m.apply(C::Listen { strip: s, on: true }, &st);
    assert_eq!(m.vm().strips[1].hear_warning, None);
    let s = m.vm().strips[1].id;
    m.apply(
        C::Name {
            strip: s,
            name: "x".repeat(30),
        },
        &st,
    );
    assert_eq!(m.vm().strips[1].name.len(), 24);
}

/// Parity: a strip added or removed never reopens the device (a gap for friends), whatever its input is.
#[test]
fn adding_and_removing_strips_leaves_the_device_open() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(C::Shown, &st);
    m.apply(
        C::Devices(vec![device("2i2", 2, 2, None), device("yeti", 1, 0, None)]),
        &st,
    );
    m.apply(C::Device("2i2".into()), &st);
    let opens = |out: &[EngineChange]| {
        out.iter()
            .any(|c| matches!(c, EngineChange::Open(_) | EngineChange::Close))
    };
    for (id, low_latency) in [("2i2", false), ("yeti", false), ("2i2", true)] {
        let out = m.apply(
            C::AddInput {
                id: id.into(),
                label: id.into(),
                low_latency,
            },
            &st,
        );
        // a Low latency strip takes the lead, still on the same device: opened for it once (exclusive where it can)
        assert_eq!(opens(&out), low_latency, "{id}: {out:?}");
    }
    for _ in 0..2 {
        let id = m.vm().strips[1].id;
        let out = m.apply(C::Remove(id), &st);
        assert!(!opens(&out), "{out:?}");
    }
}

/// Parity: an unplugged mic's strip says so and is silent (never another mic), the others play on, and it comes back
/// on a new id and under Windows' new number.
#[test]
fn an_unplugged_mic_keeps_its_place_and_comes_back() {
    let st = MemStorage::default();
    let mic = |id: &str, name: &str| pf_core::AudioDevice {
        name: name.into(),
        ..device(id, 2, 2, None)
    };
    let (yeti, solo) = ("Microphone (Yeti)", "Analogue 1 + 2 (Scarlett Solo USB)");
    st.set(
        "inputs",
        &json!([{ "id": "s1", "label": solo, "type": "guitar", "key": "g" }, { "id": "y1", "label": yeti }])
            .to_string(),
    );
    let mut m = Mixer::load(&st);
    m.apply(C::Shown, &st);
    let both = vec![mic("y1", yeti), mic("s1", solo)];
    let out = m.apply(C::Devices(both.clone()), &st);
    let inputs = |out: &[EngineChange]| strips(out).iter().map(|s| s.input).collect::<Vec<_>>();
    assert_eq!(
        inputs(&out),
        [EngineInput::Stereo(0), EngineInput::Aux(0)],
        "the Yeti beside the interface"
    );
    let other = |id: &str| EngineChange::Aux {
        slot: 0,
        source: Some(AuxSource::Device {
            id: id.into(),
            first: 0,
            mono: false,
        }),
    };
    assert!(out.contains(&other("y1")), "{out:?}");
    let opened = |out: &[EngineChange]| {
        out.iter().find_map(|c| match c {
            EngineChange::Open(o) => Some((o.label.clone(), o.inputs)),
            _ => None,
        })
    };
    // the interface goes: its strip is silent and says so, the Yeti leads
    m.apply(C::DeviceProblem("It was unplugged".into()), &st);
    let out = m.apply(C::Devices(vec![mic("y1", yeti)]), &st);
    assert_eq!(inputs(&out), [EngineInput::Aux(4), EngineInput::Stereo(0)], "{out:?}");
    assert_eq!(opened(&out), Some((yeti.into(), 2)));
    let vm = m.vm();
    assert!(vm.strips[0].note.as_ref().unwrap().contains("isn't plugged in"));
    assert_eq!(vm.strips[0].source, solo, "its place and its name");
    assert_eq!(vm.strips[1].note, None);
    // both gone: the output alone, so friends are still heard
    let out = m.apply(C::Devices(vec![mic("web", "Webcam")]), &st);
    assert_eq!(opened(&out), Some((String::new(), 0)), "{out:?}");
    // the same with no other mic at all, only speakers
    m.apply(C::Devices(vec![mic("y1", yeti)]), &st);
    let out = m.apply(C::Devices(vec![device("spk", 0, 2, None)]), &st);
    assert_eq!(opened(&out), Some((String::new(), 0)), "{out:?}");
    // back on another port, and saved there: a second strip on the same interface silences neither
    let out = m.apply(C::Devices(vec![mic("s2", solo), mic("y2", yeti)]), &st);
    assert_eq!(inputs(&out), [EngineInput::Stereo(0), EngineInput::Aux(0)]);
    assert_eq!(opened(&out), Some((solo.into(), 2)));
    assert!(out.contains(&other("y2")), "{out:?}");
    assert_eq!(m.vm().strips[0].note, None);
    assert_eq!(m.vm().strips[0].source_id.as_deref(), Some("s2"));
    // a failed listing says nothing: nobody goes silent
    assert_eq!(m.apply(C::DevicesFailed, &st), []);
}

/// #1375's review: before the first list (or when it fails) a strip on another device than the lead's is silent, never
/// on the lead's In 1 + 2; and a listing that fails later leaves an unplugged mic silent.
#[test]
fn a_strip_whose_device_isnt_known_never_plays_another_one() {
    let st = MemStorage::default();
    let mic = |id: &str, name: &str| pf_core::AudioDevice {
        name: name.into(),
        ..device(id, 2, 2, None)
    };
    let (yeti, solo) = ("Microphone (Yeti)", "Analogue 1 + 2 (Scarlett Solo USB)");
    st.set(
        "inputs",
        &json!([{ "id": "s1", "label": solo, "type": "guitar", "key": "g" }, { "id": "y1", "label": yeti }])
            .to_string(),
    );
    let mut m = Mixer::load(&st);
    m.apply(C::Shown, &st);
    let inputs = |m: &mut Mixer| {
        let out = m.apply(C::AddVocal, &st); // anything that sends a layout
        strips(&out).iter().take(2).map(|s| s.input).collect::<Vec<_>>()
    };
    assert_eq!(inputs(&mut m), [EngineInput::Stereo(0), EngineInput::Aux(4)]);
    m.apply(C::Devices(vec![mic("y1", yeti)]), &st);
    assert_eq!(inputs(&mut m), [EngineInput::Aux(4), EngineInput::Stereo(0)]);
    m.apply(C::DevicesFailed, &st);
    assert_eq!(
        inputs(&mut m),
        [EngineInput::Aux(4), EngineInput::Stereo(0)],
        "a failed listing keeps the last good one"
    );
}

/// An input saved as today's "default" follows the system's default input.
#[test]
fn a_strip_on_the_default_input_follows_it() {
    let st = MemStorage::default();
    let list = |default: &str| {
        let mics = ["Microphone (Yeti)", "Microphone (Brio)"].map(|n| pf_core::AudioDevice {
            default_input: n == default,
            ..device(n, 2, 2, None)
        });
        C::Devices(mics.to_vec())
    };
    st.set(
        "inputs",
        &json!([{ "id": "default", "label": "Default - Microphone (Yeti)" }]).to_string(),
    );
    let mut m = Mixer::load(&st);
    m.apply(C::Shown, &st);
    m.apply(list("Microphone (Yeti)"), &st);
    let out = m.apply(list("Microphone (Brio)"), &st);
    let to_brio = |c: &EngineChange| matches!(c, EngineChange::Open(o) if o.label == "Microphone (Brio)");
    assert!(out.iter().any(to_brio), "{out:?}");
    assert_eq!(m.vm().strips[0].note, None);
}

/// #1375's review: a device plugged in (or the running one stopping) during a take changes nothing until the take ends.
#[test]
fn a_device_list_waits_for_the_takes_end() {
    let st = MemStorage::default();
    let mic = |id: &str, name: &str| pf_core::AudioDevice {
        name: name.into(),
        ..device(id, 2, 2, None)
    };
    let (yeti, solo) = ("Microphone (Yeti)", "Analogue 1 + 2 (Scarlett Solo USB)");
    st.set(
        "inputs",
        &json!([{ "id": "s1", "label": solo, "type": "guitar", "key": "g" }, { "id": "y1", "label": yeti }])
            .to_string(),
    );
    let mut m = Mixer::load(&st);
    m.apply(C::Shown, &st);
    m.apply(C::Devices(vec![mic("y1", yeti)]), &st);
    m.sync();
    m.apply(C::Taking(true), &st);
    let both = vec![mic("y1", yeti), mic("s1", solo)];
    assert_eq!(
        m.apply(C::Devices(both.clone()), &st),
        [],
        "the guitar's strip never gets the Yeti"
    );
    assert_eq!(m.sync(), []);
    let out = m.apply(C::Taking(false), &st);
    assert_eq!(strips(&out)[0].input, EngineInput::Stereo(0), "{out:?}");
    assert!(
        out.iter()
            .any(|c| matches!(c, EngineChange::Open(o) if o.label == solo))
    );
    // the device stopped: nothing opens under the take, so the jam room sees it closed and stops the take
    m.apply(C::Taking(true), &st);
    m.apply(C::DeviceProblem("It was unplugged".into()), &st);
    assert_eq!(m.apply(C::Devices(both), &st), []);
    let out = m.apply(C::Taking(false), &st);
    assert!(out.iter().any(|c| matches!(c, EngineChange::Open(_))), "{out:?}");
}

/// #1386's review: a mic is found by its id, else by its exact name alone; one that may be another is never taken.
#[test]
fn two_mics_alike_are_told_apart() {
    let st = MemStorage::default();
    let mic = |id: &str, name: &str| pf_core::AudioDevice {
        name: name.into(),
        ..device(id, 2, 2, None)
    };
    let (one, two) = ("Microphone (USB Audio Device)", "Microphone (2- USB Audio Device)");
    let load = |id: &str| {
        st.set("inputs", &json!([{ "id": id, "label": one }]).to_string());
        let mut m = Mixer::load(&st);
        m.apply(C::Shown, &st);
        m
    };
    let asks = |m: &Mixer| {
        let s = &m.vm().strips[0];
        s.pick_mic && s.note.as_ref().unwrap().contains("pick it")
    };
    // the first is unplugged
    let mut m = load("a");
    m.apply(C::Devices(vec![mic("a", one), mic("b", two)]), &st);
    m.apply(C::Devices(vec![mic("b", two)]), &st);
    assert!(asks(&m));
    // unplugged before the start: nobody saw the two together, so it asks too
    let mut m = load("a");
    let out = m.apply(C::Devices(vec![mic("b", two)]), &st);
    assert!(asks(&m));
    assert_eq!(strips(&out)[0].input, EngineInput::Aux(4), "silent");
    // the user says it's that one
    let strip = m.vm().strips[0].id;
    m.apply(C::StripDevice { strip, id: "b".into() }, &st);
    assert_eq!((m.vm().strips[0].pick_mic, &m.vm().strips[0].note), (false, &None));
    // another mic altogether: nothing to pick from
    let mut m = load("a");
    m.apply(C::Devices(vec![mic("w", "Webcam")]), &st);
    assert!(!m.vm().strips[0].pick_mic);
    // an unknown id (another computer's settings): its exact name, though "2- …" is longer
    let mut m = load("gone");
    m.apply(C::Devices(vec![mic("b", two), mic("a", one)]), &st);
    let vm = m.vm();
    assert_eq!(vm.strips[0].note, None);
    assert_eq!(vm.devices.iter().find(|d| d.picked).map(|d| d.id.as_str()), Some("a"));
}

/// #1386's review: two mics with the very same name (a Mac gives no "2-"): the open names the one meant by its id, and
/// one is never taken for the other.
#[test]
fn two_mics_with_one_name_are_told_apart_by_id() {
    let st = MemStorage::default();
    let name = "USB Audio Device";
    let mic = |id: &str| pf_core::AudioDevice {
        name: name.into(),
        ..device(id, 2, 2, None)
    };
    let opened = |out: &[EngineChange]| {
        out.iter().find_map(|c| match c {
            EngineChange::Open(o) => Some(o.id.clone()),
            _ => None,
        })
    };
    let load = |ids: &[&str]| {
        let inputs: Vec<_> = ids.iter().map(|id| json!({ "id": id, "label": name })).collect();
        st.set("inputs", &json!(inputs).to_string());
        let mut m = Mixer::load(&st);
        m.apply(C::Shown, &st);
        m
    };
    let mut m = load(&["b"]);
    // opened by its name before the first list: the engine refuses two alike, then hears which
    m.apply(
        C::OpenFailed {
            label: Some(name.into()),
            reason: "isn't plugged in".into(),
        },
        &st,
    );
    let out = m.apply(C::Devices(vec![mic("a"), mic("b")]), &st);
    assert_eq!(opened(&out).as_deref(), Some("b"));
    assert_eq!(m.vm().devices.iter().find(|d| d.picked).unwrap().id, "b");
    // the other one, though its name is the same
    let strip = m.vm().strips[0].id;
    let out = m.apply(C::StripDevice { strip, id: "a".into() }, &st);
    assert_eq!(opened(&out).as_deref(), Some("a"));
    // it goes: never the other, which was beside it
    m.apply(C::Devices(vec![mic("b")]), &st);
    assert!(m.vm().strips[0].pick_mic);
    // nor one another strip is saved on, though nobody saw the two together
    let mut m = load(&["a", "b"]);
    m.apply(C::Devices(vec![mic("b")]), &st);
    assert_eq!(
        m.vm().strips.iter().map(|s| s.pick_mic).collect::<Vec<_>>(),
        [true, false]
    );
    // both moved to other ports and only one is back: whose it is, nobody can tell, and neither id is lost
    let mut m = load(&["old-1", "old-2"]);
    m.apply(C::Devices(vec![mic("c")]), &st);
    let vm = m.vm();
    assert!(vm.strips.iter().all(|s| s.pick_mic), "both ask");
    let saved = st.get("inputs").unwrap();
    assert!(saved.contains("old-1") && saved.contains("old-2"), "{saved}");
    // picked for one, the other still asks
    let strip = vm.strips[0].id;
    m.apply(C::StripDevice { strip, id: "c".into() }, &st);
    assert_eq!(
        m.vm().strips.iter().map(|s| s.pick_mic).collect::<Vec<_>>(),
        [false, true]
    );
    // seen together in an earlier run (above): its twin alone at the start is still not it, nor is one on a new id
    for alone in ["b", "d"] {
        let mut m = load(&["a"]);
        m.apply(C::Devices(vec![mic(alone)]), &st);
        assert!(m.vm().strips[0].pick_mic, "{alone}");
        assert!(st.get("inputs").unwrap().contains(r#""id":"a""#));
    }
    // a scene matches as the strips do: one saved with both mics, only one of them in (#1402's review)
    let scene = json!([{ "id": "00000000-0000-4000-a000-000000000002", "name": "Two", "inputs": [
        { "id": "a", "label": name, "gain": 1.0 }, { "id": "b", "label": name, "gain": 1.0 }] }]);
    st.set("scenes", &scene.to_string());
    let mut m = load(&["b"]);
    m.apply(C::Devices(vec![mic("b")]), &st);
    m.apply(
        C::Scene(pf_core::SceneCommand::Load(
            "00000000-0000-4000-a000-000000000002".into(),
        )),
        &st,
    );
    assert_eq!(
        m.vm().strips.iter().map(|s| s.pick_mic).collect::<Vec<_>>(),
        [true, false]
    );
    assert!(st.get("inputs").unwrap().contains(r#""id":"a""#), "its own id stays");
    // two strips on one mic follow it to its new port together
    let mut m = load(&["gone", "gone"]);
    m.apply(C::Devices(vec![mic("c")]), &st);
    assert!(m.vm().strips.iter().all(|s| s.source_id.as_deref() == Some("c")));
    // alone, on a new id, never seen beside another: it came back. An open by its name runs on when the list says its id
    let mut m = load(&["gone"]);
    assert_eq!(opened(&m.apply(C::Devices(vec![mic("c")]), &st)), None);
    assert_eq!(m.vm().strips[0].source_id.as_deref(), Some("c"));
}

/// #1386's review: a failure of an open that another one replaced says nothing of the new one.
#[test]
fn a_late_open_failure_leaves_the_newer_open_alone() {
    let st = MemStorage::default();
    st.set(
        "inputs",
        &json!([{ "id": "y1", "label": "Microphone (Yeti)" }]).to_string(),
    );
    let mut m = Mixer::load(&st);
    let failed = |label: &str| C::OpenFailed {
        label: Some(label.into()),
        reason: format!("{label} isn't plugged in"),
    };
    m.apply(C::Shown, &st); // asks the Yeti
    let speakers = pf_core::AudioDevice {
        default_output: true,
        ..device("spk", 0, 2, None)
    };
    let list = C::Devices(vec![speakers]);
    let out = m.apply(list.clone(), &st);
    assert!(out.iter().any(|c| matches!(c, EngineChange::Open(o) if o.inputs == 0)));
    m.apply(failed("Microphone (Yeti)"), &st);
    let out = m.apply(list.clone(), &st);
    assert!(!out.iter().any(|c| matches!(c, EngineChange::Open(_))), "{out:?}");
    m.apply(failed(""), &st);
    let out = m.apply(list, &st);
    assert!(
        out.iter().any(|c| matches!(c, EngineChange::Open(_))),
        "its own: tried again"
    );
}

/// #1386's review: the headphones friends play on go away during a take: they move at once, the inputs wait.
#[test]
fn friends_move_to_another_output_during_a_take() {
    let st = MemStorage::default();
    st.set(
        "inputs",
        &json!([{ "id": "y1", "label": "Microphone (Yeti)" }]).to_string(),
    );
    let yeti = pf_core::AudioDevice {
        name: "Microphone (Yeti)".into(),
        ..device("y1", 2, 0, None)
    };
    let speakers = pf_core::AudioDevice {
        default_output: true,
        ..device("spk", 0, 2, None)
    };
    let mut m = Mixer::load(&st);
    m.apply(C::Shown, &st);
    let phones = device("hp", 0, 2, None);
    m.apply(C::Devices(vec![yeti.clone(), speakers.clone(), phones]), &st);
    m.apply(C::OutputDevice(Some("hp".into())), &st);
    m.sync();
    m.apply(C::Taking(true), &st);
    let out = m.apply(C::Devices(vec![yeti, speakers]), &st);
    assert_eq!(out, [EngineChange::Output(Some(("spk".into(), 0)))]);
    assert_eq!(m.apply(C::Taking(false), &st), []);
}

/// #1375's review: with every mic unplugged, friends stay on the output picked for them.
#[test]
fn friends_stay_on_their_output_with_no_mic_left() {
    let st = MemStorage::default();
    st.set(
        "inputs",
        &json!([{ "id": "y1", "label": "Microphone (Yeti)" }]).to_string(),
    );
    let speakers = pf_core::AudioDevice {
        default_output: true,
        ..device("spk", 0, 2, None)
    };
    let phones = device("hp", 0, 2, None);
    let yeti = pf_core::AudioDevice {
        name: "Microphone (Yeti)".into(),
        ..device("y1", 2, 0, None)
    };
    let mut m = Mixer::load(&st);
    m.apply(C::Shown, &st);
    m.apply(C::Devices(vec![yeti, speakers.clone(), phones.clone()]), &st);
    let out = m.apply(C::OutputDevice(Some("hp".into())), &st);
    let phones_on = EngineChange::Output(Some(("hp".into(), 0)));
    assert!(out.contains(&phones_on), "{out:?}");
    let moved = m.apply(C::Devices(vec![speakers, phones]), &st);

    assert!(!moved.iter().any(|c| matches!(c, EngineChange::Output(_))), "{moved:?}");
    let out = m.apply(C::OutputDevice(None), &st);
    assert!(
        out.contains(&EngineChange::Output(None)),
        "the system's, which runs already"
    );
}

/// Any pair, on a second device too: a strip's input there, and where friends play.
#[test]
fn a_strip_and_friends_take_any_pair_of_a_second_device() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(C::Shown, &st);
    let list = vec![
        device("2i2", 2, 2, None),
        device("18i20", 18, 20, None),
        device("hp", 0, 2, None),
    ];
    m.apply(C::Devices(list), &st);
    m.apply(C::Device("2i2".into()), &st);
    m.apply(C::AddVocal, &st);
    let vocal = m.vm().strips[1].id;
    let aux = |first, mono| EngineChange::Aux {
        slot: 0,
        source: Some(AuxSource::Device {
            id: "18i20".into(),
            first,
            mono,
        }),
    };
    let out = m.apply(
        C::StripDevice {
            strip: vocal,
            id: "18i20".into(),
        },
        &st,
    );
    assert!(out.contains(&aux(0, false)), "{out:?}");
    assert!(
        !out.iter().any(|c| matches!(c, EngineChange::Open(_))),
        "the 2i2 runs on"
    );
    let vm = m.vm();
    assert_eq!(vm.strips[1].source_id.as_deref(), Some("18i20"));
    assert_eq!(vm.strips[1].channels.len(), 9, "In 1 + 2, then In 1 to In 8");
    let out = m.apply(
        C::Channel {
            strip: vocal,
            channel: Some(5),
        },
        &st,
    );
    assert!(
        out.iter().any(|c| *c == aux(5, true)
            || matches!(
                c,
                EngineChange::Aux {
                    source: Some(AuxSource::Device {
                        first: 5,
                        mono: true,
                        ..
                    }),
                    ..
                }
            )),
        "{out:?}"
    );
    // friends there: Out 3 + 4, kept over a restart, and gone with another device
    m.apply(C::OutputDevice(Some("18i20".into())), &st);
    assert_eq!(m.vm().outputs.len(), 4);
    let out = m.apply(C::Output(2), &st);
    assert_eq!(out, [EngineChange::Output(Some(("18i20".into(), 2)))]);
    assert!(m.vm().outputs[1].picked);
    assert_eq!(st.get("monitorDeviceOutput").as_deref(), Some("2"));
    let out = m.apply(C::OutputDevice(Some("hp".into())), &st);
    assert_eq!(out, [EngineChange::Output(Some(("hp".into(), 0)))]);
    assert!(m.vm().outputs.is_empty(), "one pair: nothing to pick");
    // removing the strip lets its device go
    let out = m.apply(C::Remove(vocal), &st);
    assert!(
        out.iter().any(|c| matches!(c, EngineChange::Aux { source: None, .. })),
        "{out:?}"
    );
}

#[test]
fn into_the_call_says_how_much_later_the_song_goes() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(C::TrackDelay(1_104), &st);
    assert_eq!(m.vm().in_sync, None, "Just me");
    m.apply(C::InCall(true), &st);
    let id = m.vm().strips[0].id;
    m.apply(C::LowLatency { strip: id, on: true }, &st);
    m.apply(C::PlaysFor(PlaysFor::Call), &st);
    assert_eq!(m.vm().in_sync.as_deref(), Some("In sync (+23 ms)"));
}

#[test]
fn a_strip_preset_saved_with_looks_leaves_a_lone_mic_at_0_db() {
    use pf_core::SceneCommand as S;
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    second_mic(&mut m, &st);
    let s = StripId(0);
    m.apply(C::Fader { strip: s, db: -12.0 }, &st);
    m.apply(
        C::Scene(S::SavePreset {
            strip: s,
            name: "Quiet".into(),
            looks: true,
            at: 1,
        }),
        &st,
    );
    let id = m.vm().presets[0].id.clone();
    let other = m.vm().strips[1].id;
    m.apply(C::Remove(other), &st);
    m.apply(C::Scene(S::LoadPreset { strip: s, id }), &st);
    assert_eq!(m.vm().strips[0].fader_text, "0.0 dB");
}

#[test]
fn the_mute_button_never_changes_deafen() {
    for (muted, deafened) in [(false, false), (true, false), (false, true), (true, true)] {
        let call = pf_core::CallVm {
            muted,
            deafened,
            ..Default::default()
        };
        let pf_core::Command::SetMic { muted: m, deafened: d } = call.toggle_mute() else {
            panic!("Mute sends SetMic");
        };
        assert_eq!((m, d), (!muted, deafened));
    }
}

#[test]
fn a_strips_arm_name_outlasts_a_restart_and_a_move() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    second_mic(&mut m, &st);
    let second = m.vm().strips[1].id;
    m.apply(
        C::Name {
            strip: second,
            name: "Guitar".into(),
        },
        &st,
    );
    let arm = |m: &Mixer, name: &str| m.vm().strips.iter().find(|s| s.name == name).unwrap().arm.clone();
    let (guitar, first) = (arm(&m, "Guitar"), m.vm().strips[0].arm.clone());
    assert!(!guitar.is_empty() && guitar != first);
    m.apply(C::Move { strip: second, to: 0 }, &st);
    m.apply(C::ResetStrip(m.vm().strips[0].id), &st);
    let again = Mixer::load(&st); // a restart: the ids are counted afresh, the guitar now 0
    assert_eq!(arm(&again, "Guitar"), guitar);
}

#[test]
fn a_scene_from_before_arm_names_gives_its_strips_theirs_once() {
    let st = MemStorage::default();
    st.set(
        "scenes",
        r#"[{"id":"00000000-0000-4000-a000-000000000001","name":"Gig","at":1,"inputs":[{"id":""}]}]"#,
    );
    let mut m = Mixer::load(&st);
    let load = pf_core::SceneCommand::Load("00000000-0000-4000-a000-000000000001".into());
    scene(&mut m, &st, load.clone());
    let arm = m.vm().strips[0].arm.clone();
    let mut m = Mixer::load(&st);
    scene(&mut m, &st, load);
    assert_eq!(m.vm().strips[0].arm, arm);
}

#[test]
fn a_saved_input_without_an_arm_name_gets_one_at_once() {
    let st = MemStorage::default();
    st.set("inputs", r#"[{"id":""}]"#);
    let arm = Mixer::load(&st).vm().strips[0].arm.clone();
    assert!(!arm.is_empty());
    assert_eq!(Mixer::load(&st).vm().strips[0].arm, arm);
}

#[test]
fn a_strip_preset_never_turns_a_mic_into_a_daw_or_back() {
    use pf_core::SceneCommand as S;
    let st = MemStorage::default();
    st.set(
        "inputs",
        r#"[{"id":"mic","key":"k1"},{"id":"cable","key":"k2","music":true,"cable":true}]"#,
    );
    let mut m = Mixer::load(&st);
    for (from, onto, daw) in [(0, 1, true), (1, 0, false)] {
        let (from, onto_id) = (m.vm().strips[from].id, m.vm().strips[onto].id);
        let name = format!("from {onto}");
        let cmd = S::SavePreset {
            strip: from,
            name: name.clone(),
            looks: false,
            at: 1,
        };
        m.apply(C::Scene(cmd), &st);
        let id = m.vm().presets.iter().find(|p| p.name == name).unwrap().id.clone();
        m.apply(C::Scene(S::LoadPreset { strip: onto_id, id }), &st);
        assert_eq!(m.vm().strips[onto].daw, daw);
    }
}

/// #1393's review: during a take friends' output moves only when the one in use is gone, not when the system's default
/// changes or one comes back; that waits for the take's end. Another can't be picked (the chips are off).
#[test]
fn friends_output_stays_during_a_take_while_its_device_is_there() {
    let st = MemStorage::default();
    st.set(
        "inputs",
        &json!([{ "id": "y1", "label": "Microphone (Yeti)" }]).to_string(),
    );
    let list = |outs: &[&str]| {
        let yeti = pf_core::AudioDevice {
            name: "Microphone (Yeti)".into(),
            ..device("y1", 2, 0, None)
        };
        // the first is the system's default
        let outs = outs.iter().enumerate().map(|(i, id)| pf_core::AudioDevice {
            default_output: i == 0,
            ..device(id, 0, 2, None)
        });
        C::Devices(std::iter::once(yeti).chain(outs).collect())
    };
    let to = |id: &str| [EngineChange::Output(Some((id.into(), 0)))];
    let mut m = Mixer::load(&st);
    m.apply(C::Shown, &st);
    m.apply(list(&["spk"]), &st);
    m.sync();
    m.apply(C::Taking(true), &st);
    assert_eq!(m.apply(list(&["hp", "spk"]), &st), [], "headphones plugged in");
    assert_eq!(m.apply(C::OutputDevice(Some("tv".into())), &st), []);
    assert_eq!(m.apply(list(&["hp", "spk", "tv"]), &st), []);
    assert_eq!(m.apply(list(&["hp"]), &st), to("hp"), "the one in use is gone");
    assert_eq!(m.apply(list(&["spk", "hp"]), &st), [], "back: not again");
    m.apply(C::Taking(true), &st);
    assert_eq!(m.apply(C::Taking(false), &st), to("spk"), "the take is over");
    assert_eq!(m.apply(list(&["spk", "tv"]), &st), []);
    assert_eq!(
        m.apply(C::OutputDevice(Some("tv".into())), &st),
        to("tv"),
        "the one picked"
    );
}

/// #1393's review: the list comes while an open by name alone is on its way, and names two mics alike: that open fails,
/// so the one meant is opened by its id, and the first one's failure says nothing of it.
#[test]
fn of_two_mics_alike_the_one_meant_opens_when_the_list_comes_before_the_failure() {
    let st = MemStorage::default();
    let name = "USB Audio Device";
    st.set("inputs", &json!([{ "id": "b", "label": name }]).to_string());
    let mic = |id: &str| pf_core::AudioDevice {
        name: name.into(),
        ..device(id, 2, 2, None)
    };
    let failed = |asked: &str| C::OpenFailed {
        label: Some(asked.into()),
        reason: "isn't plugged in".into(),
    };
    let list = C::Devices(vec![mic("a"), mic("b")]);
    let opened = |out: &[EngineChange]| {
        out.iter().find_map(|c| match c {
            EngineChange::Open(o) => Some(o.id.clone()),
            _ => None,
        })
    };
    let mut m = Mixer::load(&st);
    assert_eq!(opened(&m.apply(C::Shown, &st)).as_deref(), Some(""), "by its name");
    assert_eq!(opened(&m.apply(list.clone(), &st)).as_deref(), Some("b"));
    m.apply(failed(name), &st);
    assert_eq!(opened(&m.apply(list.clone(), &st)), None, "still opening");
    m.apply(failed("b"), &st);
    assert_eq!(
        opened(&m.apply(list, &st)).as_deref(),
        Some("b"),
        "its own: tried again"
    );
    // one alone, opened by its name before the list said its id: a failure by that name is its own
    let mut m = Mixer::load(&st);
    m.apply(C::Shown, &st);
    let alone = C::Devices(vec![mic("b")]);
    assert_eq!(opened(&m.apply(alone.clone(), &st)), None);
    m.apply(failed(name), &st);
    assert_eq!(opened(&m.apply(alone, &st)).as_deref(), Some("b"));
}

#[test]
fn a_strips_device_is_not_changed_during_a_take() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(C::Devices(vec![device("a", 2, 2, None), device("b", 2, 2, None)]), &st);
    let strip = m.vm().strips[0].id;
    m.apply(C::StripDevice { strip, id: "a".into() }, &st);
    m.apply(C::Taking(true), &st);
    assert_eq!(m.apply(C::StripDevice { strip, id: "b".into() }, &st), []);
    assert_eq!(m.vm().strips[0].source_id.as_deref(), Some("a"));
    m.apply(C::Taking(false), &st);
    m.apply(C::StripDevice { strip, id: "b".into() }, &st);
    assert_eq!(m.vm().strips[0].source_id.as_deref(), Some("b"));
}

#[test]
fn nothing_changes_what_is_recorded_during_a_take() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(C::Devices(vec![device("a", 2, 2, None), device("b", 2, 2, None)]), &st);
    m.apply(C::Shown, &st);
    let first = m.vm().strips[0].id;
    m.apply(
        C::AddInput {
            id: String::new(),
            label: String::new(),
            low_latency: false,
        },
        &st,
    );
    let second = m.vm().strips[1].id;
    m.apply(C::Taking(true), &st);
    let before = m.vm().strips;
    for cmd in [
        C::Channel {
            strip: first,
            channel: Some(1),
        },
        C::LowLatency { strip: first, on: true },
        C::Device("b".into()),
        C::StripDevice {
            strip: first,
            id: "b".into(),
        },
        C::Buffer(64),
        C::Measure,
        C::Remove(second),
        C::Move { strip: second, to: 0 },
        C::AddInput {
            id: String::new(),
            label: String::new(),
            low_latency: true,
        },
        C::AddVocal,
        C::AddDaw,
        C::AddApp("Player".into()),
    ] {
        assert_eq!(m.apply(cmd.clone(), &st), [], "{cmd:?}");
        assert_eq!(m.vm().strips, before, "{cmd:?}");
    }
    // the engine's own buffer step waits too, whatever asks for the device meanwhile
    let opens = |out: &[EngineChange]| out.iter().filter(|c| matches!(c, EngineChange::Open(_))).count();
    assert_eq!(opens(&m.apply(C::Dropouts, &st)), 0);
    assert_eq!(opens(&m.apply(C::InCall(true), &st)), 0);
    assert_eq!(opens(&m.apply(C::Taking(false), &st)), 1);
}

#[test]
fn a_daw_strip_stays_on_a_cable_when_another_cable_is_picked_on_it() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    let cables = vec![
        device("mic", 2, 2, None),
        device("CABLE Output (VB-Audio Virtual Cable)", 2, 0, None),
        device("BlackHole 16ch", 2, 0, None),
    ];
    m.apply(C::Devices(cables), &st);
    m.apply(C::AddDaw, &st);
    let daw = m.vm().strips[1].id;
    assert!(m.vm().strips[1].cable);
    m.apply(
        C::StripDevice {
            strip: daw,
            id: "BlackHole 16ch".into(),
        },
        &st,
    );
    let v = &m.vm().strips[1];
    assert_eq!((v.cable, v.source.as_str()), (true, "BlackHole 16ch"));
    // and off a cable it is on the device again
    m.apply(
        C::StripDevice {
            strip: daw,
            id: "mic".into(),
        },
        &st,
    );
    assert!(!m.vm().strips[1].cable);
}

#[test]
fn an_output_chip_never_moves_the_output_pair_you_hear_on() {
    let st = MemStorage::default();
    st.set("inputs", &json!([{ "id": "own" }]).to_string());
    let mut m = Mixer::load(&st);
    m.apply(
        C::Devices(vec![
            device("own", 2, 2, None),
            device("big", 2, 8, None),
            device("other", 0, 2, None),
        ]),
        &st,
    );
    m.apply(C::Shown, &st);
    m.apply(C::OutputDevice(Some("big".into())), &st);
    m.apply(C::Output(2), &st);
    let pair = |m: &Mixer| m.vm().outputs.iter().find(|o| o.picked).and_then(|o| o.channel);
    assert_eq!(pair(&m), Some(2));
    // the chip already picked
    m.apply(C::OutputDevice(Some("big".into())), &st);
    assert_eq!(pair(&m), Some(2));
    // another one, during a take
    m.apply(C::Taking(true), &st);
    m.apply(C::OutputDevice(Some("other".into())), &st);
    assert_eq!(pair(&m), Some(2));
}

#[test]
fn racks_saved_to_the_account_start_another_computer_and_keep_what_it_lacks() {
    use pf_core::SceneCommand as S;
    let scene = |m: &mut Mixer, c, st: &MemStorage| m.apply(C::Scene(c), st);
    let a = MemStorage::default();
    let mut m = Mixer::load(&a);
    let fuzz = fx("VST3-fuzz", "Fuzz", "Acme");
    let amp = fx("VST3-amp", "Big Amp", "Acme");
    m.apply(C::Plugins(vec![fuzz.clone(), amp]), &a);
    for (slot, uid, size) in [(0, "VST3-fuzz", 1_000), (1, "VST3-amp", 100_000)] {
        m.apply(
            C::Place {
                at: at(0, slot),
                uid: Some(uid.into()),
            },
            &a,
        );
        m.apply(
            C::SlotState {
                id: 0,
                slot,
                uid: uid.into(),
                state: "x".repeat(size),
            },
            &a,
        );
    }
    scene(&mut m, S::SaveRacks, &a);
    assert_eq!(a.get("racks"), None, "not offered: nothing is kept");
    assert_eq!(m.vm().account_racks, None);

    a.set("racksOffered", "1");
    scene(&mut m, S::Look, &a);
    assert_eq!(m.vm().account_racks.unwrap().from, None);
    scene(&mut m, S::SaveRacks, &a);
    let saved = a.get("racks").unwrap();
    assert!(saved.len() <= 96 * 1024);
    let status = m.vm().scene_status.unwrap();
    assert!(
        status.contains("Too large to save") && status.ends_with(": Big Amp"),
        "{status}"
    );

    // the other computer has no plug-ins at all
    let b = MemStorage::default();
    b.set("racks", &saved);
    b.set("racksOffered", "1");
    let mut other = Mixer::load(&b);
    other.apply(C::Plugins(vec![]), &b);
    let before = b.get("inputs");
    assert!(other.vm().account_racks.unwrap().from.is_some());
    assert_eq!(b.get("inputs"), before, "nothing changes until asked");
    scene(&mut other, S::LoadRacks, &b);
    let strip = &other.vm().strips[0];
    assert_eq!(strip.slots[0].name.as_deref(), Some("Fuzz"));
    assert_eq!(strip.slots[1].name.as_deref(), Some("Big Amp"));
    let status = other.vm().scene_status.unwrap();
    assert!(status.starts_with("Loaded the racks from your "), "{status}");
    assert!(!status.contains("on the computer that saved it"), "{status}");
    let key = b.keys().into_iter().find(|k| k.starts_with("rack:")).unwrap();
    let rack: serde_json::Value = serde_json::from_str(&b.get(&key).unwrap()).unwrap();
    assert_eq!(
        rack["slots"][0]["state"],
        json!("x".repeat(1_000)),
        "kept for when it's installed"
    );
    assert_eq!(rack["slots"][1].get("state"), None);
}

#[test]
fn the_device_already_heard_keeps_its_pair_when_picked_and_its_pair_waits_for_a_take() {
    let st = MemStorage::default();
    st.set("inputs", &json!([{ "id": "mic" }]).to_string());
    let mut m = Mixer::load(&st);
    // a mic with no output of its own: friends play on the system's default
    let big = pf_core::AudioDevice {
        default_output: true,
        ..device("big", 0, 8, None)
    };
    m.apply(C::Devices(vec![device("mic", 2, 0, None), big]), &st);
    m.apply(C::Shown, &st);
    let pair = |m: &Mixer| m.vm().outputs.iter().find(|o| o.picked).and_then(|o| o.channel);
    m.apply(C::Output(2), &st);
    assert_eq!(pair(&m), Some(2));
    m.apply(C::OutputDevice(Some("big".into())), &st);
    assert_eq!(pair(&m), Some(2), "the default standing in, now picked");
    m.apply(C::Taking(true), &st);
    m.apply(C::Output(4), &st);
    assert_eq!(pair(&m), Some(2), "another device's stream would restart");
}

#[test]
fn racks_from_the_account_are_cleaned_as_a_scene_is() {
    use pf_core::SceneCommand as S;
    let st = MemStorage::default();
    st.set("racksOffered", "1");
    let slot = |uid: &str| json!({"slots": [{"uid": uid}]});
    st.set(
        "racks",
        &json!({
            "from": "PC",
            "inputs": [
                {"id": "a", "type": "guitar", "key": "k1", "gain": 99.0},
                7,
                {"id": "b", "type": "guitar", "key": "k2"}
            ],
            "racks": {"k1": slot("VST3-one"), "k2": slot("VST3-two")}
        })
        .to_string(),
    );
    let mut m = Mixer::load(&st);
    m.apply(C::Scene(S::LoadRacks), &st);
    let vm = m.vm();
    let uids: Vec<_> = vm.strips.iter().map(|s| s.slots[0].uid.clone().unwrap()).collect();
    assert_eq!(uids, ["VST3-one", "VST3-two"], "each rack on its own strip");
    let inputs: serde_json::Value = serde_json::from_str(&st.get("inputs").unwrap()).unwrap();
    assert_eq!(inputs[0]["gain"], json!(8.0), "within the fader's range");
}

#[test]
fn a_default_mic_can_pick_its_output_and_an_unplugged_pick_says_where_you_hear_instead() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    let out = |id: &str, default| pf_core::AudioDevice {
        default_output: default,
        ..device(id, 0, 2, None)
    };
    let (speakers, desk) = (out("speakers", true), out("desk", false));
    m.apply(C::Devices(vec![speakers.clone(), desk.clone()]), &st);
    let shown = |m: &Mixer| {
        let vm = m.vm();
        let lit = vm.output_devices.iter().find(|d| d.picked).map(|d| d.name.clone());
        (vm.output_devices.len(), lit, vm.output_problem)
    };
    let (count, lit, _) = shown(&m);
    assert_eq!((count, lit.as_deref()), (2, Some("speakers")));
    assert!(
        m.vm()
            .output_devices
            .iter()
            .any(|d| d.detail.ends_with("system default"))
    );
    m.apply(C::OutputDevice(Some("desk".into())), &st);
    assert_eq!(shown(&m).1.as_deref(), Some("desk"));
    // unplugged, in this run and the next
    m.apply(C::Devices(vec![speakers.clone()]), &st);
    let why = Some("desk is unplugged: you hear on speakers until it's back".to_owned());
    assert_eq!(shown(&m), (1, Some("speakers".into()), why.clone()));
    let mut again = Mixer::load(&st);
    again.apply(C::Devices(vec![speakers, desk.clone()]), &st);
    assert_eq!(shown(&again).2, None);
    again.apply(C::Devices(vec![out("speakers", true)]), &st);
    assert_eq!(shown(&again).2, why);
}

/// What a sync puts in the store while the mixer runs (#1426): the next save adds to it, and Look shows it.
#[test]
fn a_synced_scene_shows_and_survives_the_next_save_and_loads_without_its_racks() {
    use pf_core::SceneCommand as S;
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    let theirs = "11111111-1111-4111-8111-111111111111";
    st.set(
        "scenes",
        &json!([{"id": theirs, "name": "From the PC", "at": 1,
                 "inputs": [{"id": "x", "type": "guitar", "key": "pc1"}]}])
        .to_string(),
    );
    m.apply(
        C::Scene(S::Save {
            name: "Here".into(),
            at: 2,
        }),
        &st,
    );
    let names: Vec<_> = m.vm().scenes.iter().map(|s| s.name.clone()).collect();
    assert_eq!(names, ["From the PC", "Here"]);
    // its plug-in settings never left the other computer: it loads, and says so
    m.apply(C::Scene(S::Load(theirs.into())), &st);
    let status = m.vm().scene_status.unwrap();
    assert!(status.contains("on the computer that saved it"), "{status}");
    assert_eq!(m.vm().strips.len(), 1);
    assert!(st.get("scenes").unwrap().contains("Here"), "loading removes no scene");
    st.set("scenes:more", &st.get("scenes").unwrap());
    m.apply(C::Scene(S::Look), &st);
    let status = m.vm().scene_status.unwrap();
    assert!(status.starts_with("2 more saved scenes"), "{status}");
}

#[test]
fn a_fresh_strip_lights_the_output_of_what_the_engine_opened() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    let both = |id: &str, default| pf_core::AudioDevice {
        default_output: default,
        ..device(id, 2, 2, None)
    };
    m.apply(C::Devices(vec![both("speakers", true), both("interface", false)]), &st);
    m.apply(C::Shown, &st);
    let lit = |m: &Mixer| m.vm().output_devices.into_iter().find(|d| d.picked).map(|d| d.name);
    assert_eq!(
        lit(&m).as_deref(),
        Some("speakers"),
        "not open yet: the system's default"
    );
    m.apply(
        C::Picked {
            device: "interface".into(),
            path: "Core Audio".into(),
            refused: None,
            driver: None,
        },
        &st,
    );
    assert_eq!(lit(&m).as_deref(), Some("interface"));
    let speakers = m
        .vm()
        .output_devices
        .into_iter()
        .find(|d| d.name == "speakers")
        .unwrap();
    assert_eq!(speakers.id, "speakers", "its id, not the strips' own");
    m.apply(C::OutputDevice(Some(speakers.id)), &st);
    assert_eq!(lit(&m).as_deref(), Some("speakers"));
    // a menu left open over an unplug
    m.apply(C::OutputDevice(Some("gone".into())), &st);
    assert_eq!(st.get("monitorDevice").as_deref(), Some("speakers"));
    assert_eq!(st.get("monitorDeviceName").as_deref(), Some("speakers"));
}

#[test]
fn a_fresh_strip_on_a_mic_with_no_outputs_plays_friends_on_the_default_output() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    let speakers = pf_core::AudioDevice {
        default_output: true,
        ..device("speakers", 0, 2, None)
    };
    m.apply(C::Devices(vec![device("built-in mic", 1, 0, None), speakers]), &st);
    m.apply(C::Shown, &st);
    let changes = m.apply(
        C::Picked {
            device: "built-in mic".into(),
            path: "Core Audio".into(),
            refused: None,
            driver: None,
        },
        &st,
    );
    let lit = m.vm().output_devices.into_iter().find(|d| d.picked).map(|d| d.name);
    assert_eq!(lit.as_deref(), Some("speakers"));
    assert!(
        format!("{changes:?}").contains("Output(Some((\"speakers\""),
        "{changes:?}"
    );
}

#[test]
fn alone_in_a_channel_is_in_it_but_has_no_one_to_play_for() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(C::InChannel(Some(false)), &st);
    m.apply(C::InCall(true), &st); // a cue plays: the same hold as a call's
    assert!(m.vm().in_channel && !m.vm().can_play_all);
    m.apply(C::InChannel(Some(true)), &st);
    assert!(m.vm().can_play_all);
}

#[test]
fn saved_is_said_only_once_the_account_says_so() {
    use pf_core::SceneCommand as S;
    let st = MemStorage::default();
    st.set("racksOffered", "1");
    let mut m = Mixer::load(&st);
    let status = |m: &Mixer| m.vm().scene_status.unwrap();
    m.apply(C::Scene(S::Open), &st);
    assert_eq!(
        st.get("racksPull"),
        Some("1".into()),
        "the panel asks what the account holds"
    );
    let checking = |m: &Mixer| m.vm().account_racks.unwrap().checking;
    // until the account has answered, a save could replace racks not seen yet without asking
    m.apply(C::Scene(S::SaveRacks), &st);
    assert!(checking(&m) && st.get("racks").is_none(), "held");
    st.remove("racksPull"); // answered, or failed: offline still saves
    m.apply(C::Scene(S::Look), &st);
    assert!(!checking(&m));
    m.apply(C::Scene(S::SaveRacks), &st);
    assert!(status(&m).starts_with("Saving your racks"), "{}", status(&m));
    st.set("racksSaving", "No connection.");
    m.apply(C::Scene(S::Look), &st);
    assert!(
        status(&m).contains("aren't saved yet. No connection."),
        "{}",
        status(&m)
    );
    st.set("racksSaving", "saved");
    m.apply(C::Scene(S::Look), &st);
    assert_eq!(status(&m), "Saved your racks to your account");
}

/// #1396: a strip with no device named opens two inputs, so an interface's In 3 to In 8 were offered and silent.
#[test]
fn a_fresh_strip_picking_in_3_opens_its_device_with_every_input() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(
        C::Devices(vec![device("other", 2, 2, None), device("18i20", 8, 8, None)]),
        &st,
    );
    m.apply(C::Shown, &st);
    // a second fresh strip: the pick on it must open the device too, though the first one leads
    m.apply(
        C::AddInput {
            id: String::new(),
            label: String::new(),
            low_latency: false,
        },
        &st,
    );
    m.apply(
        C::Picked {
            device: "18i20".into(),
            path: "Core Audio".into(),
            refused: None,
            driver: None,
        },
        &st,
    );
    let strip = m.vm().strips[1].id;
    let pick = |c| C::Channel {
        strip,
        channel: Some(c),
    };
    let opens = |out: Vec<EngineChange>| {
        out.into_iter().find_map(|c| match c {
            EngineChange::Open(o) => Some((o.id, o.inputs, o.outputs)),
            _ => None,
        })
    };
    assert_eq!(opens(m.apply(pick(1), &st)), None, "In 2 is open already");
    m.apply(C::Taking(true), &st);
    assert_eq!(m.apply(pick(2), &st), [], "not during a take");
    m.apply(C::Taking(false), &st);
    assert_eq!(opens(m.apply(pick(2), &st)), Some(("18i20".into(), 8, 8)));
    assert_eq!(m.vm().strips[1].source_id.as_deref(), Some("18i20"), "saved on it");
    assert_eq!(opens(m.apply(pick(7), &st)), None, "all open now");
}

/// What the engine says once an ASIO driver runs: no device list has it.
fn driver_opened(name: &str, inputs: u16, outputs: u16) -> C {
    C::Picked {
        device: name.into(),
        path: "ASIO".into(),
        refused: None,
        driver: Some((inputs, outputs)),
    }
}

/// Windows as it lists a mic and two outputs, each one way only; the speakers are the system's default.
fn windows_lists() -> C {
    let out = |id: &str, default_output| pf_core::AudioDevice {
        default_output,
        ..device(id, 0, 2, None)
    };
    C::Devices(vec![
        device("mic", 2, 0, None),
        out("speakers", true),
        out("headset", false),
    ])
}

fn opened(out: &[EngineChange]) -> Option<(String, String, u16, u16)> {
    out.iter().rev().find_map(|c| match c {
        EngineChange::Open(o) => Some((o.id.clone(), o.label.clone(), o.inputs, o.outputs)),
        _ => None,
    })
}

fn lit_output(m: &Mixer) -> Option<String> {
    m.vm().output_devices.into_iter().find(|d| d.picked).map(|d| d.name)
}

#[test]
fn a_fresh_strip_on_an_asio_driver_lights_it_and_can_leave_it_for_the_default_output() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(windows_lists(), &st);
    m.apply(C::Shown, &st);
    m.apply(driver_opened("Made Up ASIO", 8, 4), &st);
    assert_eq!(lit_output(&m).as_deref(), Some("Made Up ASIO"));
    let vm = m.vm();
    assert_eq!(vm.strips[0].source, "Made Up ASIO", "the strip says what it runs on");
    let names: Vec<_> = vm
        .output_devices
        .iter()
        .map(|d| (d.name.as_str(), d.id.as_str()))
        .collect();
    assert_eq!(
        names,
        [("Made Up ASIO", ""), ("speakers", "speakers"), ("headset", "headset")],
        "the strips' own first, the system's default by its id"
    );
    assert_eq!(
        vm.devices.iter().find(|d| d.picked).map(|d| d.name.as_str()),
        Some("Made Up ASIO")
    );
    let out = m.apply(C::OutputDevice(Some("speakers".into())), &st);
    assert!(
        out.contains(&EngineChange::Output(Some(("speakers".into(), 0)))),
        "{out:?}"
    );
    assert_eq!(lit_output(&m).as_deref(), Some("speakers"));
    let out = m.apply(C::OutputDevice(None), &st);
    assert!(out.contains(&EngineChange::Output(None)), "{out:?}");
    assert_eq!(lit_output(&m).as_deref(), Some("Made Up ASIO"));
}

#[test]
fn a_driver_without_an_output_pair_plays_friends_on_the_default_output() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(windows_lists(), &st);
    m.apply(C::Shown, &st);
    let out = m.apply(driver_opened("Made Up ASIO", 2, 0), &st);
    assert!(
        out.contains(&EngineChange::Output(Some(("speakers".into(), 0)))),
        "{out:?}"
    );
    assert_eq!(lit_output(&m).as_deref(), Some("speakers"));
}

#[test]
fn a_strip_that_picks_in_3_of_a_driver_opens_that_driver_again_after_a_restart() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(windows_lists(), &st);
    m.apply(C::Shown, &st);
    m.apply(driver_opened("Made Up ASIO", 18, 4), &st);
    let strip = m.vm().strips[0].id;
    assert_eq!(m.vm().strips[0].channels.len(), 9, "In 1 + 2 and In 1 to In 8");
    let want = Some(("asio:Made Up ASIO".into(), "Made Up ASIO".into(), 8, 4));
    let out = m.apply(
        C::Channel {
            strip,
            channel: Some(2),
        },
        &st,
    );
    assert_eq!(opened(&out), want);
    assert_eq!(strips(&out)[0].input, EngineInput::Mono(2));
    // a restart: asked by its id, with every input at once, so the list and the open change nothing more
    let mut m = Mixer::load(&st);
    assert_eq!(opened(&m.apply(C::Shown, &st)), want);
    assert_eq!(opened(&m.apply(windows_lists(), &st)), None);
    assert_eq!(opened(&m.apply(driver_opened("Made Up ASIO", 18, 4), &st)), None);
    let vm = m.vm();
    assert!(!vm.strips[0].unplugged && vm.strips[0].channels[3].picked);
    assert_eq!(lit_output(&m).as_deref(), Some("Made Up ASIO"));
}

#[test]
fn a_saved_driver_that_is_gone_says_so_and_is_tried_again_at_the_next_list() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(windows_lists(), &st);
    m.apply(C::Shown, &st);
    m.apply(driver_opened("Made Up ASIO", 8, 2), &st);
    let strip = m.vm().strips[0].id;
    m.apply(
        C::Channel {
            strip,
            channel: Some(2),
        },
        &st,
    );
    let mut m = Mixer::load(&st);
    m.apply(C::Shown, &st);
    let gone = C::OpenFailed {
        label: Some("asio:Made Up ASIO".into()),
        reason: "Made Up ASIO isn't plugged in".into(),
    };
    // before the list too: it never asks for the same one in a loop
    let out = m.apply(gone.clone(), &st);
    assert_eq!(
        opened(&out),
        Some((String::new(), String::new(), 0, 2)),
        "friends are still heard, on the system's output"
    );
    assert_eq!(strips(&out)[0].input, EngineInput::Aux(4), "silent, never another mic");
    let vm = m.vm();
    assert!(vm.strips[0].unplugged);
    assert_eq!(vm.strips[0].note.as_deref(), Some("Made Up ASIO isn't plugged in"));
    let out = m.apply(C::Buffer(256), &st);
    assert_eq!(
        opened(&out).unwrap().0,
        "asio:Made Up ASIO",
        "another buffer size tries it again"
    );
    m.apply(gone, &st);
    let out = m.apply(windows_lists(), &st);
    assert_eq!(opened(&out).unwrap().0, "asio:Made Up ASIO", "a list tries it again");
    m.apply(driver_opened("Made Up ASIO", 8, 2), &st);
    assert!(!m.vm().strips[0].unplugged && m.vm().strips[0].note.is_none());
}

#[test]
fn a_strip_moved_to_a_driver_leads_and_the_others_play_beside_it() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(windows_lists(), &st);
    m.apply(C::Shown, &st);
    m.apply(driver_opened("Made Up ASIO", 8, 2), &st);
    m.apply(
        C::AddInput {
            id: "mic".into(),
            label: "mic".into(),
            low_latency: true,
        },
        &st,
    );
    let strip = m.vm().strips[0].id;
    let out = m.apply(
        C::StripDevice {
            strip,
            id: "asio:Made Up ASIO".into(),
        },
        &st,
    );
    assert_eq!(
        opened(&out).unwrap().0,
        "asio:Made Up ASIO",
        "a driver can't play beside another device"
    );
    assert!(
        out.iter()
            .any(|c| matches!(c, EngineChange::Aux { source: Some(AuxSource::Device { id, .. }), .. } if id == "mic")),
        "{out:?}"
    );
}

#[test]
fn with_no_default_output_known_every_output_is_still_listed() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    let list = vec![device("speakers", 0, 2, None), device("headset", 0, 2, None)];
    m.apply(C::Devices(list), &st);
    let ids: Vec<_> = m.vm().output_devices.into_iter().map(|d| (d.id, d.picked)).collect();
    assert_eq!(ids, [("speakers".into(), false), ("headset".into(), false)]);
    m.apply(C::OutputDevice(Some("headset".into())), &st);
    assert_eq!(lit_output(&m).as_deref(), Some("headset"));
}

/// #1431: a USB output in another port comes back under another id.
#[test]
fn a_picked_output_is_found_again_by_its_name_but_never_taken_for_one_alike() {
    let out = |id: &str, name: &str| pf_core::AudioDevice {
        name: name.into(),
        ..device(id, 0, 2, None)
    };
    let speakers = || pf_core::AudioDevice {
        default_output: true,
        ..out("speakers", "speakers")
    };
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(C::Devices(vec![speakers(), out("port1", "USB DAC")]), &st);
    m.apply(C::OutputDevice(Some("port1".into())), &st);
    let changes = m.apply(C::Devices(vec![speakers(), out("port2", "USB DAC")]), &st);
    assert!(
        changes.contains(&EngineChange::Output(Some(("port2".into(), 0)))),
        "{changes:?}"
    );
    assert_eq!(lit_output(&m).as_deref(), Some("USB DAC"));
    assert!(m.vm().output_problem.is_none());
    assert_eq!(
        st.get("monitorDevice").as_deref(),
        Some("port2"),
        "kept under its new id"
    );
    // two alike: which one it was can't be told
    m.apply(
        C::Devices(vec![speakers(), out("port3", "USB DAC"), out("port4", "USB DAC")]),
        &st,
    );
    assert_eq!(lit_output(&m).as_deref(), Some("speakers"));
    assert!(m.vm().output_problem.unwrap().starts_with("USB DAC is unplugged"));
    // the picked one of two alike unplugged: the other isn't it, nor after a restart
    m.apply(
        C::Devices(vec![speakers(), out("port2", "USB DAC"), out("port3", "USB DAC")]),
        &st,
    );
    assert_eq!(lit_output(&m).as_deref(), Some("USB DAC"));
    m = Mixer::load(&st);
    m.apply(C::Devices(vec![speakers(), out("port3", "USB DAC")]), &st);
    assert_eq!(lit_output(&m).as_deref(), Some("speakers"));
    assert_eq!(st.get("monitorDevice").as_deref(), Some("port2"));
}

/// Before the list arrives (launch), a saved Windows input or ASIO driver is asked for by its id, so the engine
/// can't take another device that only its name matches. An id of today's app isn't one: the name finds it.
#[test]
fn a_saved_choice_is_asked_for_by_its_id_before_the_devices_are_listed() {
    let endpoint = "{0.0.1.00000000}.{made-up}";
    for (saved, asked) in [
        (endpoint, endpoint),
        ("asio:Northwind USB ASIO", "asio:Northwind USB ASIO"),
        ("3f9a0c-browser-id", ""),
    ] {
        let st = MemStorage::default();
        let mut m = Mixer::load(&st);
        let add = C::AddInput {
            id: saved.into(),
            label: "Analogue 3 + 4 (Northwind USB Audio)".into(),
            low_latency: true,
        };
        m.apply(add, &st);
        let out = m.apply(C::Shown, &st);
        assert!(
            out.iter().any(|c| matches!(c, EngineChange::Open(o) if o.id == asked)),
            "{saved}: {out:?}"
        );
    }
}

#[test]
fn a_track_groups_rack_takes_its_members_and_its_strip_first_and_comes_back_after_an_undo() {
    use pf_core::JamRoute::{Bus, Into, Own};
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    m.apply(C::Plugins(vec![fx("VST3-fuzz", "Fuzz", "Acme")]), &st);
    let rack = |track: &str, keep, route| pf_core::JamRack {
        track: track.into(),
        name: String::new(),
        gain_db: 0.0,
        pan: 0.0,
        keep,
        route,
        instrument: None,
        unplaced: false,
    };
    let jam = |tracks| C::JamRacks {
        song: "s1".into(),
        tracks,
    };
    let inputs = |out: &[EngineChange]| strips(out).iter().skip(1).map(|s| s.input).collect::<Vec<_>>();
    let member = || rack("1", true, Into("group9".into()));
    let other = || rack("2", true, Own);
    // a group with no saved insert has no strip: its members are as any track
    let plain = m.apply(jam(vec![member(), other(), rack("group9", false, Bus)]), &st);
    assert_eq!(inputs(&plain), [EngineInput::Jam(0), EngineInput::Jam(1)]);
    // an insert being added to it: its strip goes first, and the member goes into it
    let adding = vec![member(), other(), rack("group9", true, Bus)];
    let out = m.apply(jam(adding), &st);
    let grouped = [EngineInput::Bus(0), EngineInput::JamInto(1, 0), EngineInput::Jam(2)];
    assert_eq!(inputs(&out), grouped);
    let bus = m.vm().jam[0].id;
    m.apply(
        C::Place {
            at: SlotAt { strip: bus, slot: 0 },
            uid: Some("VST3-fuzz".into()),
        },
        &st,
    );
    assert!(st.get("rack:jam-s1-group9").is_some_and(|t| t.contains("VST3-fuzz")));
    // a member's instrument, dragged onto the group's rack, stays on its track: it would replace the group's sound
    let synth = Plugin {
        instrument: true,
        ..fx("VST3-synth", "Glass", "Acme")
    };
    m.apply(C::Plugins(vec![fx("VST3-fuzz", "Fuzz", "Acme"), synth]), &st);
    let mut keys = member();
    keys.instrument = Some("VST3-synth".into());
    m.apply(jam(vec![keys, other(), rack("group9", true, Bus)]), &st);
    let from = SlotAt {
        strip: m.vm().jam[1].id,
        slot: 0,
    };
    let to = SlotAt { strip: bus, slot: 1 };
    for copy in [false, true] {
        assert_eq!(m.apply(C::MoveInsert { from, to, copy }, &st), []);
    }
    m.apply(jam(vec![member(), other(), rack("group9", true, Bus)]), &st);
    // the group is deleted: its rack stops running, as a deleted track's does
    let gone = m.apply(jam(vec![rack("1", true, Own), other()]), &st);
    assert_eq!(inputs(&gone), [EngineInput::Jam(0), EngineInput::Jam(1)]);
    // an undo brings the group back under its number, and the rack with it
    let back = m.apply(jam(vec![member(), other(), rack("group9", false, Bus)]), &st);
    assert_eq!(inputs(&back), grouped);
    assert_eq!(strips(&back)[1].slots[0].as_ref().unwrap().uid, "VST3-fuzz");
    // a full mixer: the group's rack stays, the last track's is left out and named
    let mut many: Vec<_> = (10..25).map(|i| rack(&i.to_string(), true, Own)).collect();
    many.push(rack("group9", false, Bus));
    m.apply(jam(many), &st);
    assert_eq!(m.vm().jam[0].track, "group9");
    assert_eq!(m.vm().jam_over, ["24"]);
}

#[test]
fn a_jam_tracks_instrument_sits_first_keeps_its_state_and_goes_with_the_tracks_sound() {
    let st = MemStorage::default();
    let mut m = Mixer::load(&st);
    let synth = |uid: &str| Plugin {
        instrument: true,
        ..fx(uid, "Glass", "Acme")
    };
    m.apply(
        C::Plugins(vec![fx("VST3-fuzz", "Fuzz", "Acme"), synth("VST3-a"), synth("VST3-b")]),
        &st,
    );
    let jam = |uid: Option<&str>, keep| C::JamRacks {
        song: "s1".into(),
        tracks: vec![pf_core::JamRack {
            track: "1".into(),
            name: String::new(),
            gain_db: 0.0,
            pan: 0.0,
            keep,
            route: pf_core::JamRoute::Own,
            instrument: uid.map(Into::into),
            unplaced: false,
        }],
    };
    let uids =
        |m: &Mixer| -> Vec<Option<String>> { m.vm().jam[0].slots.iter().take(3).map(|s| s.uid.clone()).collect() };
    let some = |s: &str| Some(s.to_owned());
    // an effect there first moves down for it
    m.apply(jam(None, true), &st);
    let strip = m.vm().jam[0].id;
    let at = |slot| SlotAt { strip, slot };
    let fuzz = Some("VST3-fuzz".to_owned());
    m.apply(
        C::Place {
            at: at(0),
            uid: fuzz.clone(),
        },
        &st,
    );
    let out = m.apply(jam(Some("VST3-a"), false), &st);
    assert_eq!(strips(&out)[1].slots[0].as_ref().unwrap().uid, "VST3-a");
    assert_eq!(uids(&m), [some("VST3-a"), some("VST3-fuzz"), None]);
    assert!(m.vm().jam[0].instrument);
    // nothing else takes its place, and it goes nowhere
    let moved = |from, to| C::MoveInsert {
        from: at(from),
        to: at(to),
        copy: false,
    };
    for c in [
        C::Place { at: at(0), uid: fuzz },
        C::Place { at: at(0), uid: None },
        moved(0, 1),
        moved(1, 0),
    ] {
        assert_eq!(m.apply(c, &st), []);
    }
    assert_eq!(uids(&m), [some("VST3-a"), some("VST3-fuzz"), None]);
    // its state is saved with the track, and a song opened again has it
    let jam_id = strips(&out)[1].id;
    let state = |t: &str| C::SlotState {
        id: jam_id,
        slot: 0,
        uid: "VST3-a".into(),
        state: t.into(),
    };
    m.apply(state("one."), &st);
    m.apply(state("two."), &st);
    m.apply(state("two."), &st);
    assert_eq!(m.vm().jam[0].turns, 1, "its first state is how it loaded");
    let mut again = Mixer::load(&st);
    again.apply(C::Plugins(vec![synth("VST3-a"), synth("VST3-b")]), &st);
    let out = again.apply(jam(Some("VST3-a"), false), &st);
    assert_eq!(
        strips(&out)[1].slots[0].as_ref().unwrap().state.as_deref(),
        Some("two.")
    );
    // the view hasn't the plug-in list yet: nothing saved is lost
    let mut early = jam(None, true);
    if let C::JamRacks { tracks, .. } = &mut early {
        tracks[0].unplaced = true;
    }
    m.apply(early, &st);
    assert_eq!(uids(&m)[0], some("VST3-a"));
    // another sound starts fresh; a built-in one leaves only the effects
    m.apply(jam(Some("VST3-b"), false), &st);
    let first = m.vm().jam[0].slots[0].clone();
    assert_eq!((first.uid, m.vm().jam[0].turns), (some("VST3-b"), 0));
    m.apply(jam(None, true), &st);
    assert_eq!(uids(&m), [None, some("VST3-fuzz"), None]);
}
