//! The jam room in a real window (views/harness.rs): what a friend would notice.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{Modifiers, TestAppContext, VisualTestContext, point, px};
use pf_core::Phase;
use pf_core::jam::storage::Meter;
use pf_core::jam::vm::{JamVm, SongVm, TransferVm};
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
