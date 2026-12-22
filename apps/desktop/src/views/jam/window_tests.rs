//! The jam room in a real window (views/harness.rs): what a friend would notice.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{ExternalPaths, FileDropEvent, Modifiers, TestAppContext, VisualTestContext, point, px};
use pf_core::jam::state::JamCmd;
use pf_core::jam::storage::Meter;
use pf_core::jam::vm::{JamVm, SongVm, TransferVm};
use pf_core::{Command, Phase};
use serde_json::{Value, json};

use super::RULER_H;
use super::rec::ArmNext;
use crate::views::Pane;
use crate::views::harness::{Harness, shell};

fn open(tracks: &Value) -> JamVm {
    JamVm {
        open: Some(SongVm {
            coming: std::collections::BTreeSet::new(),
            id: "s1".into(),
            song: Some(Arc::new(json!({ "name": "Blue", "bpm": 120, "tracks": tracks }))),
            offline: false,
            pending: 0,
            can_undo: false,
            can_redo: false,
            locks: Vec::new(),
            news: Vec::new(),
            meter: Meter {
                mine: 0.0,
                member_max: 1.0,
                room: 0.0,
                room_max: 1.0,
            },
            unused: Vec::new(),
            movable: 0,
        }),
        ..JamVm::default()
    }
}

fn set(h: &Harness, vm: JamVm, cx: &mut TestAppContext) {
    h.window
        .update(cx, |s, _, cx| s.jam.update(cx, |j, cx| j.set_vm(vm, cx)))
        .unwrap();
    cx.run_until_parked();
}

fn asked(h: &Harness, cx: &mut TestAppContext) {
    h.window
        .update(cx, |s, _, cx| {
            s.jam.update(cx, |j, _| {
                let until = Instant::now() + Duration::from_secs(15);
                j.rec.arm_next = Some(ArmNext {
                    key: "mic".into(),
                    had: vec![json!(1)],
                    until,
                });
            });
        })
        .unwrap();
}

fn arms(h: &Harness, cx: &mut TestAppContext) -> Vec<(String, Option<Value>)> {
    h.window.update(cx, |s, _, cx| s.jam.read(cx).rec.arms.clone()).unwrap()
}

fn track(id: u32, by: &str) -> Value {
    json!({ "id": id, "name": "Track", "by": by, "clips": [] })
}

#[gpui::test]
fn a_track_added_with_an_input_comes_armed_once_the_room_has_it(cx: &mut TestAppContext) {
    let h = shell("jam-arm-new", false, cx);
    set(&h, open(&json!([track(1, "")])), cx);
    asked(&h, cx);
    // shown at once with a guessed id: not armed yet
    let mut guessed = open(&json!([track(1, ""), track(2, "")]));
    guessed.open.as_mut().unwrap().pending = 1;
    set(&h, guessed, cx);
    assert_eq!(arms(&h, cx), Vec::new());
    // a friend's add reached the room first and has that id: ours is the next
    set(&h, open(&json!([track(1, ""), track(2, "Bob"), track(3, "")])), cx);
    assert_eq!(arms(&h, cx), vec![("mic".to_owned(), Some(json!(3)))]);
}

#[gpui::test]
fn a_refused_track_with_an_input_arms_nothing_in_another_song(cx: &mut TestAppContext) {
    let h = shell("jam-arm-refused", false, cx);
    set(&h, open(&json!([track(1, "")])), cx);
    asked(&h, cx);
    let mut other = open(&json!([track(7, "")]));
    other.open.as_mut().unwrap().id = "s2".into();
    set(&h, other, cx);
    assert_eq!(arms(&h, cx), Vec::new());
}

#[gpui::test]
fn every_loop_and_punch_bar_typed_counts(cx: &mut TestAppContext) {
    let h = shell("jam-bars", false, cx);
    set(&h, open(&json!([track(1, "")])), cx);
    h.window
        .update(cx, |s, w, cx| s.jam.update(cx, |j, cx| j.toggle_bars(w, cx)))
        .unwrap();
    cx.run_until_parked();
    h.window
        .update(cx, |s, _, cx| {
            s.jam.update(cx, |j, cx| {
                let inputs = j.bars.as_ref().unwrap().inputs.clone();
                for (field, text) in inputs.iter().zip(["nan", "8", "5", "9"]) {
                    field.update(cx, |t, cx| t.set_text(text, cx));
                }
                j.bars_apply(cx);
                let bar = j.song.as_ref().unwrap().bar();
                assert_eq!(j.cycle, Some((0.0, 8.0 * bar)), "nan is refused, the rest taken");
                assert_eq!(j.rec.range, Some((4.0 * bar, 8.0 * bar)));
            });
        })
        .unwrap();
}

