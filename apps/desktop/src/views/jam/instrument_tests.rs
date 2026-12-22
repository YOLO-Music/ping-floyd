//! VST3 instruments on the jam's tracks (#1387), in a real window with a made-up plug-in list: no engine runs.
use gpui::{TestAppContext, VisualTestContext};
use pf_core::jam::state::JamCmd;
use pf_core::{Command, JamStripVm, MixerCommand, MixerVm, Plugin, SlotAt, SlotVm, StripId};
use pf_midi::Msg;
use serde_json::{Value, json};

use super::instrument::Here;
use super::window_tests::{draw, jam, jam_window, sent};
use crate::views::harness::Harness;

fn plugin(class: char, name: &str, instrument: bool) -> Plugin {
    Plugin {
        uid: format!("VST3-{}", class.to_string().repeat(32)),
        name: name.into(),
        vendor: "Acme".into(),
        aliases: Vec::new(),
        instrument,
    }
}

fn glass_track() -> Value {
    json!([{ "id": 1, "name": "Lead", "by": "", "gain": 1,
        "sound": { "kind": "plugin", "name": "Glass", "vendor": "Acme", "cid": "A".repeat(32) },
        "clips": [{ "id": 5, "by": "", "start": 48_000, "length": 48_000, "offset": 0, "v": 1,
            "notes": [0, 480, 60, 100] }] }])
}

/// The mixer as it is once the plug-ins are found; `slot`: Glass is in track 1's rack.
fn mixer(slot: Option<SlotVm>) -> MixerVm {
    let jam = slot.map(|slot| JamStripVm {
        id: StripId(7),
        track: "1".into(),
        name: "Lead".into(),
        slots: vec![slot],
        slots_shown: 2,
        key: "jam-s1-1".into(),
        dry: Vec::new(),
        instrument: true,
        turns: 0,
    });
    MixerVm {
        jam: jam.into_iter().collect(),
        plugins: vec![plugin('A', "Glass", true), plugin('B', "Fuzz", false)],
        scanned: true,
        ..MixerVm::default()
    }
}

fn glass() -> SlotVm {
    SlotVm {
        uid: Some(plugin('A', "", true).uid),
        name: Some("Glass".into()),
        index: 0,
        bypass: false,
        problem: None,
        unavailable: false,
        credit: None,
        label: String::new(),
    }
}

/// The song reaches the player as it does from the core, then the mixer's view.
fn hear(h: &Harness, v: &mut VisualTestContext, vm: &MixerVm) {
    jam(h, v, |j, _, cx| {
        let tracks = vec![pf_core::jam::engine::TrackPlan {
            id: json!(1),
            mix: serde_json::from_value(json!({ "gain": 1.0, "pan": 0.0, "mute": false, "mono": false })).unwrap(),
            pieces: Vec::new(),
        }];
        j.player.plan(pf_core::jam::engine::EngineCmd::SongLoad {
            key: "s1".into(),
            tracks,
        });
        j.player.stems(vec![("1".into(), 0, 0)]);
        j.mix_vm(vm, cx);
    });
    draw(v);
}

fn asked(h: &Harness, v: &mut VisualTestContext) -> Vec<String> {
    jam(h, v, |j, _, _| j.player.log.borrow_mut().drain(..).collect())
}

#[gpui::test]
fn add_track_lists_instruments_and_a_slot_lists_effects(cx: &mut TestAppContext) {
    let (mut h, mut v) = jam_window("jam-add-list", &json!([]), cx);
    let names = |c: crate::widgets::picker::Content| -> Vec<(String, Vec<String>)> {
        let rows = |s: crate::widgets::picker::Section| (s.heading, s.rows.into_iter().map(|r| r.name).collect());
        c.sections.into_iter().map(rows).collect()
    };
    let (add, slot) = jam(&h, &mut v, |j, _, cx| {
        j.mix_vm(&mixer(None), cx);
        (names(j.track_list()), names(j.plugin_list()))
    });
    let text = |s: &str, rows: &[&str]| (s.to_owned(), rows.iter().map(|r| (*r).to_owned()).collect::<Vec<_>>());
    assert_eq!(
        add,
        [
            text("Audio", &["Audio track"]),
            text("Built-in instruments", &["Keys", "Bass", "Pad", "Drums"]),
            text("Acme", &["Glass"]),
        ]
    );
    assert_eq!(slot, [text("Acme", &["Fuzz"])]);
    sent(&mut h);
    let glass = plugin('A', "", true).uid;
    jam(&h, &mut v, |j, _, cx| {
        for key in [glass.as_str(), "sound:bass", "audio", "gone"] {
            j.add_track(key, cx);
        }
    });
    let ops: Vec<Value> = (sent(&mut h).into_iter())
        .filter_map(|c| match c {
            Command::Jam(JamCmd::Op(o)) => Some(o),
            _ => None,
        })
        .collect();
    assert_eq!(
        ops,
        [
            json!({ "do": "addtrack", "sound":
                { "kind": "plugin", "name": "Glass", "vendor": "Acme", "cid": "A".repeat(32) } }),
            json!({ "do": "addtrack", "sound": { "kind": "bass" } }),
            json!({ "do": "addtrack" }),
        ]
    );
}