#[gpui::test]
fn a_click_on_exports_popover_does_not_seek_the_song_under_it(cx: &mut TestAppContext) {
    let h = shell("jam-export-click", false, cx);
    h.room.send_modify(|r| r.phase = Phase::Joined);
    cx.run_until_parked();
    set(&h, open(&json!([track(1, "ann")])), cx);
    h.window
        .update(cx, |s, _, cx| {
            s.pane = Pane::Jam;
            s.jam.update(cx, |j, cx| {
                j.dir = Some(std::env::temp_dir());
                j.toggle_export(cx);
                assert!(j.export.is_some());
            });
        })
        .unwrap();
    cx.run_until_parked();
    let at = h
        .window
        .update(cx, |s, _, cx| s.jam.read(cx).bounds.get().origin)
        .unwrap();
    let mut v = VisualTestContext::from_window(h.window.into(), cx);
    v.update(|w, _| w.refresh()); // drawn, so the popover can be hit
    v.run_until_parked();
    v.simulate_click(at + point(px(200.), px(RULER_H + 20.)), Modifiers::default());
    v.run_until_parked();
    let pos = h.window.update(cx, |s, _, cx| s.jam.read(cx).transport.pos).unwrap();
    assert!(pos.abs() < 1.0, "the playhead moved to {pos}");
}

#[gpui::test]
fn a_wav_dropped_below_the_tracks_is_imported_and_other_files_only_say_so(cx: &mut TestAppContext) {
    let mut h = shell("jam-drop", false, cx);
    h.room.send_modify(|r| r.phase = Phase::Joined);
    cx.run_until_parked();
    set(&h, open(&json!([track(1, "ann")])), cx);
    h.window.update(cx, |s, _, _| s.pane = Pane::Jam).unwrap();
    let dir = std::env::temp_dir().join(format!("pf-drop-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let wav = pf_files::wav_bytes(&[vec![0.1_f32; 4800]], pf_files::Depth::Int16, 48_000, &mut || 0.0).unwrap();
    std::fs::write(dir.join("riff.wav"), wav).unwrap();
    std::fs::write(dir.join("cat.png"), b"x").unwrap();
    let mut v = VisualTestContext::from_window(h.window.into(), cx);
    v.update(|w, _| w.refresh());
    v.run_until_parked();
    let b = h.window.update(cx, |s, _, cx| s.jam.read(cx).bounds.get()).unwrap();
    let position = b.origin + point(px(120.), b.size.height - px(20.));
    let paths = ExternalPaths([dir.join("riff.wav"), dir.join("cat.png")].into_iter().collect());
    while h.commands.try_recv().is_ok() {}
    v.simulate_event(FileDropEvent::Entered { position, paths });
    v.simulate_event(FileDropEvent::Submit { position });
    let until = Instant::now() + Duration::from_secs(10);
    let import = loop {
        v.run_until_parked();
        match h.commands.try_recv() {
            Ok(Command::Jam(JamCmd::Import { name, track, .. })) => break (name, track),
            Ok(_) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(10)),
        }
        assert!(Instant::now() < until, "nothing was imported");
    };
    assert_eq!(import, ("riff".to_owned(), None), "below the tracks: a new one");
    let said = h.window.update(cx, |s, _, cx| s.jam.read(cx).status.clone()).unwrap();
    assert!(said.unwrap_or_default().contains("only audio files"));
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn leaving_the_room_asks_while_a_take_is_still_going_up(cx: &mut TestAppContext) {
    let mut h = shell("jam-leave-uploading", false, cx);
    let mut vm = open(&json!([]));
    vm.transfers = vec![TransferVm {
        id: "7".into(),
        name: "Ann's take".into(),
        up: true,
        song: "s1".into(),
        track: None,
        span: None,
        error: None,
        path: None,
    }];
    set(&h, vm, cx);
    while h.commands.try_recv().is_ok() {}
    h.window.update(cx, |s, _, cx| s.leave_room(cx)).unwrap();
    cx.run_until_parked();
    assert!(h.commands.try_recv().is_err(), "it asks before it leaves");
}

/// #1372 review 7 and 8, #1380 review 3: an R for a strip that's gone isn't lit, + Track waits out a take, and the
/// press after a lost input never disarms the one pressed.
#[gpui::test]
fn arms_hold_still_when_a_strip_is_gone_or_a_take_runs(cx: &mut TestAppContext) {
    let h = shell("jam-arm-rules", false, cx);
    set(&h, open(&json!([track(1, "")])), cx);
    h.window
        .update(cx, |s, _, cx| {
            s.jam.update(cx, |j, cx| {
                // a mixer with one input, "mic"
                let mut vm = pf_core::Mixer::load(&pf_core::testing::MemStorage::default()).vm();
                vm.strips.truncate(1);
                vm.strips[0].arm = "mic".into();
                j.player = super::play::Player::new(None, None, Some(tokio::sync::watch::channel(vm).1));
                j.rec.arms = vec![("gone".into(), Some(json!(1))), ("mic".into(), None)];
                assert_eq!(j.armed_here(&json!(1)), None);
                j.press_arm("mic", cx);
                assert_eq!(j.rec.arms, vec![("mic".to_owned(), None)]);
                j.press_arm("mic", cx);
                assert_eq!(j.rec.arms, vec![]);
                j.wait_for_lock();
                j.add_armed_track("mic", cx);
                assert!(j.rec.arm_next.is_none());
            });
        })
        .unwrap();
}