#[gpui::test]
fn an_instrument_here_plays_its_notes_and_one_that_isnt_is_named_once(cx: &mut TestAppContext) {
    let (h, mut v) = jam_window("jam-instr-here", &glass_track(), cx);
    // found, its rack on the way: neither its notes nor a complaint
    hear(&h, &mut v, &mixer(None));
    jam(&h, &mut v, |j, _, _| {
        assert_eq!(j.instrument(&json!(1)), Some(("Glass".into(), Here::Loading)));
        assert_eq!(j.status, None);
    });
    asked(&h, &mut v);
    hear(&h, &mut v, &mixer(Some(glass())));
    let log = asked(&h, &mut v).join("\n");
    assert!(log.contains("start: 48000.0") && log.contains("key: 60"), "{log}");
    // it fails to load: its bounces play, and you're told which plug-in and why, once
    let failed = SlotVm {
        problem: Some("no licence".into()),
        ..glass()
    };
    hear(&h, &mut v, &mixer(Some(failed.clone())));
    let song = asked(&h, &mut v).pop().unwrap_or_default();
    assert!(!song.contains("key: 60"), "{song}");
    let told = jam(&h, &mut v, |j, _, _| j.status.take());
    assert_eq!(
        told.as_deref(),
        Some("Glass isn't running (no licence): you hear its bounces.")
    );
    hear(&h, &mut v, &mixer(Some(failed)));
    assert_eq!(jam(&h, &mut v, |j, _, _| j.status.take()), None);
    // a friend without it
    let mut without = mixer(None);
    without.plugins.remove(0);
    hear(&h, &mut v, &without);
    let told = jam(&h, &mut v, |j, _, _| j.status.take());
    assert_eq!(
        told.as_deref(),
        Some("Glass isn't on this computer: you hear its bounces.")
    );
}

#[gpui::test]
fn a_keyboard_plays_the_picked_track_and_lets_go_when_unplugged(cx: &mut TestAppContext) {
    let (h, mut v) = jam_window("jam-instr-keys", &glass_track(), cx);
    hear(&h, &mut v, &mixer(Some(glass())));
    asked(&h, &mut v);
    jam(&h, &mut v, |j, _, cx| {
        j.keyboard_msg(&Msg::Data(vec![0x90, 62, 90]), cx);
        j.keyboard_msg(&Msg::Data(vec![0x80, 62, 0]), cx);
        j.keyboard_msg(&Msg::Data(vec![0x90, 64, 90]), cx);
        j.keyboard_msg(&Msg::Unplugged, cx);
    });
    assert_eq!(
        asked(&h, &mut v),
        [
            "JamKey { stem: 0, key: 62, velocity: 90 }",
            "JamKey { stem: 0, key: 62, velocity: 0 }",
            "JamKey { stem: 0, key: 64, velocity: 90 }",
            "JamKeysUp",
        ]
    );
}

#[gpui::test]
fn a_key_on_the_roll_plays_the_instrument_and_goes_up_again(cx: &mut TestAppContext) {
    let (h, mut v) = jam_window("jam-instr-roll", &glass_track(), cx);
    hear(&h, &mut v, &mixer(Some(glass())));
    asked(&h, &mut v);
    jam(&h, &mut v, |j, _, cx| j.play_key(&json!(1), 60, 100, cx));
    for _ in 0..10 {
        v.executor().advance_clock(std::time::Duration::from_millis(50));
        v.run_until_parked();
    }
    assert_eq!(
        asked(&h, &mut v),
        [
            "JamKey { stem: 0, key: 60, velocity: 100 }",
            "JamKey { stem: 0, key: 60, velocity: 0 }",
        ]
    );
    let mut without = mixer(None);
    without.plugins.clear();
    hear(&h, &mut v, &without);
    jam(&h, &mut v, |j, _, cx| {
        j.play_key(&json!(1), 60, 100, cx);
        assert_eq!(
            j.status.as_deref(),
            Some("Glass isn't on this computer, so its keys don't play here.")
        );
    });
}

/// Many instruments are silent until a kit is picked in their window: a track you add opens it by itself, once.
#[gpui::test]
fn a_track_added_with_an_instrument_opens_its_window(cx: &mut TestAppContext) {
    let (h, mut v) = jam_window("jam-instr-window", &json!([]), cx);
    let (tx, mut mixer_rx) = tokio::sync::mpsc::unbounded_channel();
    let glass_uid = plugin('A', "", true).uid;
    jam(&h, &mut v, |j, _, cx| {
        j.inspector = true;
        j.player = super::play::Player::new(None, Some(tx), None);
        j.mix_vm(&mixer(None), cx);
        j.add_track(&glass_uid, cx);
        j.set_vm(super::window_tests::open(&glass_track()), cx);
    });
    hear(&h, &mut v, &mixer(Some(glass())));
    hear(&h, &mut v, &mixer(None));
    hear(&h, &mut v, &mixer(Some(glass())));
    let sent: Vec<MixerCommand> = std::iter::from_fn(|| mixer_rx.try_recv().ok()).collect();
    let at = SlotAt {
        strip: StripId(7),
        slot: 0,
    };
    let opened = sent.iter().filter(|c| **c == MixerCommand::OpenEditor(at)).count();
    assert_eq!(opened, 1, "{sent:?}");
    let racks = sent.iter().find_map(|c| match c {
        MixerCommand::JamRacks { tracks, .. } => tracks.first(),
        _ => None,
    });
    assert_eq!(racks.and_then(|r| r.instrument.clone()), Some(glass_uid));
}
